import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import i18n from "@/i18n";
import type { AppId } from "@/lib/api/types";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  inferRelayTargets,
  relayApi,
  type RelayAccountInfo,
  type RelayApplyProgress,
  type RelayApplyResult,
  type RelayAppliedModel,
  type RelayTarget,
} from "@/lib/api/relay";
import { relayErrorKey } from "./relayErrors";
import {
  readClaudeWriteSurface,
  type ClaudeWriteSurface,
} from "../models/surfacePolicy";

/** 部署页可检测/安装但不接中转站写入的工具（Devin 走自有账号体系） */
export const deployOnlyIds = ["devin"] as const;
export const deployOnlyLabels: Record<string, string> = { devin: "Devin" };

/** 对外厂商名：与官网/环境部署页一致 */
export const targetLabels: Record<RelayTarget, string> = {
  claude: "Claude",
  codex: "ChatGPT",
  gemini: "Gemini",
  grok: "Grok",
};

/** 技术语境产品名：安装/重启/CLI 提示里指真实 CLI 产物，不用厂商名 */
export const targetTechLabels: Record<RelayTarget, string> = {
  claude: "Claude Code",
  codex: "OpenAI Codex",
  gemini: "Gemini",
  grok: "Grok Build",
};
export const targetIds = Object.keys(targetLabels) as RelayTarget[];

/** relay 目标 id → 后端 AppId（grok 的内部枚举名是 grokbuild） */
export function toAppId(target: RelayTarget): AppId {
  return target === "grok" ? "grokbuild" : target;
}
export type ApplyPhase =
  | "preparing"
  | "syncing"
  | "success"
  | "partial"
  | "failed";
export interface ApplyReport extends RelayAppliedModel {
  phase: ApplyPhase;
  targets: RelayTarget[];
  results: RelayApplyResult[];
  error?: string;
  /** Only targets that succeeded in the latest request may be offered for launch. */
  launchTargets?: RelayTarget[];
  operationId?: string;
  claudeWriteSurface?: ClaudeWriteSurface;
}
export function useRelayApply(
  account: RelayAccountInfo | null | undefined,
  applied: (model: RelayAppliedModel) => Promise<void>,
  onError: (error: unknown) => string,
  generation: { readonly current: number },
) {
  const [report, setReport] = useState<ApplyReport | null>(null);
  const [open, setOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const active = useRef<string | null>(null);
  const mounted = useRef(true);
  const subscription = useRef<UnlistenFn>();
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      subscription.current?.();
    };
  }, []);
  const identity = account
    ? `${account.baseUrl}:${account.userId ?? account.username}`
    : "";
  const epoch = generation.current;
  useEffect(() => {
    setReport(null);
    setNotice(null);
    setOpen(false);
  }, [identity, epoch]);
  async function apply(group: string, model: string, targetApp?: RelayTarget) {
    if (active.current) {
      // 上一次应用还在跑（用户可能关掉了进度窗）——重新打开而不是静默吞掉点击
      setOpen(true);
      return;
    }
    if (!account) return;
    // 重试只跑单目标；首次应用优先读取用户保存的分组映射。
    // 推断不出家族时落到全部已启用目标——中转站协议自适应，
    // "点模型生效到所有 agent"是产品本意，不再默认某个具体客户端。
    const mapped = account.groupTargets?.[group];
    const inferred = inferRelayTargets(group, model);
    const wanted: RelayTarget[] = targetApp
      ? [targetApp]
      : mapped === "disabled"
        ? []
        : mapped
          ? [mapped]
          : inferred.length
            ? inferred
            : [...targetIds];
    const anyEnabled = targetIds.some((id) => account.applyApps[id]);
    const selected = wanted.filter((id) => account.applyApps[id]);
    if (!selected.length) {
      // 顶部横幅在分组行视口之外看不到——同步 toast，保证点击处必有反馈
      const key =
        mapped === "disabled" && !targetApp
          ? "groupApplyDisabled"
          : targetApp || !anyEnabled
            ? "noTargets"
            : "targetDisabled";
      setNotice(key);
      toast.warning(i18n.t(key, { ns: "relaydesk" }));
      return;
    }
    const operationEpoch = generation.current;
    const isCurrent = () =>
      mounted.current && generation.current === operationEpoch;
    const requestId = crypto.randomUUID();
    const claudeWriteSurface = readClaudeWriteSurface();
    active.current = requestId;
    const previous =
      targetApp && report?.group === group && report.model === model
        ? report
        : null;
    const retained = previous?.results.filter((r) => r.app !== targetApp) ?? [];
    const targets = previous?.targets ?? selected;
    setNotice(null);
    setPending(true);
    setOpen(true);
    setReport({
      group,
      model,
      targets,
      results: retained,
      phase: "preparing",
      launchTargets: [],
      operationId: requestId,
      claudeWriteSurface,
    });
    try {
      subscription.current = await listen<RelayApplyProgress>(
        "relay-apply-progress",
        ({ payload }) => {
          if (active.current !== payload.requestId || !isCurrent()) return;
          if (payload.stage === "syncing")
            setReport((old) => (old ? { ...old, phase: "syncing" } : old));
        },
      );
      if (!isCurrent()) return;
      const attempt = (reqId: string) =>
        relayApi.applyModel(group, model, {
          requestId: reqId,
          targetApps: selected,
          claudeSurface: claudeWriteSurface,
        });
      let returned;
      try {
        returned = await attempt(requestId);
      } catch (first) {
        if (relayErrorKey(first) !== "sessionRefreshPending" || !isCurrent())
          throw first;
        // JWT 15min 到期是常态——续期由 useRelaySession 的订阅自动触发，
        // 等它完成后静默重试一次。mutation 不像查询能自动重取，
        // 没有这层兜底用户只能眼睁睁看着"应用失败"再手动点一遍。
        await new Promise((resolve) => setTimeout(resolve, 2800));
        if (!isCurrent()) return;
        const retryId = crypto.randomUUID();
        active.current = retryId;
        setReport((old) =>
          old ? { ...old, operationId: retryId, phase: "preparing" } : old,
        );
        returned = await attempt(retryId);
      }
      if (!isCurrent()) return;
      // Missing results are failures, never infer success from an empty response.
      const results = [
        ...retained,
        ...selected.map(
          (app) => returned.find((r) => r.app === app) ?? { app, ok: false },
        ),
      ];
      const successes = results.filter((r) => r.ok).length;
      const phase: ApplyPhase =
        successes === targets.length
          ? "success"
          : successes
            ? "partial"
            : "failed";
      const launchTargets = selected.filter((app) =>
        returned.some((result) => result.app === app && result.ok),
      );
      setReport({
        group,
        model,
        targets,
        results,
        phase,
        launchTargets,
        operationId: requestId,
        claudeWriteSurface,
      });
      if (returned.some((r) => selected.includes(r.app as RelayTarget) && r.ok))
        await applied({ group, model });
    } catch (e) {
      if (!isCurrent()) return;
      const error = relayErrorKey(e);
      onError(e);
      setReport({
        group,
        model,
        targets,
        results: [...retained, ...selected.map((app) => ({ app, ok: false }))],
        phase: retained.some((r) => r.ok) ? "partial" : "failed",
        error,
        launchTargets: [],
        operationId: requestId,
        claudeWriteSurface,
      });
    } finally {
      subscription.current?.();
      subscription.current = undefined;
      active.current = null;
      if (mounted.current) setPending(false);
    }
  }
  return { report, open, setOpen, notice, pending, apply };
}
