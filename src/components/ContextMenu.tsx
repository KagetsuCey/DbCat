import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Loader2, X } from "lucide-react";
import { useI18n } from "@/i18n";

export interface ContextMenuItem {
  label: string;
  shortcut?: string;
  disabled?: boolean;
  danger?: boolean;
  dividerBefore?: boolean;
  onClick: () => void;
}

interface ContextMenuProps {
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
}

export function ContextMenu({ x, y, items, onClose }: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const maxLeft = Math.max(8, window.innerWidth - rect.width - 8);
    const maxTop = Math.max(8, window.innerHeight - rect.height - 8);
    setPos({
      left: Math.min(x, maxLeft),
      top: Math.min(y, maxTop),
    });
  }, [x, y]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onContext = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const onDismiss = () => onClose();
    window.addEventListener("mousedown", onDown);
    window.addEventListener("contextmenu", onContext, true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", onDismiss);
    window.addEventListener("resize", onDismiss);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("contextmenu", onContext, true);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", onDismiss);
      window.removeEventListener("resize", onDismiss);
    };
  }, [onClose]);

  return (
    <div
      ref={menuRef}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
      className="dbcat-pop fixed z-50 min-w-44 rounded-lg border py-1 text-xs"
      style={{
        left: pos.left,
        top: pos.top,
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-strong)",
      }}
    >
      {items.map((item, idx) => (
        <div key={`${item.label}-${idx}`}>
          {item.dividerBefore && (
            <div className="my-1 border-t" style={{ borderColor: "var(--border-subtle)" }} />
          )}
          <button
            type="button"
            disabled={item.disabled}
            onMouseDown={(e) => {
              // Keep focus and text selection intact inside inputs / CodeMirror.
              e.preventDefault();
            }}
            onClick={() => {
              if (item.disabled) return;
              onClose();
              item.onClick();
            }}
            className="flex w-full cursor-pointer items-center justify-between gap-4 px-3 py-1.5 text-left transition-colors hover:bg-white/10 disabled:cursor-default disabled:opacity-40 disabled:hover:bg-transparent"
            style={{ color: item.danger ? "var(--danger)" : "var(--text-primary)" }}
          >
            <span>{item.label}</span>
            {item.shortcut && (
              <span className="font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                {item.shortcut}
              </span>
            )}
          </button>
        </div>
      ))}
    </div>
  );
}

interface ActionDialogProps {
  title: string;
  description?: string;
  inputLabel?: string;
  initialValue?: string;
  checkboxLabel?: string;
  initialChecked?: boolean;
  danger?: boolean;
  onCancel: () => void;
  onConfirm: (value: string, checked: boolean) => Promise<void> | void;
}

export function ActionDialog({
  title,
  description,
  inputLabel,
  initialValue = "",
  checkboxLabel,
  initialChecked = false,
  danger = false,
  onCancel,
  onConfirm,
}: ActionDialogProps) {
  const { t } = useI18n();
  const [value, setValue] = useState(initialValue);
  const [checked, setChecked] = useState(initialChecked);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (inputLabel && !value.trim()) return;
    setBusy(true);
    try {
      await onConfirm(value.trim(), checked);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <form
        onSubmit={(e) => {
          void handleSubmit(e);
        }}
        className="dbcat-modal w-full max-w-md overflow-hidden rounded-xl border"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-strong)",
        }}
      >
        <div
          className="flex items-center justify-between border-b px-4 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <h3 className="text-sm font-semibold">{title}</h3>
          <button
            type="button"
            onClick={onCancel}
            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 px-4 py-4 text-[13px] select-text">
          {description && (
            <p className="leading-relaxed" style={{ color: "var(--text-secondary)" }}>
              {description}
            </p>
          )}
          {inputLabel && (
            <label className="block">
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {inputLabel}
              </span>
              <input
                type="text"
                autoFocus
                required
                value={value}
                onChange={(e) => setValue(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-strong)",
                  color: "var(--text-primary)",
                }}
              />
            </label>
          )}
          {checkboxLabel && (
            <label className="flex cursor-pointer items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={checked}
                onChange={(e) => setChecked(e.target.checked)}
              />
              <span style={{ color: "var(--text-secondary)" }}>{checkboxLabel}</span>
            </label>
          )}
        </div>

        <div
          className="flex items-center justify-end gap-2 border-t px-4 py-3"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
          }}
        >
          <button
            type="button"
            onClick={onCancel}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              color: "var(--text-secondary)",
            }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="submit"
            disabled={busy}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 text-xs font-medium disabled:opacity-50"
            style={{
              backgroundColor: danger ? "var(--danger)" : "var(--accent)",
              color: danger ? "#ffffff" : "var(--accent-fg)",
            }}
          >
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t("dialog.confirm")}
          </button>
        </div>
      </form>
    </div>
  );
}
