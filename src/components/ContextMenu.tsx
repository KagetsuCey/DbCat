import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Loader2, X } from "lucide-react";
import { useI18n } from "@/i18n";

export interface ContextMenuItem {
  label: string;
  icon?: React.ReactNode;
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
  const [activeIndex, setActiveIndex] = useState<number>(-1);
  const hasAnyIcon = items.some((item) => Boolean(item.icon));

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
  }, [x, y, items]);

  useEffect(() => {
    setActiveIndex(-1);
  }, [items]);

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
      if (e.key === "Escape") {
        onClose();
        return;
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const enabledIndices = items
          .map((item, idx) => (item.disabled ? -1 : idx))
          .filter((idx) => idx >= 0);
        if (enabledIndices.length === 0) return;
        setActiveIndex((prev) => {
          const curPos = enabledIndices.indexOf(prev);
          if (e.key === "ArrowDown") {
            return enabledIndices[(curPos + 1) % enabledIndices.length];
          }
          return enabledIndices[(curPos - 1 + enabledIndices.length) % enabledIndices.length];
        });
        return;
      }
      if (e.key === "Enter" && activeIndex >= 0) {
        const target = items[activeIndex];
        if (target && !target.disabled) {
          e.preventDefault();
          onClose();
          target.onClick();
        }
      }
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
  }, [onClose, items, activeIndex]);

  return (
    <div
      ref={menuRef}
      role="menu"
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
      className="dbcat-pop fixed z-50 min-w-48 rounded-lg border py-1 text-xs"
      style={{
        left: pos.left,
        top: pos.top,
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-strong)",
      }}
    >
      {items.map((item, idx) => {
        const isActive = idx === activeIndex && !item.disabled;
        return (
          <div key={`${item.label}-${idx}`}>
            {item.dividerBefore && (
              <div className="my-1 border-t" style={{ borderColor: "var(--border-subtle)" }} />
            )}
            <button
              type="button"
              role="menuitem"
              disabled={item.disabled}
              onMouseEnter={() => {
                if (!item.disabled) setActiveIndex(idx);
              }}
              onMouseDown={(e) => {
                // Keep focus and text selection intact inside inputs / CodeMirror.
                e.preventDefault();
              }}
              onClick={() => {
                if (item.disabled) return;
                onClose();
                item.onClick();
              }}
              className="dbcat-row-hover flex w-full cursor-pointer items-center justify-between gap-4 px-3 py-1.5 text-left disabled:cursor-default disabled:opacity-40 disabled:hover:bg-transparent"
              style={{
                color: item.danger ? "var(--danger)" : "var(--text-primary)",
                backgroundColor: isActive ? "var(--bg-hover)" : undefined,
              }}
            >
              <span className="flex min-w-0 items-center gap-2">
                {hasAnyIcon && (
                  <span
                    className="flex h-3.5 w-3.5 shrink-0 items-center justify-center opacity-80"
                    style={{ color: item.danger ? "var(--danger)" : "var(--text-secondary)" }}
                  >
                    {item.icon}
                  </span>
                )}
                <span className="truncate">{item.label}</span>
              </span>
              {item.shortcut && (
                <span
                  className="shrink-0 font-mono text-[10px]"
                  style={{ color: "var(--text-muted)" }}
                >
                  {item.shortcut}
                </span>
              )}
            </button>
          </div>
        );
      })}
    </div>
  );
}

interface ActionDialogProps {
  title: string;
  description?: string;
  inputLabel?: string;
  initialValue?: string;
  inputPlaceholder?: string;
  selectLabel?: string;
  selectOptions?: { value: string; label: string }[];
  initialSelect?: string;
  checkboxLabel?: string;
  initialChecked?: boolean;
  confirmMatchText?: string;
  confirmMatchPlaceholder?: string;
  danger?: boolean;
  onCancel: () => void;
  onConfirm: (value: string, checked: boolean, selected: string) => Promise<void> | void;
}

export function ActionDialog({
  title,
  description,
  inputLabel,
  initialValue = "",
  inputPlaceholder,
  selectLabel,
  selectOptions,
  initialSelect,
  checkboxLabel,
  initialChecked = false,
  confirmMatchText,
  confirmMatchPlaceholder,
  danger = false,
  onCancel,
  onConfirm,
}: ActionDialogProps) {
  const { t } = useI18n();
  const [value, setValue] = useState(initialValue);
  const [selected, setSelected] = useState(
    initialSelect ?? selectOptions?.[0]?.value ?? "",
  );
  const [checked, setChecked] = useState(initialChecked);
  const [matchInput, setMatchInput] = useState("");
  const [busy, setBusy] = useState(false);

  const matchOk = !confirmMatchText || matchInput.trim() === confirmMatchText;
  const inputOk = !inputLabel || value.trim().length > 0;
  const canSubmit = !busy && matchOk && inputOk;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSubmit) return;
    setBusy(true);
    try {
      await onConfirm(value.trim(), checked, selected);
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
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded"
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
                placeholder={inputPlaceholder}
                onChange={(e) => setValue(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-strong)",
                  color: "var(--text-primary)",
                }}
              />
            </label>
          )}
          {selectLabel && selectOptions && selectOptions.length > 0 && (
            <label className="block">
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {selectLabel}
              </span>
              <select
                value={selected}
                onChange={(e) => setSelected(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-strong)",
                  color: "var(--text-primary)",
                }}
              >
                {selectOptions.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
          )}
          {confirmMatchText && (
            <label className="block">
              <input
                type="text"
                autoFocus
                value={matchInput}
                placeholder={confirmMatchPlaceholder ?? confirmMatchText}
                onChange={(e) => setMatchInput(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-[var(--danger)]"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: matchOk ? "var(--success)" : "var(--border-strong)",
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
            className="dbcat-icon-btn cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              color: "var(--text-secondary)",
            }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="submit"
            disabled={!canSubmit}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 text-xs font-medium disabled:cursor-not-allowed disabled:opacity-45"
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
