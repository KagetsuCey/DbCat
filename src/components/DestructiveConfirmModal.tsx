import { useEffect } from "react";
import { AlertTriangle, X } from "lucide-react";
import { type MessageKey, useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function DestructiveConfirmModal() {
  const { t } = useI18n();
  const pending = useWorkbenchStore((s) => s.pendingDestructive);
  const cancel = useWorkbenchStore((s) => s.cancelPendingDestructive);
  const confirm = useWorkbenchStore((s) => s.confirmPendingDestructive);

  useEffect(() => {
    if (!pending) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") cancel();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [pending, cancel]);

  if (!pending) return null;

  const reasonLabel = (reason: string) => {
    const key = `guard.${reason}` as MessageKey;
    return t(key);
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) cancel();
      }}
    >
      <div
        className="dbcat-modal w-full max-w-lg overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--danger)" }}
      >
        <div
          className="flex items-center justify-between border-b px-4 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <AlertTriangle className="h-4 w-4" style={{ color: "var(--danger)" }} />
            <h3 className="text-sm font-semibold">{t("guard.title")}</h3>
            <span
              className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px]"
              style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}
            >
              <span
                className="h-2 w-2 rounded-full"
                style={{ backgroundColor: pending.colorTag ?? "var(--warning)" }}
              />
              {pending.connectionName}
            </span>
          </div>
          <button
            type="button"
            onClick={cancel}
            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 px-4 py-4 text-xs select-text">
          <p style={{ color: "var(--text-secondary)" }}>{t("guard.desc")}</p>
          <ul className="max-h-56 space-y-2 overflow-y-auto">
            {pending.warnings.map((w, idx) => (
              <li
                key={idx}
                className="rounded border p-2.5"
                style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-canvas)" }}
              >
                <div className="mb-1 font-medium" style={{ color: "var(--danger)" }}>
                  #{w.statement_index + 1} · {reasonLabel(w.reason)}
                </div>
                <pre className="font-mono text-[11px] break-all whitespace-pre-wrap">
                  {w.statement_preview}
                </pre>
              </li>
            ))}
          </ul>
        </div>

        <div
          className="flex justify-end gap-2 border-t px-4 py-3"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <button
            type="button"
            onClick={cancel}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="button"
            onClick={() => {
              void confirm();
            }}
            className="cursor-pointer rounded px-3.5 py-1.5 text-xs font-medium text-white"
            style={{ backgroundColor: "var(--danger)" }}
          >
            {t("guard.execute")}
          </button>
        </div>
      </div>
    </div>
  );
}
