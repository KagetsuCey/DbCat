import { useEffect, useRef } from "react";
import { Trash2, X } from "lucide-react";
import { useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function BottomPanel() {
  const { t } = useI18n();
  const height = useWorkbenchStore((s) => s.bottomPanelHeight);
  const setHeight = useWorkbenchStore((s) => s.setBottomPanelHeight);
  const toggleBottomPanel = useWorkbenchStore((s) => s.toggleBottomPanel);
  const logs = useWorkbenchStore((s) => s.logs);
  const clearLogs = useWorkbenchStore((s) => s.clearLogs);
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
    };
  }, []);

  const startResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    cleanupResizeRef.current?.();
    const startY = event.clientY;
    const startHeight = height;

    const onMove = (e: MouseEvent) => {
      setHeight(startHeight + (startY - e.clientY));
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      cleanupResizeRef.current = null;
    };

    cleanupResizeRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
  };

  const levelColor = (level: "info" | "warn" | "error") => {
    if (level === "error") return "var(--danger)";
    if (level === "warn") return "var(--warning)";
    return "var(--accent)";
  };

  return (
    <div
      className="relative flex shrink-0 flex-col border-t"
      style={{
        height,
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div
        role="separator"
        aria-orientation="horizontal"
        onMouseDown={startResize}
        className="absolute top-0 left-0 h-1 w-full cursor-row-resize transition-colors hover:bg-sky-400/50"
      />

      <div
        className="flex h-8 shrink-0 items-center justify-between border-b px-3.5"
        style={{ borderColor: "var(--border-subtle)" }}
      >
        <span
          className="text-xs font-semibold uppercase tracking-wider"
          style={{ color: "var(--text-secondary)" }}
        >
          {t("bottomPanel.title")}
        </span>
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={clearLogs}
            title={t("bottomPanel.clearLogs")}
            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={toggleBottomPanel}
            title={t("bottomPanel.hidePanel")}
            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto px-3.5 py-2 font-mono text-xs leading-6 select-text">
        {logs.length === 0 ? (
          <div style={{ color: "var(--text-muted)" }}>{t("bottomPanel.empty")}</div>
        ) : (
          logs.map((entry) => (
            <div key={entry.id} className="flex gap-2">
              <span className="shrink-0" style={{ color: "var(--text-muted)" }}>
                [{entry.timestamp}]
              </span>
              <span className="w-11 shrink-0 uppercase" style={{ color: levelColor(entry.level) }}>
                {entry.level}
              </span>
              <span style={{ color: "var(--text-primary)" }}>
                {entry.key ? t(entry.key, entry.params) : entry.message}
              </span>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
