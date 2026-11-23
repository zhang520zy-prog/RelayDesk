import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { Action } from "./ui";

/** 危险操作确认弹窗：替代 window.confirm，统一文案与样式。
 *  usage:
 *    <ConfirmDialog open={...} onOpenChange={...} title={...} body={...}
 *      confirmLabel={...} onConfirm={...} />
 *  或命令式 hook：const ask = useConfirm(); ask({...}).then(ok => ...)
 */
export function ConfirmDialog({
  open,
  onOpenChange,
  title,
  body,
  confirmLabel,
  danger = false,
  busy = false,
  onConfirm,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  body?: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
}) {
  const { t } = useTranslation("relaydesk");
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="rd-dialog rd-confirm">
        <div className="rd-dialog-top">
          <DialogTitle>{title}</DialogTitle>
        </div>
        {body && (
          <DialogDescription className="rd-confirm-body">
            {body}
          </DialogDescription>
        )}
        <div className="rd-dialog-footer rd-dialog-footer--end">
          <Action onClick={() => onOpenChange(false)} disabled={busy}>
            {t("cancel")}
          </Action>
          <Action
            primary={!danger}
            className={danger ? "rd-danger-button" : undefined}
            disabled={busy}
            onClick={onConfirm}
          >
            {confirmLabel}
          </Action>
        </div>
      </DialogContent>
    </Dialog>
  );
}

type Ask = {
  title: string;
  body?: ReactNode;
  confirmLabel: string;
  danger?: boolean;
};

/** 命令式确认：返回 Promise<boolean>。用于事件处理函数里顺手替换 window.confirm */
export function useConfirm() {
  const [state, setState] = useState<
    (Ask & { resolve: (ok: boolean) => void }) | null
  >(null);
  const ask = (a: Ask) =>
    new Promise<boolean>((resolve) => setState({ ...a, resolve }));
  const node = (
    <ConfirmDialog
      open={state != null}
      onOpenChange={(open) => {
        if (!open && state) {
          state.resolve(false);
          setState(null);
        }
      }}
      title={state?.title ?? ""}
      body={state?.body}
      confirmLabel={state?.confirmLabel ?? ""}
      danger={state?.danger}
      onConfirm={() => {
        state?.resolve(true);
        setState(null);
      }}
    />
  );
  return { ask, node };
}
