import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Check,
  Copy,
  KeyRound,
  Loader2,
  Pencil,
  Plus,
  Trash2,
  Zap,
} from "lucide-react";
import { toast } from "sonner";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  formatRelayQuota,
  relayApi,
  universalApi,
  type ExternalCredential,
  type RelayCreatedToken,
  type RelayGroup,
  type RelayTarget,
  type RelayToken,
  type UniversalProvider,
} from "@/lib/api/relay";
import { Switch } from "@/components/ui/switch";
import { copyText } from "@/lib/clipboard";
import { Action, Field } from "../ui";
import { ConfirmDialog } from "../ConfirmDialog";
import "./api-keys.css";

function maskExtKey(k: string): string {
  return k.length > 10 ? `${k.slice(0, 6)}…${k.slice(-4)}` : "••••";
}

function formatCreated(ts: number): string {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useTranslation("relaydesk");
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="rd-path-action"
      title={label}
      aria-label={label}
      onClick={() => {
        void copyText(text).then(() => {
          setCopied(true);
          toast.success(t("copied"));
          setTimeout(() => setCopied(false), 1500);
        });
      }}
    >
      {copied ? (
        <Check size={14} className="rd-copy-pop" />
      ) : (
        <Copy size={14} />
      )}
    </button>
  );
}

/** 列表里只有掩码 key；复制时先按需取全量再写剪贴板 */
function CopyTokenKey({ id }: { id: number }) {
  const { t } = useTranslation("relaydesk");
  const [busy, setBusy] = useState(false);
  return (
    <button
      type="button"
      className="rd-path-action"
      title={t("copyKey")}
      aria-label={t("copyKey")}
      disabled={busy}
      onClick={() => {
        setBusy(true);
        relayApi
          .getApiTokenKey(id)
          .then((key) => copyText(key))
          .then(() => toast.success(t("copied")))
          .catch(() => toast.error(t("apiKeyCopyFailed")))
          .finally(() => setBusy(false));
      }}
    >
      {busy ? <Loader2 size={14} className="rd-spin" /> : <Copy size={14} />}
    </button>
  );
}

type CurrencyConfig = import("@/lib/api/relay").RelayCurrencyConfig | undefined;

function quotaConversion(currency: CurrencyConfig) {
  const currencyRate =
    currency?.quotaDisplayType === "CUSTOM"
      ? (currency?.customCurrencyExchangeRate ?? 1)
      : 1;
  const hasCurrencyLabel = !!(
    currency?.currencySymbol?.trim() || currency?.currencyCode?.trim()
  );
  const canConvert =
    !!currency?.quotaPerUnit &&
    Number.isFinite(currency.quotaPerUnit) &&
    currency.quotaPerUnit > 0 &&
    currencyRate > 0 &&
    currency?.displayInCurrency !== false &&
    currency?.quotaDisplayType !== "TOKENS" &&
    hasCurrencyLabel;
  const quotaUnitLabel = canConvert
    ? (currency?.currencySymbol?.trim() ??
      currency?.currencyCode?.trim() ??
      "quota")
    : "quota";
  const amountToQuota = (amount: number): number | null => {
    if (!Number.isFinite(amount) || amount <= 0) return null;
    if (!canConvert) return Math.round(amount);
    return Math.round((amount / currencyRate) * currency!.quotaPerUnit!);
  };
  const quotaToAmount = (quota: number): string => {
    if (!quota) return "";
    if (!canConvert) return String(quota);
    const amount = (quota / currency!.quotaPerUnit!) * currencyRate;
    return String(Number(amount.toFixed(6)));
  };
  return { canConvert, quotaUnitLabel, amountToQuota, quotaToAmount };
}

function formatExpiry(ts: number, foreverLabel: string): string {
  if (!ts || ts === -1) return foreverLabel;
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

function TokenEditForm({
  token,
  groups,
  currency,
  onDone,
}: {
  token: RelayToken;
  groups: RelayGroup[];
  currency: CurrencyConfig;
  onDone: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const queryClient = useQueryClient();
  const conversion = quotaConversion(currency);
  const [name, setName] = useState(token.name);
  const [group, setGroup] = useState(token.group);
  const [enabled, setEnabled] = useState(token.status === 1);
  const [expiry, setExpiry] = useState("keep");
  const [unlimited, setUnlimited] = useState(token.unlimitedQuota);
  const [quotaAmount, setQuotaAmount] = useState(() =>
    conversion.quotaToAmount(token.remainQuota),
  );
  const [modelLimitsOn, setModelLimitsOn] = useState(token.modelLimitsEnabled);
  const [modelLimits, setModelLimits] = useState<Set<string>>(
    () => new Set(token.modelLimits),
  );
  const [advancedOpen, setAdvancedOpen] = useState(token.modelLimitsEnabled);

  const modelsQuery = useQuery({
    queryKey: ["relay", "models"],
    queryFn: () => relayApi.listModels(),
    staleTime: Infinity,
  });
  const groupModels =
    modelsQuery.data?.find((g) => g.group === group)?.models ?? [];

  const update = useMutation({
    mutationFn: () => {
      const amount = Number.parseFloat(quotaAmount);
      return relayApi.updateApiToken(token.id, {
        name: name.trim(),
        group,
        expiredTime:
          expiry === "keep"
            ? undefined
            : expiry === "-1"
              ? -1
              : Math.floor(Date.now() / 1000) + Number(expiry),
        unlimitedQuota: unlimited,
        remainQuota: unlimited
          ? undefined
          : (conversion.amountToQuota(amount) ?? undefined),
        modelLimitsEnabled: modelLimitsOn,
        modelLimits: modelLimitsOn ? [...modelLimits] : [],
        status: enabled ? 1 : 2,
      });
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({
        queryKey: ["relaydesk", "apiTokens"],
      });
      toast.success(t("apiKeyUpdated"));
      onDone();
    },
    onError: () => toast.error(t("apiKeyUpdateFailed")),
  });

  const quotaValid =
    unlimited ||
    (() => {
      const amount = Number.parseFloat(quotaAmount);
      return (
        Number.isFinite(amount) &&
        amount > 0 &&
        conversion.amountToQuota(amount) != null
      );
    })();
  const modelLimitsValid = !modelLimitsOn || modelLimits.size > 0;
  const canSubmit =
    !!name.trim() && quotaValid && modelLimitsValid && !update.isPending;

  return (
    <form
      className="rd-apikeys-create rd-apikeys-edit-expanded"
      onSubmit={(e) => {
        e.preventDefault();
        if (!canSubmit) return;
        update.mutate();
      }}
    >
      <div className="rd-apikeys-create-grid">
        <label className="rd-apikeys-field rd-apikeys-span2">
          <span>{t("apiKeyName")}</span>
          <Field
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t("apiKeyNamePlaceholder")}
            maxLength={64}
          />
        </label>
        <label className="rd-apikeys-field">
          <span>{t("apiKeyGroup")}</span>
          <select
            className="rd-input"
            value={group}
            onChange={(e) => {
              setGroup(e.target.value);
              setModelLimits(new Set());
            }}
          >
            {groups.map((g) => (
              <option key={g.name} value={g.name}>
                {g.name}
              </option>
            ))}
          </select>
        </label>
        <label className="rd-apikeys-field">
          <span>{t("apiKeyExpiry")}</span>
          <select
            className="rd-input"
            value={expiry}
            onChange={(e) => setExpiry(e.target.value)}
          >
            <option value="keep">
              {t("expiryKeepCurrent", {
                date: formatExpiry(token.expiredTime, t("expiryForever")),
              })}
            </option>
            <option value="-1">{t("expiryForever")}</option>
            <option value="3600">{t("expiry1h")}</option>
            <option value="86400">{t("expiry1d")}</option>
            <option value="604800">{t("expiry7d")}</option>
            <option value="2592000">{t("expiry30d")}</option>
            <option value="7776000">{t("expiry90d")}</option>
          </select>
        </label>
        <label className="rd-apikeys-field rd-apikeys-toggle">
          <span>{t("apiKeyStatus")}</span>
          <span className="rd-apikeys-toggle-inner">
            <Switch checked={enabled} onCheckedChange={setEnabled} />
            <em>{t(enabled ? "enabled" : "apiKeyDisabled")}</em>
          </span>
        </label>
      </div>

      <div className="rd-apikeys-quota">
        <label className="rd-apikeys-toggle">
          <Switch checked={unlimited} onCheckedChange={setUnlimited} />
          <span>{t("apiKeyUnlimited")}</span>
        </label>
        {!unlimited && (
          <label className="rd-apikeys-field rd-apikeys-quota-field">
            <span>
              {t("apiKeyQuotaAmount", { unit: conversion.quotaUnitLabel })}
            </span>
            <Field
              type="number"
              min={0}
              step="any"
              value={quotaAmount}
              onChange={(e) => setQuotaAmount(e.target.value)}
              placeholder={t("apiKeyQuotaPlaceholder")}
            />
          </label>
        )}
      </div>

      <button
        type="button"
        className="rd-link rd-apikeys-advanced-toggle"
        onClick={() => setAdvancedOpen((v) => !v)}
      >
        {t("apiKeyAdvanced")} {advancedOpen ? "▾" : "▸"}
      </button>
      {advancedOpen && (
        <div className="rd-apikeys-advanced">
          <label className="rd-apikeys-toggle">
            <Switch
              checked={modelLimitsOn}
              onCheckedChange={(checked) => {
                setModelLimitsOn(checked);
                if (!checked) setModelLimits(new Set());
              }}
            />
            <span>{t("apiKeyModelLimits")}</span>
          </label>
          {modelLimitsOn && (
            <div className="rd-apikeys-models">
              {groupModels.length === 0 ? (
                <span className="rd-muted rd-small">
                  {t("apiKeyModelsEmpty")}
                </span>
              ) : (
                groupModels.map((m) => (
                  <label key={m.id} className="rd-apikeys-model">
                    <input
                      type="checkbox"
                      checked={modelLimits.has(m.id)}
                      onChange={(e) => {
                        const next = new Set(modelLimits);
                        if (e.target.checked) next.add(m.id);
                        else next.delete(m.id);
                        setModelLimits(next);
                      }}
                    />
                    <span>{m.id}</span>
                  </label>
                ))
              )}
            </div>
          )}
        </div>
      )}

      <div className="rd-apikeys-edit-actions">
        <Action primary type="submit" disabled={!canSubmit}>
          {update.isPending ? <Loader2 size={13} className="rd-spin" /> : null}
          {t("save")}
        </Action>
        <Action type="button" onClick={onDone}>
          {t("cancel")}
        </Action>
      </div>
    </form>
  );
}

/**
 * 通用接入凭据：面向只需 Base URL + API Key 的第三方应用
 * （CherryStudio、WorkBuddy 等）。复用中转站令牌体系，
 * 列表来自 /api/token，创建/删除走同一 API。
 */
export function ApiKeysSection({
  baseUrl,
  groups,
  loading,
  currency,
}: {
  baseUrl: string;
  groups: RelayGroup[];
  loading?: boolean;
  currency?: import("@/lib/api/relay").RelayCurrencyConfig;
}) {
  const { t } = useTranslation("relaydesk");
  const queryClient = useQueryClient();
  const [formOpen, setFormOpen] = useState(false);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [created, setCreated] = useState<RelayCreatedToken[]>([]);
  // externalOn = 录入其它中转的已有 Key（本地保存）；默认关 = 本站创建
  const [externalOn, setExternalOn] = useState(false);
  const [extBaseUrl, setExtBaseUrl] = useState("");
  const [extKey, setExtKey] = useState("");
  const [extGroup, setExtGroup] = useState("");
  const [editingExt, setEditingExt] = useState<ExternalCredential | null>(null);
  const [removingExt, setRemovingExt] = useState<ExternalCredential | null>(
    null,
  );
  const [applyTarget, setApplyTarget] = useState<{
    id: string;
    name: string;
    baseUrl: string;
    key: string;
  } | null>(null);
  const [applyingKeyId, setApplyingKeyId] = useState<number | null>(null);

  // 创建表单状态
  const [name, setName] = useState("");
  const [group, setGroup] = useState("");
  const [expirySeconds, setExpirySeconds] = useState(-1);
  const [count, setCount] = useState(1);
  const [unlimited, setUnlimited] = useState(true);
  const [quotaAmount, setQuotaAmount] = useState("");
  const [modelLimitsOn, setModelLimitsOn] = useState(false);
  const [modelLimits, setModelLimits] = useState<Set<string>>(new Set());
  const [advancedOpen, setAdvancedOpen] = useState(false);

  const tokens = useQuery({
    queryKey: ["relaydesk", "apiTokens"],
    queryFn: () => relayApi.listTokens(),
  });
  const externals = useQuery({
    queryKey: ["relaydesk", "externalCredentials"],
    queryFn: () => relayApi.listExternalCredentials(),
  });
  const invalidateExt = () =>
    queryClient.invalidateQueries({
      queryKey: ["relaydesk", "externalCredentials"],
    });
  // 模型限制的可选项：与模型中心共用缓存（同 queryKey），按所选分组过滤
  const modelsQuery = useQuery({
    queryKey: ["relay", "models"],
    queryFn: () => relayApi.listModels(),
    staleTime: Infinity,
  });
  const invalidate = () =>
    queryClient.invalidateQueries({ queryKey: ["relaydesk", "apiTokens"] });

  const effectiveGroup = group || groups[0]?.name || "";
  const groupModels =
    modelsQuery.data?.find((g) => g.group === effectiveGroup)?.models ?? [];

  // ¥（显示单位）→ 上游 quota：formatRelayQuota 的逆运算
  const { quotaUnitLabel, amountToQuota } = quotaConversion(currency);

  const resetForm = () => {
    setName("");
    setGroup("");
    setExpirySeconds(-1);
    setCount(1);
    setUnlimited(true);
    setQuotaAmount("");
    setModelLimitsOn(false);
    setModelLimits(new Set());
    setAdvancedOpen(false);
    setExternalOn(false);
    setExtBaseUrl("");
    setExtKey("");
    setExtGroup("");
    setEditingExt(null);
  };

  const extFields = () => ({
    name: name.trim(),
    baseUrl: extBaseUrl.trim(),
    key: extKey.trim(),
    group: extGroup.trim() || undefined,
    expiredTime:
      expirySeconds === -1
        ? undefined
        : Math.floor(Date.now() / 1000) + expirySeconds,
    unlimitedQuota: unlimited,
    remainQuota: unlimited
      ? undefined
      : Number.parseFloat(quotaAmount) || undefined,
  });

  const openEditExt = (cred: ExternalCredential) => {
    resetForm();
    setExternalOn(true);
    setName(cred.name);
    setExtBaseUrl(cred.baseUrl);
    setExtKey(cred.key);
    setExtGroup(cred.group ?? "");
    setUnlimited(cred.unlimitedQuota);
    setQuotaAmount(cred.remainQuota != null ? String(cred.remainQuota) : "");
    if (cred.expiredTime == null) {
      setExpirySeconds(-1);
    } else {
      const rem = cred.expiredTime - Math.floor(Date.now() / 1000);
      const positives = CREATE_EXPIRY_OPTIONS.filter((o) => o.seconds > 0);
      const best =
        rem <= 0
          ? positives[0]
          : positives.reduce((a, b) =>
              Math.abs(b.seconds - rem) < Math.abs(a.seconds - rem) ? b : a,
            );
      setExpirySeconds(best.seconds);
    }
    setEditingExt(cred);
    setFormOpen(true);
  };

  const addExt = useMutation({
    mutationFn: () => relayApi.addExternalCredential(extFields()),
    onSuccess: () => {
      toast.success(t("apiKeyExternalAdded"));
      resetForm();
      setFormOpen(false);
      void invalidateExt();
    },
    onError: () => toast.error(t("apiKeyExternalAddFailed")),
  });
  const updateExt = useMutation({
    mutationFn: (cred: ExternalCredential) =>
      relayApi.updateExternalCredential(cred),
    onSuccess: () => {
      toast.success(t("apiKeyUpdated"));
      resetForm();
      setFormOpen(false);
      void invalidateExt();
    },
    onError: () => toast.error(t("apiKeyUpdateFailed")),
  });
  const removeExt = useMutation({
    mutationFn: (id: string) => relayApi.deleteExternalCredential(id),
    onSuccess: () => void invalidateExt(),
    onError: () => toast.error(t("apiKeyRevokeFailed")),
  });

  const create = useMutation({
    mutationFn: () => {
      const amount = Number.parseFloat(quotaAmount);
      return relayApi.createApiToken({
        name: name.trim(),
        group: effectiveGroup,
        expiredTime:
          expirySeconds === -1
            ? -1
            : Math.floor(Date.now() / 1000) + expirySeconds,
        unlimitedQuota: unlimited,
        remainQuota: unlimited
          ? undefined
          : (amountToQuota(amount) ?? undefined),
        modelLimitsEnabled: modelLimitsOn,
        modelLimits: modelLimitsOn ? [...modelLimits] : [],
        count,
      });
    },
    onSuccess: (result) => {
      setCreated(result);
      resetForm();
      setFormOpen(false);
      void invalidate();
    },
    onError: () => toast.error(t("apiKeyCreateFailed")),
  });
  const [revoking, setRevoking] = useState<RelayToken | null>(null);
  const revoke = useMutation({
    mutationFn: (id: number) => relayApi.deleteApiToken(id),
    onSuccess: () => void invalidate(),
    onError: () => toast.error(t("apiKeyRevokeFailed")),
  });

  const quotaValid =
    unlimited ||
    (() => {
      const amount = Number.parseFloat(quotaAmount);
      return (
        Number.isFinite(amount) && amount > 0 && amountToQuota(amount) != null
      );
    })();
  const modelLimitsValid = !modelLimitsOn || modelLimits.size > 0;
  const canSubmit = externalOn
    ? !!name.trim() &&
      !!extBaseUrl.trim() &&
      !!extKey.trim() &&
      quotaValid &&
      !addExt.isPending &&
      !updateExt.isPending
    : !!name.trim() && quotaValid && modelLimitsValid && !create.isPending;

  const items = tokens.data ?? [];
  const extItems = externals.data ?? [];
  return (
    <section className="rd-apikeys">
      <div className="rd-apikeys-head">
        <KeyRound size={17} aria-hidden="true" />
        <div>
          <h2>{t("apiKeysTitle")}</h2>
          <span className="rd-muted rd-small">{t("apiKeysTagline")}</span>
        </div>
        {/* 创建入口固定在头部——凭证列表变长后不用滚到底才能新建 */}
        {!formOpen && (
          <Action className="rd-apikeys-new" onClick={() => setFormOpen(true)}>
            <Plus size={14} />
            {t("apiKeyNew")}
          </Action>
        )}
      </div>

      <div className="rd-apikeys-url">
        <span>{t("apiKeysBaseUrl")}</span>
        <code>{baseUrl}</code>
        <CopyButton text={baseUrl} label={t("copy")} />
      </div>

      {created.length > 0 && (
        <div className="rd-apikeys-created" role="status">
          <span className="rd-apikeys-created-label">
            {t("apiKeysCreatedOnce")}
          </span>
          {created.map((token) => (
            <div key={token.id} className="rd-apikeys-created-key">
              <span className="rd-apikeys-created-name">{token.name}</span>
              <code>{token.key}</code>
              <CopyButton text={token.key} label={t("copyKey")} />
            </div>
          ))}
        </div>
      )}

      {formOpen && (
        <form
          className="rd-apikeys-create"
          onSubmit={(e) => {
            e.preventDefault();
            if (!canSubmit) return;
            if (externalOn) {
              if (editingExt) {
                const f = extFields();
                updateExt.mutate({
                  ...editingExt,
                  name: f.name,
                  baseUrl: f.baseUrl,
                  key: f.key,
                  group: f.group ?? null,
                  expiredTime: f.expiredTime ?? null,
                  unlimitedQuota: f.unlimitedQuota,
                  remainQuota: f.remainQuota ?? null,
                });
              } else {
                addExt.mutate();
              }
            } else {
              create.mutate();
            }
          }}
        >
          {!editingExt && (
            <label className="rd-apikeys-toggle rd-apikeys-ext-toggle">
              <Switch
                checked={externalOn}
                onCheckedChange={(v) => {
                  setExternalOn(v);
                  if (v && !extBaseUrl) setExtBaseUrl(baseUrl);
                }}
              />
              <span>{t("apiKeyExternalToggle")}</span>
            </label>
          )}
          <div className="rd-apikeys-create-grid">
            <label className="rd-apikeys-field rd-apikeys-span2">
              <span>{t("apiKeyName")}</span>
              <Field
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={
                  externalOn
                    ? t("apiKeyExternalNamePlaceholder")
                    : t("apiKeyNamePlaceholder")
                }
                maxLength={64}
                autoFocus
              />
            </label>
            {externalOn && (
              <>
                <label className="rd-apikeys-field rd-apikeys-span2">
                  <span>{t("apiKeysBaseUrl")}</span>
                  <Field
                    value={extBaseUrl}
                    onChange={(e) => setExtBaseUrl(e.target.value)}
                    placeholder={t("apiKeyExternalBaseUrlPlaceholder")}
                  />
                </label>
                <label className="rd-apikeys-field rd-apikeys-span2">
                  <span>{t("apiKeyExternalKey")}</span>
                  <Field
                    value={extKey}
                    onChange={(e) => setExtKey(e.target.value)}
                    placeholder={t("apiKeyExternalKeyPlaceholder")}
                  />
                </label>
                <label className="rd-apikeys-field">
                  <span>{t("apiKeyGroup")}</span>
                  <Field
                    value={extGroup}
                    onChange={(e) => setExtGroup(e.target.value)}
                    placeholder={t("apiKeyOptional")}
                    maxLength={32}
                  />
                </label>
                <label className="rd-apikeys-field">
                  <span>{t("apiKeyExpiry")}</span>
                  <select
                    className="rd-input"
                    value={String(expirySeconds)}
                    onChange={(e) => setExpirySeconds(Number(e.target.value))}
                  >
                    {CREATE_EXPIRY_OPTIONS.map((o) => (
                      <option key={o.seconds} value={String(o.seconds)}>
                        {t(o.key)}
                      </option>
                    ))}
                  </select>
                </label>
              </>
            )}
            {!externalOn && (
              <>
                <label className="rd-apikeys-field">
                  <span>{t("apiKeyGroup")}</span>
                  <select
                    className="rd-input"
                    value={effectiveGroup}
                    onChange={(e) => {
                      setGroup(e.target.value);
                      setModelLimits(new Set());
                    }}
                    disabled={loading}
                  >
                    {groups.map((g) => (
                      <option key={g.name} value={g.name}>
                        {g.name}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="rd-apikeys-field">
                  <span>{t("apiKeyExpiry")}</span>
                  <select
                    className="rd-input"
                    value={String(expirySeconds)}
                    onChange={(e) => setExpirySeconds(Number(e.target.value))}
                  >
                    {CREATE_EXPIRY_OPTIONS.map((o) => (
                      <option key={o.seconds} value={String(o.seconds)}>
                        {t(o.key)}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="rd-apikeys-field">
                  <span>{t("apiKeyCount")}</span>
                  <Field
                    type="number"
                    min={1}
                    max={20}
                    value={String(count)}
                    onChange={(e) =>
                      setCount(
                        Math.max(1, Math.min(20, Number(e.target.value) || 1)),
                      )
                    }
                  />
                </label>
                {count > 1 && (
                  <span className="rd-muted rd-small rd-apikeys-span2">
                    {t("apiKeyCountHint")}
                  </span>
                )}
              </>
            )}
          </div>

          <div className="rd-apikeys-quota">
            <label className="rd-apikeys-toggle">
              <Switch checked={unlimited} onCheckedChange={setUnlimited} />
              <span>{t("apiKeyUnlimited")}</span>
            </label>
            {!unlimited && (
              <label className="rd-apikeys-field rd-apikeys-quota-field">
                <span>{t("apiKeyQuotaAmount", { unit: quotaUnitLabel })}</span>
                <Field
                  type="number"
                  min={0}
                  step="any"
                  value={quotaAmount}
                  onChange={(e) => setQuotaAmount(e.target.value)}
                  placeholder={t("apiKeyQuotaPlaceholder")}
                />
              </label>
            )}
          </div>

          {!externalOn && (
            <button
              type="button"
              className="rd-link rd-apikeys-advanced-toggle"
              onClick={() => setAdvancedOpen((v) => !v)}
            >
              {t("apiKeyAdvanced")}
              {advancedOpen ? " ▴" : " ▾"}
            </button>
          )}
          {!externalOn && advancedOpen && (
            <div className="rd-apikeys-advanced">
              <label className="rd-apikeys-toggle">
                <Switch
                  checked={modelLimitsOn}
                  onCheckedChange={setModelLimitsOn}
                />
                <span>{t("apiKeyModelLimits")}</span>
              </label>
              {modelLimitsOn && (
                <div className="rd-apikeys-models">
                  {modelsQuery.isPending && (
                    <span className="rd-muted rd-small">{t("loading")}</span>
                  )}
                  {modelsQuery.isSuccess && groupModels.length === 0 && (
                    <span className="rd-muted rd-small">
                      {t("apiKeyModelsEmpty")}
                    </span>
                  )}
                  {groupModels.map((m) => (
                    <label key={m.id} className="rd-apikeys-model">
                      <input
                        type="checkbox"
                        checked={modelLimits.has(m.id)}
                        onChange={(e) => {
                          const next = new Set(modelLimits);
                          if (e.target.checked) next.add(m.id);
                          else next.delete(m.id);
                          setModelLimits(next);
                        }}
                      />
                      <span>{m.id}</span>
                    </label>
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="rd-apikeys-edit-actions">
            <Action primary type="submit" disabled={!canSubmit}>
              {(externalOn ? (editingExt ? updateExt : addExt) : create)
                .isPending ? (
                <Loader2 size={13} className="rd-spin" />
              ) : null}
              {externalOn
                ? editingExt
                  ? t("save")
                  : t("apiKeyExternalSubmit")
                : count > 1
                  ? t("apiKeyCreateBatch", { count })
                  : t("apiKeyCreate")}
            </Action>
            <Action
              type="button"
              onClick={() => {
                resetForm();
                setFormOpen(false);
              }}
            >
              {t("cancel")}
            </Action>
          </div>
        </form>
      )}

      <ul className="rd-apikeys-list">
        {tokens.isPending && <li className="rd-muted">{t("loading")}</li>}
        {items.map((token) =>
          editingId === token.id ? (
            <li key={token.id} className="rd-apikeys-item is-editing">
              <TokenEditForm
                token={token}
                groups={groups}
                currency={currency}
                onDone={() => setEditingId(null)}
              />
            </li>
          ) : (
            <li key={token.id} className="rd-apikeys-item">
              <div className="rd-apikeys-item-main">
                <strong>{token.name}</strong>
                <span className="rd-muted">
                  {token.group} · {token.key || "sk-***"} ·{" "}
                  {formatCreated(token.createdTime)}
                </span>
                <span className="rd-muted rd-apikeys-item-meta">
                  {token.unlimitedQuota
                    ? t("apiKeyUnlimited")
                    : t("apiKeyQuotaUsage", {
                        remain: formatRelayQuota(
                          token.remainQuota,
                          currency ?? {},
                        ),
                        used: formatRelayQuota(token.usedQuota, currency ?? {}),
                      })}
                  {" · "}
                  {formatExpiry(token.expiredTime, t("expiryForever"))}
                </span>
              </div>
              {/* 停用徽标列固定占位：保持尾部三个操作图标的横向对齐 */}
              <span className="rd-apikeys-status rd-muted">
                {token.status !== 1 ? t("apiKeyDisabled") : ""}
              </span>
              <button
                type="button"
                className="rd-path-action"
                title={t("apiKeyApply")}
                aria-label={t("apiKeyApply")}
                disabled={applyingKeyId === token.id}
                onClick={() => {
                  setApplyingKeyId(token.id);
                  relayApi
                    .getApiTokenKey(token.id)
                    .then((key) =>
                      setApplyTarget({
                        id: `relay-${token.id}`,
                        name: token.name,
                        baseUrl,
                        key,
                      }),
                    )
                    .catch(() => toast.error(t("apiKeyCopyFailed")))
                    .finally(() => setApplyingKeyId(null));
                }}
              >
                {applyingKeyId === token.id ? (
                  <Loader2 size={14} className="rd-spin" />
                ) : (
                  <Zap size={14} />
                )}
              </button>
              <CopyTokenKey id={token.id} />
              <button
                type="button"
                className="rd-path-action"
                title={t("apiKeyEdit")}
                aria-label={t("apiKeyEdit")}
                onClick={() => setEditingId(token.id)}
              >
                <Pencil size={14} />
              </button>
              <button
                type="button"
                className="rd-path-action rd-apikeys-revoke"
                title={t("apiKeyRevoke")}
                aria-label={t("apiKeyRevoke")}
                disabled={revoke.isPending}
                onClick={() => setRevoking(token)}
              >
                <Trash2 size={14} />
              </button>
            </li>
          ),
        )}
        {extItems.map((cred) => (
          <li key={cred.id} className="rd-apikeys-item">
            <div className="rd-apikeys-item-main">
              <strong>{cred.name}</strong>
              <span className="rd-apikeys-ext-badge">
                {t("apiKeyExternalBadge")}
              </span>
              <span className="rd-muted">
                {cred.baseUrl} · {maskExtKey(cred.key)} ·{" "}
                {formatCreated(cred.createdAt)}
              </span>
              <span className="rd-muted rd-apikeys-item-meta">
                {cred.group ? `${cred.group} · ` : ""}
                {cred.unlimitedQuota
                  ? t("apiKeyUnlimited")
                  : cred.remainQuota != null
                    ? t("apiKeyExternalQuota", { amount: cred.remainQuota })
                    : ""}
                {cred.expiredTime != null &&
                  ` · ${formatExpiry(cred.expiredTime, t("expiryForever"))}`}
              </span>
            </div>
            <span className="rd-apikeys-status rd-muted" />
            <button
              type="button"
              className="rd-path-action"
              title={t("apiKeyApply")}
              aria-label={t("apiKeyApply")}
              onClick={() =>
                setApplyTarget({
                  id: `ext-${cred.id}`,
                  name: cred.name,
                  baseUrl: cred.baseUrl,
                  key: cred.key,
                })
              }
            >
              <Zap size={14} />
            </button>
            <CopyButton text={cred.key} label={t("copyKey")} />
            <button
              type="button"
              className="rd-path-action"
              title={t("apiKeyEdit")}
              aria-label={t("apiKeyEdit")}
              onClick={() => openEditExt(cred)}
            >
              <Pencil size={14} />
            </button>
            <button
              type="button"
              className="rd-path-action rd-apikeys-revoke"
              title={t("apiKeyRevoke")}
              aria-label={t("apiKeyRevoke")}
              disabled={removeExt.isPending}
              onClick={() => setRemovingExt(cred)}
            >
              <Trash2 size={14} />
            </button>
          </li>
        ))}
        {tokens.isSuccess && items.length === 0 && extItems.length === 0 && (
          <li className="rd-muted">{t("apiKeysEmpty")}</li>
        )}
      </ul>

      <ConfirmDialog
        open={revoking != null}
        onOpenChange={(open) => {
          if (!open) setRevoking(null);
        }}
        title={t("apiKeyRevokeTitle", { name: revoking?.name ?? "" })}
        body={t("apiKeyRevokeWarning")}
        confirmLabel={t("apiKeyRevoke")}
        danger
        busy={revoke.isPending}
        onConfirm={() => {
          const token = revoking;
          setRevoking(null);
          if (token) revoke.mutate(token.id);
        }}
      />
      <ConfirmDialog
        open={removingExt != null}
        onOpenChange={(open) => {
          if (!open) setRemovingExt(null);
        }}
        title={t("apiKeyExternalRemoveTitle", {
          name: removingExt?.name ?? "",
        })}
        body={t("apiKeyExternalRemoveWarning")}
        confirmLabel={t("apiKeyRevoke")}
        danger
        busy={removeExt.isPending}
        onConfirm={() => {
          const cred = removingExt;
          setRemovingExt(null);
          if (cred) removeExt.mutate(cred.id);
        }}
      />
      <ApplyCredentialDialog
        key={applyTarget?.id ?? "apply-none"}
        target={applyTarget}
        onClose={() => setApplyTarget(null)}
      />
    </section>
  );
}

const APPLY_TARGETS: RelayTarget[] = ["claude", "codex", "gemini", "grok"];

/**
 * 把凭据（本站 token 或外部登记的 key）写进本机工具：
 * 走 universal provider 链路（upsert → sync 物化子线路 → switch 激活），
 * 与模型中心"自建供应"同一套写入机制。
 */
function ApplyCredentialDialog({
  target,
  onClose,
}: {
  target: { id: string; name: string; baseUrl: string; key: string } | null;
  onClose: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [apps, setApps] = useState<Set<RelayTarget>>(new Set(["claude"]));
  const [model, setModel] = useState("");
  const [fetched, setFetched] = useState<string[]>([]);

  const fetchM = useMutation({
    mutationFn: async () => {
      const items = await universalApi.fetchProviderModels(
        target!.baseUrl.replace(/\/+$/, ""),
        target!.key,
      );
      return items.map((m) => m.id).filter(Boolean);
    },
    onSuccess: (ids) => {
      if (ids.length === 0) {
        toast.warning(t("noModelsFetched"));
      } else {
        setFetched(ids);
        if (!model) setModel(ids[0]);
        toast.success(t("modelsFetched", { count: ids.length }));
      }
    },
    onError: (e) => toast.error(String(e)),
  });

  const apply = useMutation({
    mutationFn: async () => {
      const m = model.trim() || undefined;
      const provider: UniversalProvider = {
        id: `cred-${target!.id}`,
        name: target!.name,
        providerType: "custom",
        apps: {
          claude: apps.has("claude"),
          codex: apps.has("codex"),
          gemini: apps.has("gemini"),
          grok: apps.has("grok"),
        },
        baseUrl: target!.baseUrl.replace(/\/+$/, ""),
        apiKey: target!.key,
        models: {
          claude: apps.has("claude") ? { model: m } : undefined,
          codex: apps.has("codex") ? { model: m } : undefined,
          gemini: apps.has("gemini") ? { model: m } : undefined,
          grok: apps.has("grok") ? { model: m } : undefined,
        },
      };
      await universalApi.upsert(provider);
      await universalApi.sync(provider.id);
      for (const app of APPLY_TARGETS) {
        if (apps.has(app)) await universalApi.activate(app, provider.id);
      }
    },
    onSuccess: () => {
      toast.success(t("apiKeyApplied"));
      onClose();
    },
    onError: (e) => toast.error(String(e)),
  });

  return (
    <Dialog
      open={target != null}
      onOpenChange={(o) => {
        if (!o) onClose();
      }}
    >
      <DialogContent className="rd-dialog">
        <DialogTitle>
          {t("apiKeyApplyTitle", { name: target?.name ?? "" })}
        </DialogTitle>
        <DialogDescription>{t("apiKeyApplyHint")}</DialogDescription>
        <div className="rd-apply-cred">
          <code className="rd-muted rd-small">{target?.baseUrl}</code>
          <fieldset>
            <legend>{t("providerTargets")}</legend>
            <div className="rd-check-row">
              {APPLY_TARGETS.map((app) => (
                <label key={app}>
                  <input
                    type="checkbox"
                    checked={apps.has(app)}
                    onChange={(e) => {
                      const next = new Set(apps);
                      if (e.target.checked) next.add(app);
                      else next.delete(app);
                      setApps(next);
                    }}
                  />
                  {app}
                </label>
              ))}
            </div>
          </fieldset>
          <label className="rd-apikeys-field">
            <span>{t("apiKeyApplyModel")}</span>
            <div className="rd-apply-cred-model">
              <Field
                list="rd-apply-fetched-models"
                value={model}
                onChange={(e) => setModel(e.target.value)}
                placeholder={t("apiKeyApplyModelPlaceholder")}
              />
              <Action
                type="button"
                onClick={() => fetchM.mutate()}
                disabled={fetchM.isPending}
              >
                {fetchM.isPending ? (
                  <Loader2 size={13} className="rd-spin" />
                ) : null}
                {t("fetchModels")}
              </Action>
            </div>
            <datalist id="rd-apply-fetched-models">
              {fetched.map((m) => (
                <option key={m} value={m} />
              ))}
            </datalist>
          </label>
        </div>
        <div className="rd-dialog-footer rd-dialog-footer--end">
          <Action onClick={onClose} disabled={apply.isPending}>
            {t("cancel")}
          </Action>
          <Action
            primary
            disabled={apps.size === 0 || apply.isPending}
            onClick={() => apply.mutate()}
          >
            {apply.isPending ? <Loader2 size={13} className="rd-spin" /> : null}
            {t("apiKeyApply")}
          </Action>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const CREATE_EXPIRY_OPTIONS = [
  { seconds: -1, key: "expiryForever" },
  { seconds: 3600, key: "expiry1h" },
  { seconds: 86400, key: "expiry1d" },
  { seconds: 7 * 86400, key: "expiry7d" },
  { seconds: 30 * 86400, key: "expiry30d" },
  { seconds: 90 * 86400, key: "expiry90d" },
] as const;
