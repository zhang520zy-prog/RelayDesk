import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { Sheet } from "./Sheet";
import { transport, asApiError } from "@/lib/api";
import type { ModelOptionsResponse } from "@/lib/api/types";

interface Props {
  open: boolean;
  sid: string;
  onClose: () => void;
  onApplied: () => void;
}

/**
 * Model/thinking-effort override. Candidates, availability, timing wording all
 * come from the server — the client never invents model names or free input.
 */
export function OverrideSheet({ open, sid, onClose, onApplied }: Props) {
  const { t } = useTranslation();
  const [options, setOptions] = useState<ModelOptionsResponse | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [selectedModel, setSelectedModel] = useState<string | undefined>();
  const [selectedEffort, setSelectedEffort] = useState<string | undefined>();
  const [scope, setScope] = useState<"next_turn" | "session">("session");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setOptions(null);
    setLoadError(false);
    setError(null);
    setSelectedModel(undefined);
    setSelectedEffort(undefined);
    void transport
      .getModelOptions(sid)
      .then((res) => {
        setOptions(res);
        setSelectedModel(res.current.effective);
        setSelectedEffort(res.current.effort);
        setScope(res.current.scope ?? "session");
      })
      .catch(() => setLoadError(true));
  }, [open, sid]);

  const model = options?.models.find((m) => m.id === selectedModel);
  const effortsSupported = (model?.efforts.length ?? 0) > 0;
  const dirty =
    options &&
    (selectedModel !== options.current.effective ||
      selectedEffort !== options.current.effort ||
      scope !== (options.current.scope ?? "session"));

  const apply = async () => {
    if (!options || busy) return;
    setBusy(true);
    setError(null);
    try {
      await transport.putOverride(
        sid,
        { model: selectedModel, effort: effortsSupported ? selectedEffort : undefined, scope },
        crypto.randomUUID(),
      );
      onApplied();
      onClose();
    } catch (err) {
      const apiErr = asApiError(err);
      setError(
        apiErr.code === "option_unavailable"
          ? t("error.optionUnavailable")
          : apiErr.isRateLimited
            ? t("error.rateLimited")
            : t("common.unknownError"),
      );
    } finally {
      setBusy(false);
    }
  };

  const restoreDefault = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await transport.deleteOverride(sid, crypto.randomUUID());
      onApplied();
      onClose();
    } catch {
      setError(t("common.unknownError"));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet open={open} onClose={onClose} label={t("override.title")}>
      <h2 className="text-base font-semibold mb-3">{t("override.title")}</h2>

      {!options && !loadError && (
        <div className="flex flex-col gap-2 py-2">
          <div className="rdm-skeleton" style={{ height: 44 }} />
          <div className="rdm-skeleton" style={{ height: 44 }} />
          <div className="rdm-skeleton" style={{ height: 44 }} />
        </div>
      )}

      {loadError && (
        <button
          className="w-full text-center text-sm text-rd-muted py-6"
          onClick={() => {
            setLoadError(false);
            setOptions(null);
            void transport
              .getModelOptions(sid)
              .then((res) => {
                setOptions(res);
                setSelectedModel(res.current.effective);
                setSelectedEffort(res.current.effort);
              })
              .catch(() => setLoadError(true));
          }}
        >
          {t("list.loadError")}
        </button>
      )}

      {options && (
        <div className="flex flex-col gap-4 pb-3">
          <div>
            <div className="text-[13px] font-semibold text-rd-muted mb-2">{t("override.modelSection")}</div>
            <div className="flex flex-col gap-1.5">
              {options.models.map((m) => {
                const selected = selectedModel === m.id;
                return (
                  <button
                    key={m.id}
                    disabled={!m.available}
                    onClick={() => {
                      setSelectedModel(m.id);
                      if (!m.efforts.includes(selectedEffort ?? "")) {
                        setSelectedEffort(m.efforts[m.efforts.length - 1]);
                      }
                    }}
                    className={`rdm-row flex items-center justify-between px-3.5 rounded-control border text-left ${
                      selected ? "font-medium" : ""
                    } ${!m.available ? "opacity-50" : ""}`}
                    style={{
                      borderColor: selected ? "var(--rd-teal)" : "var(--rd-line)",
                      background: selected ? "var(--rd-soft)" : "var(--rd-surface)",
                    }}
                  >
                    <span className="font-mono text-sm truncate">{m.label}</span>
                    <span className="flex items-center gap-2 flex-none">
                      {m.available ? (
                        selected && <Check size={16} style={{ color: "var(--rd-teal)" }} />
                      ) : (
                        <span className="text-xs text-rd-muted">
                          {t(`override.unavailable.${m.unavailableReason?.code ?? "unknown"}`)}
                        </span>
                      )}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          <div>
            <div className="text-[13px] font-semibold text-rd-muted mb-2">{t("override.effortSection")}</div>
            {effortsSupported ? (
              <div className="rdm-segment">
                {model!.efforts.map((e) => (
                  <button key={e} data-active={selectedEffort === e} onClick={() => setSelectedEffort(e)}>
                    {t(`override.effort.${e}`, { defaultValue: e })}
                  </button>
                ))}
              </div>
            ) : (
              <p className="text-sm text-rd-muted">{t("override.effortUnsupported")}</p>
            )}
          </div>

          <div>
            <div className="text-[13px] font-semibold text-rd-muted mb-2">{t("override.scopeSection")}</div>
            <div className="rdm-segment">
              <button data-active={scope === "next_turn"} onClick={() => setScope("next_turn")}>
                {t("override.scopeNextTurn")}
              </button>
              <button data-active={scope === "session"} onClick={() => setScope("session")}>
                {t("override.scopeSession")}
              </button>
            </div>
          </div>

          <p className="text-xs text-rd-muted leading-relaxed">
            {options.applyTiming === "next_turn" ? t("override.timingNextTurn") : t("override.timingNextRequest")}
            {" · "}
            {t("override.costNote")}
          </p>

          {error && (
            <p className="text-sm" style={{ color: "var(--rd-danger)" }}>
              {error}
            </p>
          )}

          <div className="flex gap-2.5">
            <button className="rdm-btn rdm-btn-primary flex-1" disabled={!dirty || busy} onClick={() => void apply()}>
              {busy ? <span className="rdm-spinner" /> : t("common.apply")}
            </button>
            {options.current.overridden && (
              <button className="rdm-btn rdm-btn-secondary" disabled={busy} onClick={() => void restoreDefault()}>
                {t("override.restoreDefault")}
              </button>
            )}
          </div>
        </div>
      )}
    </Sheet>
  );
}
