import { useCallback, useEffect, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";

import { relayApi, type SubscriptionAccount } from "@/lib/api/relay";

const TOOLS: Array<{ id: string; label: string }> = [
  { id: "claude", label: "Claude" },
  { id: "codex", label: "Codex" },
  { id: "gemini", label: "Gemini" },
];

/** 多订阅账号管理：登记 OAuth 凭据，配额条按账号分行显示。 */
export function SubscriptionAccountsDialog({
  open,
  onOpenChange,
  onChanged,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onChanged?: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [accounts, setAccounts] = useState<SubscriptionAccount[]>([]);
  const [tool, setTool] = useState("claude");
  const [label, setLabel] = useState("");
  const [accessToken, setAccessToken] = useState("");
  const [refreshToken, setRefreshToken] = useState("");
  const [accountId, setAccountId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setAccounts(await relayApi.listSubscriptionAccounts());
    } catch {
      setAccounts([]);
    }
  }, []);

  useEffect(() => {
    if (open) {
      void reload();
      setError(null);
    }
  }, [open, reload]);

  const add = async () => {
    setError(null);
    if (!label.trim() || !accessToken.trim()) {
      setError(t("subscriptionAccountRequired"));
      return;
    }
    const credential = JSON.stringify({
      access_token: accessToken.trim(),
      ...(refreshToken.trim() ? { refresh_token: refreshToken.trim() } : {}),
      ...(accountId.trim() ? { account_id: accountId.trim() } : {}),
    });
    setBusy(true);
    try {
      await relayApi.addSubscriptionAccount({
        tool,
        label: label.trim(),
        credential,
      });
      setLabel("");
      setAccessToken("");
      setRefreshToken("");
      setAccountId("");
      await reload();
      onChanged?.();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: string) => {
    setBusy(true);
    try {
      await relayApi.removeSubscriptionAccount(id);
      await reload();
      onChanged?.();
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="rd-acct-overlay" />
        <Dialog.Content className="rd-acct-dialog" aria-describedby={undefined}>
          <div className="rd-acct-head">
            <Dialog.Title>{t("subscriptionAccounts")}</Dialog.Title>
            <Dialog.Close className="rd-acct-close" aria-label={t("close")}>
              <X size={14} />
            </Dialog.Close>
          </div>

          <div className="rd-acct-list">
            {accounts.length === 0 ? (
              <div className="rd-acct-empty">{t("subscriptionNoAccounts")}</div>
            ) : (
              accounts.map((a) => (
                <div className="rd-acct-row" key={a.id}>
                  <span className="rd-acct-name">{a.label}</span>
                  <span className="rd-acct-tool">
                    {TOOLS.find((x) => x.id === a.tool)?.label ?? a.tool}
                  </span>
                  <button
                    type="button"
                    className="rd-acct-del"
                    onClick={() => void remove(a.id)}
                    disabled={busy}
                    aria-label={t("delete")}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              ))
            )}
          </div>

          <div className="rd-acct-form">
            <div className="rd-acct-form-row">
              <select
                value={tool}
                onChange={(e) => setTool(e.target.value)}
                aria-label={t("subscriptionTool")}
              >
                {TOOLS.map((x) => (
                  <option key={x.id} value={x.id}>
                    {x.label}
                  </option>
                ))}
              </select>
              <input
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                placeholder={t("subscriptionLabelPlaceholder")}
              />
            </div>
            <input
              value={accessToken}
              onChange={(e) => setAccessToken(e.target.value)}
              placeholder="access_token *"
              type="password"
            />
            <div className="rd-acct-form-row">
              <input
                value={refreshToken}
                onChange={(e) => setRefreshToken(e.target.value)}
                placeholder="refresh_token"
                type="password"
              />
              <input
                value={accountId}
                onChange={(e) => setAccountId(e.target.value)}
                placeholder="account_id"
              />
            </div>
            <div className="rd-acct-hint">
              {t("subscriptionCredentialHint")}
            </div>
            {error ? <div className="rd-acct-error">{error}</div> : null}
            <button
              type="button"
              className="rd-acct-add"
              onClick={() => void add()}
              disabled={busy}
            >
              {t("subscriptionAdd")}
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
