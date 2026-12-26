import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { X } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { relayApi } from "@/lib/api/relay";
import { settingsApi } from "@/lib/api/settings";
import {
  beginUpdateInstall,
  endUpdateInstall,
  updateInstallInFlight,
} from "@/lib/api/updateInstall";
import { Action } from "../ui";
import "./update.css";

const DISMISS_KEY = "relaydesk.update.dismissedVersion";
// 启动后延迟检查：避开登录/首屏查询高峰，且被动检查绝不能打扰启动链路。
const AUTOCHECK_DELAY_MS = 6000;
// 运行期间隔再检：长时间挂着的客户端也能在当天收到新版本。
const RECHECK_INTERVAL_MS = 4 * 60 * 60 * 1000;
// 被动提醒只短暂出现：安装中/失败时保留，否则自动收起，避免长期遮挡工作区。
const AUTO_HIDE_MS = 10_000;

function dismissedVersion(): string | null {
  try {
    return localStorage.getItem(DISMISS_KEY);
  } catch {
    return null;
  }
}

function dismissVersion(version: string): void {
  try {
    localStorage.setItem(DISMISS_KEY, version);
  } catch {
    /* 隐私模式等场景写入失败：退回会话级隐藏，语义可接受 */
  }
}

// 全局主动更新提示：启动/定时被动检查，发现新版本在右下角短暂提醒。
// 被动检查全程静默——任何失败（网络/端点 404/未配置）都不产生用户可见噪音。
export function UpdateBanner() {
  const { t } = useTranslation("relaydesk");
  const [version, setVersion] = useState<string | null>(null);
  const [betaChannel, setBetaChannel] = useState(false);
  const [hiddenVersion, setHiddenVersion] = useState<string | null>(null);
  const [installing, setInstalling] = useState(updateInstallInFlight);
  const [failed, setFailed] = useState(false);
  const [progress, setProgress] = useState<{
    downloaded: number;
    total?: number;
  } | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    async function check() {
      try {
        const data = await relayApi.checkUpdate();
        if (!mounted.current || !data.configured || !data.version) return;
        if (data.version === dismissedVersion()) return;
        // 预发布构建（x.y.z-beta.N）照常提示，但标注会切到正式版通道——
        // 完全屏蔽会让 beta 永远无法验收此功能；知情自主选择优于静默抑制。
        const current = await getVersion().catch(() => "");
        setBetaChannel(current.includes("-"));
        setVersion(data.version);
      } catch {
        /* 被动检查静默失败 */
      }
    }
    const first = window.setTimeout(() => void check(), AUTOCHECK_DELAY_MS);
    const timer = window.setInterval(() => void check(), RECHECK_INTERVAL_MS);
    return () => {
      mounted.current = false;
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    const unlisten = listen<{ downloaded: number; total?: number }>(
      "update-download-progress",
      (e) => setProgress(e.payload),
    );
    return () => {
      void unlisten.then((u) => u());
    };
  }, []);

  useEffect(() => {
    if (!version || installing || failed) return;
    const timer = window.setTimeout(
      () => setHiddenVersion(version),
      AUTO_HIDE_MS,
    );
    return () => window.clearTimeout(timer);
  }, [version, installing, failed]);

  if (!version || hiddenVersion === version) return null;

  async function install() {
    if (installing) return;
    if (!beginUpdateInstall()) {
      // 「关于」页已发起安装：横幅只同步在途状态
      setInstalling(true);
      return;
    }
    setFailed(false);
    setProgress(null);
    setInstalling(true);
    try {
      await settingsApi.installUpdateAndRestart();
    } catch {
      endUpdateInstall();
      setFailed(true);
      setInstalling(false);
    }
  }

  function skipVersion() {
    if (version) dismissVersion(version);
    setVersion(null);
  }

  const percent =
    progress?.total && progress.total > 0
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : null;

  return (
    <div className="rd-update-banner" role="status">
      <span className="rd-update-banner-text">
        {t("updateAvailable", { version })}
        {betaChannel ? ` · ${t("updateBetaChannelHint")}` : ""}
        {failed ? ` · ${t("update_install_failed")}` : ""}
      </span>
      {installing ? (
        <span className="rd-update-banner-progress">
          {percent != null
            ? t("updateDownloadPercent", { percent })
            : t("updating")}
        </span>
      ) : (
        <>
          <Action primary onClick={() => void install()}>
            {t("updateAndRestart")}
          </Action>
          <button className="rd-text-button" onClick={skipVersion}>
            {t("updateSkipVersion")}
          </button>
          <button
            className="rd-update-banner-close"
            aria-label={t("updateLater")}
            title={t("updateLater")}
            onClick={() => setHiddenVersion(version)}
          >
            <X size={14} />
          </button>
        </>
      )}
    </div>
  );
}
