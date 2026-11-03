import { invoke } from "@tauri-apps/api/core";

export interface RelaySessionMeta {
  providerId: string;
  sessionId: string;
  title?: string;
  summary?: string;
  projectDir?: string;
  createdAt?: number;
  lastActiveAt?: number;
  sourcePath?: string;
  resumeCommand?: string;
}

export interface RelaySessionMessage {
  role: string;
  content: string;
  ts?: number;
}

export interface SessionMigrationReport {
  provider: string;
  targetProvider: string;
  /** 该端会话是否存 provider 绑定（目前仅 codex） */
  supported: boolean;
  /** 扫描到的会话文件总数 */
  scanned: number;
  /** 改写成功的文件数 */
  migrated: number;
  /** 已绑定当前 provider、无需改写 */
  alreadyCurrent: number;
  /** 无 provider 绑定的文件数 */
  noBinding: number;
  errors: string[];
}

export const relaydeskSessionApi = {
  list: () => invoke<RelaySessionMeta[]>("list_sessions"),

  messages: (providerId: string, sourcePath: string) =>
    invoke<RelaySessionMessage[]>("get_session_messages", {
      providerId,
      sourcePath,
    }),

  delete: (providerId: string, sessionId: string, sourcePath: string) =>
    invoke<boolean>("delete_session", {
      providerId,
      sessionId,
      sourcePath,
    }),

  /** 批量把会话文件里绑定的 provider 名改写为当前线路。
   *  切换中转后老会话打不开就是因为 rollout 里存的是旧名。 */
  migrate: (providerId: string) =>
    invoke<SessionMigrationReport>("migrate_sessions", { providerId }),

  launchTerminal: (command: string, cwd?: string | null) =>
    invoke<boolean>("launch_session_terminal", {
      command,
      cwd: cwd ?? null,
      customConfig: null,
    }),

  /** 打开供应商桌面端（Claude.app / ChatGPT.app…）。桌面应用与本目录共享
   *  会话存储，打开后在其历史列表中可继续同一会话。 */
  launchDesktop: (app: string) =>
    invoke<void>("relay_launch_target", { app, mode: "desktop" }),
};
