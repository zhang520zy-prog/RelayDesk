import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  ArrowRight,
  Eye,
  EyeOff,
  ShieldCheck,
  Check,
  Languages,
  SunMoon,
  Loader2,
  Wrench,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { version } from "../../../package.json";
import { Brand } from "../layout/Brand";
import { Titlebar } from "../layout/Titlebar";
import { GrokIcon, TOOL_VENDORS } from "../environment/toolIcons";
import claudeIconUrl from "../../assets/agent-icons/claude.png";
import chatgptIconUrl from "../../assets/agent-icons/chatgpt.png";
import geminiIconUrl from "../../assets/agent-icons/gemini.png";
import devinIconUrl from "../../assets/agent-icons/devin.png";
import { Action, Field } from "../ui";
import { useTheme } from "@/components/theme-provider";
import type { RelaySavedLogin } from "@/lib/api/relay";
import { DeclarationGate } from "../legal/DeclarationGate";
import {
  isDeclarationAccepted,
  markDeclarationAccepted,
} from "../legal/declaration";

const RELAY_BASE_URL = "https://www.shenlanqaq.com/";
// The relay now serves its management API and website routes from the same
// origin. Keep the login links rooted at the public site so registration and
// password recovery never inherit the legacy tenant prefix.
const RELAY_LOGIN_URL = "https://www.shenlanqaq.com/sign-in";
const RELAY_SIGN_UP_URL = `${RELAY_BASE_URL}sign-up`;
const RELAY_FORGOT_PASSWORD_URL = `${RELAY_BASE_URL}forgot-password`;

export function LoginPage({
  busy,
  error,
  login,
  loginToken,
  savedLogins = [],
  savedLoginsLoading = false,
  loginSaved,
  forgetSavedLogin,
  openEnvironment,
}: {
  busy: boolean;
  error: string | null;
  login: (
    url: string,
    username: string,
    password: string,
    remember: boolean,
  ) => Promise<void>;
  loginToken?: (url: string, token: string, remember: boolean) => Promise<void>;
  savedLogins?: RelaySavedLogin[];
  savedLoginsLoading?: boolean;
  loginSaved?: (savedId: string) => Promise<void>;
  forgetSavedLogin?: (savedId: string) => Promise<void>;
  openEnvironment?: () => void;
}) {
  const { t, i18n } = useTranslation("relaydesk");
  const { theme, setTheme } = useTheme();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [token, setToken] = useState("");
  const [tokenMode, setTokenMode] = useState(false);
  const [visible, setVisible] = useState(false);
  const [remember, setRemember] = useState(false);
  const [selectedSavedId, setSelectedSavedId] = useState<string | null>(null);
  const [showPasswordForm, setShowPasswordForm] = useState(false);
  // 首次使用：点「连接」先弹使用与风险声明（滚到底+勾选后才放行）
  const [pendingLogin, setPendingLogin] = useState<
    (() => Promise<void>) | null
  >(null);
  const hasSavedLogins = savedLogins.length > 0;
  // 最近一次尝试恢复的已存账号：恢复被站点拒绝时（savedLoginExpired），
  // 自动展开密码表单并预填用户名——否则"请重新输入密码"无处可输。
  const lastSavedAttempt = useRef<RelaySavedLogin | null>(null);
  useEffect(() => {
    if (error === "savedLoginExpired" && lastSavedAttempt.current) {
      setUsername(lastSavedAttempt.current.username);
      setShowPasswordForm(true);
      lastSavedAttempt.current = null;
    }
  }, [error]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const doLogin = async () => {
      if (tokenMode && loginToken) {
        await loginToken(RELAY_BASE_URL, token.trim(), remember);
        setToken("");
      } else {
        await login(RELAY_BASE_URL, username.trim(), password, remember);
        setPassword("");
      }
      setVisible(false);
    };
    if (!isDeclarationAccepted()) {
      setPendingLogin(() => doLogin);
      return;
    }
    await doLogin();
  }
  return (
    <div className="rd-login">
      <Titlebar />
      <div className="rd-login-top">
        <Brand />
        <div className="rd-login-utilities">
          {openEnvironment && (
            <button
              type="button"
              className="rd-login-env-btn"
              onClick={openEnvironment}
            >
              <Wrench size={15} aria-hidden="true" />
              {t("guestEnvironment")}
            </button>
          )}
          <label htmlFor="rd-login-theme">
            <SunMoon size={16} aria-hidden="true" />
            <span className="sr-only">{t("theme")}</span>
          </label>
          <select
            id="rd-login-theme"
            className="rd-select"
            value={theme}
            onChange={(event) =>
              setTheme(event.target.value as "light" | "dark" | "system")
            }
          >
            <option value="light">{t("light")}</option>
            <option value="dark">{t("dark")}</option>
            <option value="system">{t("system")}</option>
          </select>

          <label htmlFor="rd-login-language">
            <Languages size={16} aria-hidden="true" />
            <span className="sr-only">{t("language")}</span>
          </label>
          <select
            id="rd-login-language"
            className="rd-select"
            value={i18n.resolvedLanguage?.startsWith("zh") ? "zh" : "en"}
            onChange={(event) => {
              try {
                localStorage.setItem("language", event.target.value);
              } catch {
                /* Keep language selection usable without persistence. */
              }
              void i18n.changeLanguage(event.target.value);
            }}
          >
            <option value="zh">简体中文</option>
            <option value="en">English</option>
          </select>
        </div>
      </div>
      <main className="rd-login-main">
        <section className="rd-login-story">
          <span className="rd-eyebrow">{t("loginOverline")}</span>
          <h2>
            {t("welcome")}
            <br />
            <em>{t("welcomeAccent")}</em>
          </h2>
          <p>{t("loginSubtitle")}</p>
          <div className="rd-login-tools" aria-label={t("loginTools")}>
            {(
              [
                ["claude", claudeIconUrl],
                ["codex", chatgptIconUrl],
                ["gemini", geminiIconUrl],
                ["grok", null],
                ["devin", devinIconUrl],
              ] as const
            ).map(([id, iconUrl]) => {
              const vendor = TOOL_VENDORS[id];
              return (
                <span
                  key={id}
                  className={`rd-login-tool-ball${iconUrl ? "" : " rd-login-tool-fallback"}`}
                  title={vendor.name}
                  role="img"
                  aria-label={vendor.name}
                >
                  {iconUrl ? (
                    <img src={iconUrl} alt="" draggable={false} />
                  ) : (
                    <GrokIcon size={22} />
                  )}
                </span>
              );
            })}
          </div>
          <div className="rd-login-benefit">
            <Check size={16} />
            {t("credentialsHint")}
          </div>
        </section>
        <section className="rd-login-form">
          <h1>{t("login")}</h1>
          <p className="rd-login-form-hint">{t("loginFormHint")}</p>
          {hasSavedLogins && !showPasswordForm && (
            <div className="rd-saved-logins" aria-label={t("savedLoginList")}>
              <div className="rd-saved-logins-heading">
                <span>{t("savedLoginTitle")}</span>
                <small>{t("savedLoginHint")}</small>
              </div>
              <div className="rd-saved-login-list">
                {savedLogins.map((saved) => (
                  <div className="rd-saved-login" key={saved.id}>
                    <button
                      type="button"
                      className="rd-saved-login-main"
                      disabled={busy || selectedSavedId !== null}
                      onClick={async () => {
                        if (!loginSaved || busy) return;
                        const connect = async () => {
                          setSelectedSavedId(saved.id);
                          lastSavedAttempt.current = saved;
                          try {
                            await loginSaved(saved.id);
                          } finally {
                            setSelectedSavedId(null);
                          }
                        };
                        // 恢复已登录账号也属于"接入"动作：同样先过声明
                        if (!isDeclarationAccepted()) {
                          setPendingLogin(() => connect);
                          return;
                        }
                        await connect();
                      }}
                    >
                      <span
                        className="rd-saved-login-avatar"
                        aria-hidden="true"
                      >
                        {saved.username.slice(0, 1).toUpperCase()}
                      </span>
                      <span className="rd-saved-login-copy">
                        <strong>{saved.username}</strong>
                        <small>{saved.baseUrl}</small>
                      </span>
                      {selectedSavedId === saved.id ? (
                        <Loader2
                          size={16}
                          className="rd-spin"
                          aria-hidden="true"
                        />
                      ) : (
                        <ArrowRight size={16} aria-hidden="true" />
                      )}
                    </button>
                    <button
                      type="button"
                      className="rd-saved-login-forget"
                      aria-label={`${t("forgetSavedLogin")}: ${saved.username}`}
                      disabled={busy || selectedSavedId !== null}
                      onClick={() => void forgetSavedLogin?.(saved.id)}
                    >
                      ×
                    </button>
                  </div>
                ))}
              </div>
              <button
                type="button"
                className="rd-text-button rd-saved-login-other"
                onClick={() => setShowPasswordForm(true)}
              >
                {t("useOtherAccount")}
              </button>
            </div>
          )}
          {savedLoginsLoading && !hasSavedLogins && (
            <p className="rd-saved-login-loading" role="status">
              {t("savedLoginLoading")}
            </p>
          )}
          {error && (
            <div id="rd-login-error" role="alert" className="rd-alert error">
              {t(error)}
            </div>
          )}
          {(showPasswordForm || !hasSavedLogins) && (
            <form onSubmit={submit} aria-busy={busy}>
              <fieldset disabled={busy}>
                {tokenMode ? (
                  <>
                    <label htmlFor="rd-access-token">{t("accessToken")}</label>
                    <Field
                      id="rd-access-token"
                      autoCapitalize="none"
                      spellCheck={false}
                      placeholder={t("accessTokenPlaceholder")}
                      aria-describedby={
                        error ? "rd-login-error" : "rd-access-token-hint"
                      }
                      autoComplete="off"
                      required
                      value={token}
                      onChange={(e) => setToken(e.target.value)}
                    />
                    <small
                      id="rd-access-token-hint"
                      className="rd-login-form-hint"
                    >
                      {t("accessTokenHint")}
                    </small>
                  </>
                ) : (
                  <>
                    <label htmlFor="rd-username">{t("username")}</label>
                    <Field
                      id="rd-username"
                      autoCapitalize="none"
                      spellCheck={false}
                      placeholder={t("usernamePlaceholder")}
                      aria-describedby={error ? "rd-login-error" : undefined}
                      autoComplete="username"
                      required
                      value={username}
                      onChange={(e) => setUsername(e.target.value)}
                    />
                    <label htmlFor="rd-password">{t("password")}</label>
                    <div className="rd-password">
                      <Field
                        id="rd-password"
                        aria-describedby={error ? "rd-login-error" : undefined}
                        type={visible ? "text" : "password"}
                        autoComplete="current-password"
                        required
                        value={password}
                        onChange={(e) => setPassword(e.target.value)}
                      />
                      <Action
                        type="button"
                        className="rd-eye"
                        aria-pressed={visible}
                        aria-controls="rd-password"
                        aria-label={t(
                          visible ? "hidePassword" : "showPassword",
                        )}
                        onClick={() => setVisible(!visible)}
                      >
                        {visible ? <EyeOff size={17} /> : <Eye size={17} />}
                      </Action>
                    </div>
                  </>
                )}
                <Action
                  primary
                  type="submit"
                  className="rd-login-submit"
                  disabled={
                    busy ||
                    (tokenMode ? !token.trim() : !username.trim() || !password)
                  }
                >
                  {busy ? (
                    <>
                      <Loader2
                        size={17}
                        className="rd-spin"
                        aria-hidden="true"
                      />
                      {t("loggingIn")}
                    </>
                  ) : (
                    <>
                      {t("login")}
                      <ArrowRight size={17} />
                    </>
                  )}
                </Action>
                <label
                  className="rd-remember-login"
                  htmlFor="rd-remember-login"
                >
                  <input
                    id="rd-remember-login"
                    type="checkbox"
                    checked={remember}
                    onChange={(event) => setRemember(event.target.checked)}
                  />
                  <span>{t("rememberLogin")}</span>
                </label>
                <div className="rd-login-links">
                  {loginToken && (
                    <button
                      type="button"
                      className="rd-text-button"
                      onClick={() => setTokenMode((v) => !v)}
                    >
                      {t(tokenMode ? "backToPasswordLogin" : "useTokenLogin")}
                    </button>
                  )}
                  <a href={RELAY_SIGN_UP_URL} target="_blank" rel="noreferrer">
                    {t("register")}
                  </a>
                  <a
                    href={RELAY_FORGOT_PASSWORD_URL}
                    target="_blank"
                    rel="noreferrer"
                  >
                    {t("forgotPassword")}
                  </a>
                  {hasSavedLogins && showPasswordForm && (
                    <button
                      type="button"
                      className="rd-text-button"
                      onClick={() => setShowPasswordForm(false)}
                    >
                      {t("backToSavedLogins")}
                    </button>
                  )}
                </div>
              </fieldset>
            </form>
          )}
          <div className="rd-advanced">
            <span className="rd-instance-label">{t("instance")}</span>
            <p className="rd-instance-fixed">
              <a href={RELAY_LOGIN_URL} target="_blank" rel="noreferrer">
                {RELAY_LOGIN_URL}
              </a>
            </p>
          </div>
          <p className="rd-privacy">
            <ShieldCheck size={15} />
            {t("privacy")}
          </p>
        </section>
      </main>
      <footer className="rd-login-footer">
        RelayDesk
        <span>
          v{version} · {t("ready")}
        </span>
        {openEnvironment && (
          <button
            type="button"
            className="rd-text-button rd-login-env-link"
            onClick={openEnvironment}
          >
            {t("guestEnvironment")} ↗
          </button>
        )}
      </footer>
      <DeclarationGate
        open={pendingLogin !== null}
        requireScroll
        onAccept={() => {
          markDeclarationAccepted();
          const action = pendingLogin;
          setPendingLogin(null);
          void action?.();
        }}
      />
    </div>
  );
}
