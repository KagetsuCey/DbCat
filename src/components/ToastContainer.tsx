import { AlertTriangle, CheckCircle2, Info, X, XCircle } from "lucide-react";
import { useI18n } from "@/i18n";
import { type ToastItem, useWorkbenchStore } from "@/store/workbench";

function getToastAccent(level: ToastItem["level"]) {
  switch (level) {
    case "success":
      return { color: "var(--success)", Icon: CheckCircle2 };
    case "warn":
      return { color: "var(--warning)", Icon: AlertTriangle };
    case "error":
      return { color: "var(--danger)", Icon: XCircle };
    default:
      return { color: "var(--accent)", Icon: Info };
  }
}

export function ToastContainer() {
  const { t } = useI18n();
  const toasts = useWorkbenchStore((s) => s.toasts);
  const dismissToast = useWorkbenchStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  return (
    <div
      className="pointer-events-none fixed right-4 bottom-10 z-[60] flex w-full max-w-sm flex-col gap-2"
      aria-live="polite"
      aria-atomic="false"
    >
      {toasts.map((toast) => {
        const { color, Icon } = getToastAccent(toast.level);
        return (
          <div
            key={toast.id}
            role="status"
            className="dbcat-toast pointer-events-auto flex items-start gap-2.5 overflow-hidden rounded-lg border py-2.5 pr-2.5 pl-3 text-[13px]"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-strong)",
              borderLeftWidth: "3px",
              borderLeftColor: color,
              color: "var(--text-primary)",
            }}
          >
            <Icon className="mt-0.5 h-4 w-4 shrink-0" style={{ color }} />
            <span className="min-w-0 flex-1 break-words leading-snug">{toast.message}</span>
            <button
              type="button"
              onClick={() => dismissToast(toast.id)}
              aria-label={t("toast.dismiss")}
              className="dbcat-icon-btn -mt-0.5 -mr-0.5 flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded"
              style={{ color: "var(--text-muted)" }}
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
