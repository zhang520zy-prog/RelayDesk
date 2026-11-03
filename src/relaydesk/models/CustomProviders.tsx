import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CheckCircle2,
  Download,
  Eye,
  EyeOff,
  Gauge,
  Loader2,
  Pencil,
  Plus,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  universalApi,
  type RelayTarget,
  type UniversalProvider,
} from "@/lib/api/relay";
import { Action, Field } from "../ui";
import type { ModelProgram } from "./modelPresentation";

const CUSTOM_TARGETS: RelayTarget[] = ["claude", "codex", "gemini", "grok"];
/** apply 自动建的统一供应商带 relay- 前缀——不混进自建列表（它们由模型卡管理） */
const RELAY_MANAGED_PREFIX = "relay-";

/** 自建 API 供应（非本中转站）：让用户把别家 relay 接进 RelayDesk 用。
 *  写入走 universal provider → sync → switch，claude 的 3p 桌面端 profile
 *  由 switch 钩子自动写。
 *  compact=true 时收进模型中心的程序节内（只留行列表 + 添加按钮）。 */
export function CustomProviders({
  program,
  compact = false,
}: {
  program: ModelProgram | null;
  compact?: boolean;
}) {
  const { t } = useTranslation("relaydesk");
  const client = useQueryClient();
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<UniversalProvider | null>(null);

  const providers = useQuery({
    queryKey: ["relaydesk", "universal-providers"],
    queryFn: () => universalApi.list(),
    staleTime: 60 * 1000,
  });

  const list = Object.values(providers.data ?? {}).filter(
    (p) => !p.id.startsWith(RELAY_MANAGED_PREFIX),
  );
  const visible = program
    ? list.filter(
        (p) => program !== "devin" && p.apps[program as keyof typeof p.apps],
      )
    : list;

  const invalidate = () =>
    client.invalidateQueries({
      queryKey: ["relaydesk", "universal-providers"],
    });

  // 节内紧凑形态：没有任何内容时只留一个小 "+"，不占地
  if (compact && visible.length === 0) {
    return (
      <>
        <button
          type="button"
          className="rd-section-add"
          onClick={() => setAdding(true)}
          aria-label={t("addProvider")}
          title={t("addProvider")}
        >
          <Plus size={13} />
        </button>
        {adding && (
          <AddProviderDialog
            defaultTargets={
              program && program !== "devin" ? [program] : ["claude"]
            }
            onClose={() => setAdding(false)}
            onSaved={invalidate}
          />
        )}
      </>
    );
  }

  return (
    <div
      className={`rd-custom-providers${compact ? " rd-custom-providers--compact" : ""}`}
    >
      {!compact && (
        <div className="rd-custom-providers__head">
          <h3>{t("customProviders")}</h3>
          <Action onClick={() => setAdding(true)} aria-label={t("addProvider")}>
            <Plus size={14} />
            {t("addProvider")}
          </Action>
        </div>
      )}
      {visible.length > 0 && (
        <ul className="rd-custom-providers__list">
          {visible.map((p) => (
            <CustomProviderRow
              key={p.id}
              provider={p}
              onChanged={invalidate}
              onEdit={() => setEditing(p)}
            />
          ))}
          {compact && (
            <li>
              <button
                type="button"
                className="rd-section-add"
                onClick={() => setAdding(true)}
                aria-label={t("addProvider")}
                title={t("addProvider")}
              >
                <Plus size={13} />
              </button>
            </li>
          )}
        </ul>
      )}
      {adding && (
        <AddProviderDialog
          defaultTargets={program && program !== "devin" ? [program] : []}
          onClose={() => setAdding(false)}
          onSaved={invalidate}
        />
      )}
      {editing && (
        <AddProviderDialog
          editing={editing}
          defaultTargets={program && program !== "devin" ? [program] : []}
          onClose={() => setEditing(null)}
          onSaved={invalidate}
        />
      )}
    </div>
  );
}

function CustomProviderRow({
  provider,
  onChanged,
  onEdit,
}: {
  provider: UniversalProvider;
  onChanged: () => Promise<unknown>;
  onEdit: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [busy, setBusy] = useState<string | null>(null);

  const apply = useMutation({
    mutationFn: async () => {
      await universalApi.sync(provider.id);
      // 逐个切换为当前供应商——switch 钩子同步写 claude 3p 桌面端 profile
      for (const app of CUSTOM_TARGETS) {
        if (provider.apps[app]) {
          await universalApi.activate(app, provider.id);
        }
      }
    },
    onSuccess: async () => {
      toast.success(t("providerApplied", { name: provider.name }));
      await onChanged();
    },
    onError: (e) => toast.error(String(e)),
    onSettled: () => setBusy(null),
  });

  const remove = useMutation({
    mutationFn: () => universalApi.remove(provider.id),
    onSuccess: async () => {
      toast.success(t("providerDeleted", { name: provider.name }));
      await onChanged();
    },
    onError: (e) => toast.error(String(e)),
    onSettled: () => setBusy(null),
  });

  return (
    <li className="rd-custom-provider">
      <div className="rd-custom-provider__meta">
        <strong>{provider.name}</strong>
        {(provider.apiKeys?.length ?? 0) > 0 && (
          <span className="rd-key-badge">
            {t("providerKeyCount", {
              count: (provider.apiKeys?.length ?? 0) + 1,
            })}
          </span>
        )}
        <span className="rd-muted rd-mono">{provider.baseUrl}</span>
      </div>
      <div className="rd-custom-provider__apps">
        {CUSTOM_TARGETS.filter((app) => provider.apps[app]).map((app) => (
          <span key={app} className="rd-custom-provider__app">
            {app}
          </span>
        ))}
      </div>
      <div className="rd-custom-provider__ops">
        <Action
          disabled={busy != null}
          onClick={() => {
            setBusy("apply");
            apply.mutate();
          }}
        >
          {busy === "apply" ? <Loader2 size={13} className="rd-spin" /> : null}
          {t("useProvider")}
        </Action>
        <Action
          disabled={busy != null}
          onClick={onEdit}
          aria-label={t("editProvider")}
          title={t("editProvider")}
        >
          <Pencil size={13} />
        </Action>
        <Action
          disabled={busy != null}
          onClick={() => {
            setBusy("delete");
            remove.mutate();
          }}
          aria-label={t("deleteProvider")}
        >
          <Trash2 size={13} />
        </Action>
      </div>
    </li>
  );
}

function AddProviderDialog({
  editing,
  defaultTargets,
  onClose,
  onSaved,
}: {
  editing?: UniversalProvider | null;
  defaultTargets: RelayTarget[];
  onClose: () => void;
  onSaved: () => Promise<unknown>;
}) {
  const { t } = useTranslation("relaydesk");
  const [name, setName] = useState(editing?.name ?? "");
  const [baseUrl, setBaseUrl] = useState(editing?.baseUrl ?? "");
  const [apiKey, setApiKey] = useState(editing?.apiKey ?? "");
  const [showKey, setShowKey] = useState(false);
  // 附加 key：逐条管理（首 key 在 apiKey 字段），保存时物化为独立路由线路
  const [extraKeys, setExtraKeys] = useState<string[]>(editing?.apiKeys ?? []);
  const [newKey, setNewKey] = useState("");
  const [revealedKeys, setRevealedKeys] = useState<Set<number>>(new Set());
  const [model, setModel] = useState(() => {
    const m = editing?.models;
    return (
      m?.claude?.model ??
      m?.codex?.model ??
      m?.gemini?.model ??
      m?.grok?.model ??
      ""
    );
  });
  // 拉到的模型清单 → 多选（默认全选），勾选的写进 modelList 供 Desktop 菜单
  const [fetchedModels, setFetchedModels] = useState<string[]>([]);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [latency, setLatency] = useState<{
    state: "idle" | "testing" | "ok" | "fail";
    text?: string;
  }>({ state: "idle" });
  const [targets, setTargets] = useState<RelayTarget[]>(() => {
    if (editing) {
      const on = CUSTOM_TARGETS.filter((a) => editing.apps[a]);
      if (on.length > 0) return on;
    }
    return defaultTargets.length > 0 ? defaultTargets : ["claude"];
  });
  const [locked, setLocked] = useState(false);

  const testLatency = useMutation({
    mutationFn: async () => {
      const [r] = await universalApi.testEndpoints([baseUrl.trim()]);
      return r;
    },
    onSuccess: (r) => {
      if (r?.latency != null) {
        setLatency({ state: "ok", text: `${r.latency}ms` });
      } else {
        setLatency({ state: "fail", text: r?.error ?? t("unreachable") });
      }
    },
    onError: (e) => setLatency({ state: "fail", text: String(e) }),
  });

  const fetchModels = useMutation({
    mutationFn: async () => {
      const items = await universalApi.fetchProviderModels(
        baseUrl.trim().replace(/\/+$/, ""),
        apiKey.trim() || extraKeys[0] || "",
      );
      return items.map((m) => m.id).filter(Boolean);
    },
    onSuccess: (ids) => {
      if (ids.length === 0) {
        toast.warning(t("noModelsFetched"));
      } else {
        setFetchedModels(ids);
        setChecked(new Set(ids));
        if (!model) setModel(ids[0]);
        toast.success(t("modelsFetched", { count: ids.length }));
      }
    },
    onError: (e) => toast.error(String(e)),
  });

  const toggleModel = (id: string) =>
    setChecked((cur) => {
      const next = new Set(cur);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const save = useMutation({
    mutationFn: async () => {
      const id = editing?.id ?? `custom-${Date.now().toString(36)}`;
      // 未重新拉取清单时保留原有 modelList（编辑保存不丢既有模型分组）
      const checkedList =
        fetchedModels.length > 0
          ? fetchedModels.filter((m) => checked.has(m))
          : (editing?.models?.claude?.modelList ?? []);
      const defaultModel = model.trim() || checkedList[0] || undefined;
      const provider: UniversalProvider = {
        id,
        name: name.trim(),
        providerType: "custom",
        apps: {
          claude: targets.includes("claude"),
          codex: targets.includes("codex"),
          gemini: targets.includes("gemini"),
          grok: targets.includes("grok"),
        },
        baseUrl: baseUrl.trim().replace(/\/+$/, ""),
        apiKey: keys[0] ?? "",
        apiKeys: keys.slice(1),
        models: {
          claude: targets.includes("claude")
            ? {
                model: defaultModel,
                modelList: checkedList.length > 0 ? checkedList : undefined,
              }
            : undefined,
          codex: targets.includes("codex")
            ? { model: defaultModel }
            : undefined,
          gemini: targets.includes("gemini")
            ? { model: defaultModel }
            : undefined,
          grok: targets.includes("grok") ? { model: defaultModel } : undefined,
        },
      };
      await universalApi.upsert(provider);
      await universalApi.sync(id);
    },
    onSuccess: async () => {
      toast.success(t("providerSaved"));
      await onSaved();
      onClose();
    },
    onError: (e) => toast.error(String(e)),
    onSettled: () => setLocked(false),
  });

  // key 池 = 主 key + 附加 key 列表 + 输入框里尚未点"添加"的内容
  // （保存必须兜底 flush newKey——用户截图实证：输入框有 key 直接保存会丢）
  const keys = [
    ...new Set([apiKey.trim(), ...extraKeys, newKey.trim()].filter(Boolean)),
  ];
  const keyCount = keys.length;
  const valid =
    name.trim() && baseUrl.trim() && keyCount > 0 && targets.length > 0;

  const maskKey = (k: string) =>
    k.length > 11 ? `${k.slice(0, 7)}…${k.slice(-4)}` : "••••";

  // 加入附加 key：批次内去重 + 与主 key/已有条目去重；丢弃时明确提示而非静默
  const addKeys = (raw: string) => {
    const parts = [
      ...new Set(
        raw
          .split(/[\n,;]+/)
          .map((k) => k.trim())
          .filter(Boolean),
      ),
    ];
    if (parts.length === 0) return;
    const seen = new Set([apiKey.trim(), ...extraKeys]);
    const fresh = parts.filter((k) => !seen.has(k));
    const dropped = parts.length - fresh.length;
    if (fresh.length > 0) setExtraKeys((cur) => [...cur, ...fresh]);
    if (dropped > 0) toast.info(t("keysDeduped", { count: dropped }));
    setNewKey("");
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !locked) onClose();
      }}
    >
      <DialogContent
        className="rd-dialog"
        onEscapeKeyDown={(e) => {
          if (locked) e.preventDefault();
        }}
      >
        <DialogTitle>
          {editing ? t("editProvider") : t("addProvider")}
        </DialogTitle>
        <DialogDescription>{t("addProviderHint")}</DialogDescription>
        <div className="rd-form">
          <label>
            <span>{t("providerName")}</span>
            <Field value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label>
            <span>{t("providerBaseUrl")}</span>
            <div className="rd-inline-field">
              <Field
                value={baseUrl}
                placeholder="https://…"
                onChange={(e) => {
                  setBaseUrl(e.target.value);
                  setLatency({ state: "idle" });
                }}
              />
              <Action
                disabled={!baseUrl.trim() || testLatency.isPending}
                onClick={() => testLatency.mutate()}
                aria-label={t("testEndpoint")}
              >
                {testLatency.isPending ? (
                  <Loader2 size={13} className="rd-spin" />
                ) : (
                  <Gauge size={13} />
                )}
                {t("testEndpoint")}
              </Action>
            </div>
          </label>
          {latency.state !== "idle" && (
            <p
              className={`rd-endpoint-result rd-endpoint-result--${latency.state}`}
              role="status"
            >
              {latency.state === "ok" ? <CheckCircle2 size={13} /> : null}
              {latency.state === "testing" ? (
                <Loader2 size={13} className="rd-spin" />
              ) : null}
              {latency.text}
            </p>
          )}
          <label>
            <span>{t("providerApiKey")}</span>
            <div className="rd-inline-field">
              <Field
                type={showKey ? "text" : "password"}
                value={apiKey}
                placeholder="sk-…"
                onChange={(e) => setApiKey(e.target.value)}
                onPaste={(e) => {
                  // 整批粘贴到主 key：首把入主位，其余进附加池（单行 input 会把换行拼串）
                  const text = e.clipboardData.getData("text");
                  if (/[\n,;]/.test(text)) {
                    e.preventDefault();
                    const parts = text
                      .split(/[\n,;]+/)
                      .map((k) => k.trim())
                      .filter(Boolean);
                    setApiKey(parts[0] ?? "");
                    addKeys(parts.slice(1).join("\n"));
                  }
                }}
              />
              <button
                type="button"
                className="rd-icon-btn"
                onClick={() => setShowKey((v) => !v)}
                aria-label={showKey ? t("hideKey") : t("showKey")}
                title={showKey ? t("hideKey") : t("showKey")}
              >
                {showKey ? <EyeOff size={15} /> : <Eye size={15} />}
              </button>
            </div>
          </label>
          {extraKeys.length > 0 && (
            <ul className="rd-key-list">
              {extraKeys.map((k, i) => (
                <li key={i} className="rd-key-row">
                  <span className="rd-key-row__idx">
                    {t("providerKeyIndex", { n: i + 2 })}
                  </span>
                  <code className="rd-key-row__val">
                    {revealedKeys.has(i) ? k : maskKey(k)}
                  </code>
                  <button
                    type="button"
                    className="rd-icon-btn"
                    onClick={() =>
                      setRevealedKeys((cur) => {
                        const next = new Set(cur);
                        if (next.has(i)) next.delete(i);
                        else next.add(i);
                        return next;
                      })
                    }
                    aria-label={
                      revealedKeys.has(i) ? t("hideKey") : t("showKey")
                    }
                    title={revealedKeys.has(i) ? t("hideKey") : t("showKey")}
                  >
                    {revealedKeys.has(i) ? (
                      <EyeOff size={14} />
                    ) : (
                      <Eye size={14} />
                    )}
                  </button>
                  <button
                    type="button"
                    className="rd-icon-btn"
                    onClick={() =>
                      setExtraKeys((cur) => cur.filter((_, j) => j !== i))
                    }
                    aria-label={t("removeKey")}
                    title={t("removeKey")}
                  >
                    <X size={14} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <div className="rd-inline-field">
            <Field
              type="text"
              value={newKey}
              placeholder={t("providerAddKeyHint")}
              onChange={(e) => setNewKey(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  addKeys(newKey);
                }
              }}
              onPaste={(e) => {
                const text = e.clipboardData.getData("text");
                if (/[\n,;]/.test(text)) {
                  e.preventDefault();
                  addKeys(text);
                }
              }}
            />
            <Action
              disabled={!newKey.trim()}
              onClick={() => addKeys(newKey)}
              aria-label={t("addKey")}
            >
              <Plus size={13} />
              {t("addKey")}
            </Action>
          </div>
          {keyCount > 1 && (
            <small className="rd-muted">
              {t("providerKeyCount", { count: keyCount })}
            </small>
          )}
          <label>
            <span>{t("providerModel")}</span>
            <div className="rd-inline-field">
              <Field
                value={model}
                list="rd-fetched-models"
                placeholder={t("providerModelHint")}
                onChange={(e) => setModel(e.target.value)}
              />
              <Action
                disabled={
                  !baseUrl.trim() || keyCount === 0 || fetchModels.isPending
                }
                onClick={() => fetchModels.mutate()}
                aria-label={t("fetchModels")}
              >
                {fetchModels.isPending ? (
                  <Loader2 size={13} className="rd-spin" />
                ) : (
                  <Download size={13} />
                )}
                {t("fetchModels")}
              </Action>
            </div>
            {/* 默认模型下拉：只允许从已勾选（会被写入的）模型里选 */}
            <datalist id="rd-fetched-models">
              {fetchedModels
                .filter((id) => checked.has(id))
                .map((id) => (
                  <option key={id} value={id} />
                ))}
            </datalist>
          </label>
          {fetchedModels.length > 0 && (
            <fieldset>
              <legend>{t("includedModels", { count: checked.size })}</legend>
              <div className="rd-model-checklist">
                {fetchedModels.map((id) => (
                  <label key={id} className="rd-model-checklist__item">
                    <input
                      type="checkbox"
                      checked={checked.has(id)}
                      onChange={() => toggleModel(id)}
                    />
                    <span className="rd-mono">{id}</span>
                  </label>
                ))}
              </div>
            </fieldset>
          )}
          <fieldset>
            <legend>{t("providerTargets")}</legend>
            <div className="rd-check-row">
              {CUSTOM_TARGETS.map((app) => (
                <label key={app}>
                  <input
                    type="checkbox"
                    checked={targets.includes(app)}
                    onChange={(e) =>
                      setTargets((cur) =>
                        e.target.checked
                          ? [...cur, app]
                          : cur.filter((x) => x !== app),
                      )
                    }
                  />
                  {app}
                </label>
              ))}
            </div>
          </fieldset>
        </div>
        <div className="rd-dialog-footer">
          <Action onClick={onClose} disabled={locked}>
            {t("cancel")}
          </Action>
          <Action
            className="primary"
            disabled={!valid || locked}
            onClick={() => {
              setLocked(true);
              save.mutate();
            }}
          >
            {locked ? <Loader2 size={13} className="rd-spin" /> : null}
            {t("save")}
          </Action>
        </div>
      </DialogContent>
    </Dialog>
  );
}
