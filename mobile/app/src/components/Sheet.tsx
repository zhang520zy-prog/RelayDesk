import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

/**
 * Bottom sheet with swipe-down-to-close. Closing never destroys content state:
 * the parent owns the draft and decides what survives (see FollowupSheet usage).
 */
export function Sheet({
  open,
  onClose,
  children,
  label,
}: {
  open: boolean;
  onClose: () => void;
  children: ReactNode;
  label?: string;
}) {
  const [closing, setClosing] = useState(false);
  const [dragY, setDragY] = useState(0);
  const startY = useRef<number | null>(null);
  const sheetRef = useRef<HTMLDivElement>(null);

  const animateClose = useCallback(() => {
    setClosing(true);
    setTimeout(onClose, 170);
  }, [onClose]);

  useEffect(() => {
    if (open) {
      setClosing(false);
      setDragY(0);
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") animateClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open, animateClose]);

  if (!open) return null;

  const onTouchStart = (e: React.TouchEvent) => {
    // only the grabber/header zone initiates a close-drag
    if ((e.target as HTMLElement).closest("[data-sheet-handle]")) {
      startY.current = e.touches[0].clientY;
    }
  };
  const onTouchMove = (e: React.TouchEvent) => {
    if (startY.current === null) return;
    const dy = Math.max(0, e.touches[0].clientY - startY.current);
    setDragY(dy);
  };
  const onTouchEnd = () => {
    if (startY.current === null) return;
    startY.current = null;
    if (dragY > 90) animateClose();
    else setDragY(0);
  };

  return (
    <>
      <div className="rdm-sheet-backdrop" onClick={animateClose} />
      <div
        ref={sheetRef}
        role="dialog"
        aria-label={label}
        className={`rdm-sheet ${closing ? "rdm-sheet-closing" : ""}`}
        style={dragY ? { transform: `translateY(${dragY}px)`, transition: "none" } : undefined}
        onTouchStart={onTouchStart}
        onTouchMove={onTouchMove}
        onTouchEnd={onTouchEnd}
      >
        <div data-sheet-handle className="cursor-grab pt-1 pb-1" style={{ touchAction: "none" }}>
          <div className="rdm-sheet-grabber" />
        </div>
        <div className="overflow-y-auto px-5 pb-2 safe-bottom-bar" style={{ touchAction: "pan-y" }}>
          {children}
        </div>
      </div>
    </>
  );
}
