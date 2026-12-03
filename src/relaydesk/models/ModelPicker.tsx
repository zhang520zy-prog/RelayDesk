import { useEffect, useMemo, useRef, useState } from "react";
import * as Menu from "@radix-ui/react-dropdown-menu";
import { Activity, Check, ChevronDown, Search, Star } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { RelayModelInfo } from "@/lib/api/relay";
import "./model-picker.css";

const FAVORITES_KEY = "relaydesk.view.model-favorites";
const COLLAPSE_LIMIT = 8;

function readFavorites(): Set<string> {
  try {
    const raw = localStorage.getItem(FAVORITES_KEY);
    const list = raw ? JSON.parse(raw) : [];
    return new Set(
      Array.isArray(list) ? list.filter((x) => typeof x === "string") : [],
    );
  } catch {
    return new Set();
  }
}

function useModelFavorites() {
  const [favorites, setFavorites] = useState<Set<string>>(readFavorites);
  const toggle = (id: string) => {
    setFavorites((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      try {
        localStorage.setItem(FAVORITES_KEY, JSON.stringify([...next]));
      } catch {
        // 存储不可用时仅本次会话有效
      }
      return next;
    });
  };
  return [favorites, toggle] as const;
}

export function ModelPicker({
  group,
  models,
  value,
  disabled,
  onSelect,
  deadModels,
  deepChecked = false,
  checking = false,
  hasToken = true,
  onProbe,
}: {
  group: string;
  models: RelayModelInfo[];
  value: string;
  disabled?: boolean;
  onSelect: (id: string) => void;
  /** 深测判定不可用的模型 id（小写）——目录广告≠可用 */
  deadModels?: Set<string>;
  /** 已做过逐模型深测 */
  deepChecked?: boolean;
  /** 深测进行中 */
  checking?: boolean;
  /** 分组是否已建 key（noToken 时实测会先自动建 key） */
  hasToken?: boolean;
  /** 触发逐模型深测（真实请求，每个模型一次） */
  onProbe?: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [favorites, toggleFavorite] = useModelFavorites();
  const searchRef = useRef<HTMLInputElement>(null);

  // Radix 菜单打开时把焦点交给面板本身,下一帧再转给搜索框
  useEffect(() => {
    if (!open) return;
    const id = setTimeout(() => searchRef.current?.focus(), 0);
    return () => clearTimeout(id);
  }, [open]);

  const { pinned, rest } = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = q
      ? models.filter((m) =>
          [m.id, m.description ?? "", ...(m.tags ?? [])].some((s) =>
            s.toLowerCase().includes(q),
          ),
        )
      : models;
    return {
      pinned: list.filter((m) => favorites.has(m.id)),
      rest: list.filter((m) => !favorites.has(m.id)),
    };
  }, [models, query, favorites]);

  const searching = query.trim().length > 0;
  const visibleRest =
    expanded || searching ? rest : rest.slice(0, COLLAPSE_LIMIT);
  const hiddenCount = rest.length - visibleRest.length;
  const firstVisible = pinned[0] ?? visibleRest[0];

  const pick = (id: string) => {
    onSelect(id);
    setOpen(false);
  };

  const renderRow = (m: RelayModelInfo) => {
    const fav = favorites.has(m.id);
    const dead = deadModels?.has(m.id.toLowerCase()) ?? false;
    return (
      <div className="rd-picker-row" key={m.id}>
        <Menu.Item asChild textValue={m.id} onSelect={() => pick(m.id)}>
          <button
            type="button"
            className={`rd-picker-item ${m.id === value ? "is-active" : ""} ${dead ? "is-dead" : ""}`}
            title={dead ? t("modelUnavailable") : m.description || undefined}
          >
            <span className="rd-picker-check" aria-hidden>
              {m.id === value && <Check size={13} />}
            </span>
            <span className="rd-picker-id">{m.id}</span>
            {dead && (
              <em className="rd-picker-dead">{t("modelUnavailable")}</em>
            )}
            {m.quotaType === 1 && (
              <em className="rd-picker-tag">{t("perCall")}</em>
            )}
          </button>
        </Menu.Item>
        <button
          type="button"
          className={`rd-picker-star ${fav ? "is-fav" : ""}`}
          aria-label={t("toggleFavorite", { model: m.id })}
          aria-pressed={fav}
          onClick={(e) => {
            e.stopPropagation();
            toggleFavorite(m.id);
          }}
        >
          <Star size={13} aria-hidden />
        </button>
      </div>
    );
  };

  return (
    <Menu.Root
      open={open}
      onOpenChange={(o) => {
        setOpen(o);
        if (!o) {
          setQuery("");
          setExpanded(false);
        }
      }}
    >
      <Menu.Trigger asChild>
        <button
          type="button"
          className="rd-select rd-picker-trigger"
          disabled={disabled || !models.length}
          aria-label={t("selectModelIn", { group })}
        >
          <span
            className={`rd-picker-current ${deadModels?.has(value.toLowerCase()) ? "is-dead" : ""}`}
          >
            {value || "—"}
          </span>
          {deadModels?.has(value.toLowerCase()) && (
            <em className="rd-picker-dead">{t("modelUnavailable")}</em>
          )}
          <ChevronDown size={14} aria-hidden />
        </button>
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content
          className="rd-menu rd-picker"
          align="start"
          sideOffset={6}
          collisionPadding={12}
        >
          <div className="rd-picker-search">
            <Search size={14} aria-hidden />
            <input
              ref={searchRef}
              className="rd-picker-input"
              placeholder={t("searchModels")}
              aria-label={t("searchModels")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  if (firstVisible) pick(firstVisible.id);
                  e.preventDefault();
                }
                // 放行方向键给菜单做高亮移动,其余键不上冒到菜单
                if (e.key !== "ArrowDown" && e.key !== "ArrowUp") {
                  e.stopPropagation();
                }
              }}
            />
          </div>
          <div className="rd-picker-list">
            {pinned.length > 0 && (
              <>
                <div className="rd-menu-label">{t("favoriteModels")}</div>
                {pinned.map(renderRow)}
              </>
            )}
            {visibleRest.length > 0 && (
              <>
                {pinned.length > 0 && (
                  <div className="rd-menu-label">{t("allModels")}</div>
                )}
                {visibleRest.map(renderRow)}
              </>
            )}
            {hiddenCount > 0 && (
              <Menu.Item
                asChild
                textValue={t("showMoreModels", { count: hiddenCount })}
                onSelect={(e) => {
                  e.preventDefault();
                  setExpanded(true);
                }}
              >
                <button type="button" className="rd-picker-more">
                  {t("showMoreModels", { count: hiddenCount })}
                </button>
              </Menu.Item>
            )}
            {pinned.length === 0 && visibleRest.length === 0 && (
              <div className="rd-picker-empty">{t("noModelsMatch")}</div>
            )}
          </div>
          <div className="rd-picker-foot">
            {checking ? (
              <span className="rd-picker-foot-note is-checking">
                <Activity size={12} aria-hidden />
                {t("probing")}
              </span>
            ) : deepChecked ? (
              <span className="rd-picker-foot-note">
                {(deadModels?.size ?? 0) > 0
                  ? t("probeDeadCount", { count: deadModels?.size ?? 0 })
                  : t("probeAllOk")}
              </span>
            ) : (
              <button
                type="button"
                className="rd-picker-probe"
                onClick={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  onProbe?.();
                }}
              >
                <Activity size={12} aria-hidden />
                {hasToken ? t("probeUntested") : t("probeNoToken")}
              </button>
            )}
          </div>
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}
