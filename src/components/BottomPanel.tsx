import { useEffect, useRef, useState } from "react";
import {
  BookMarked,
  CheckCircle2,
  Copy,
  FileCode2,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function BottomPanel() {
  const { t } = useI18n();
  const height = useWorkbenchStore((s) => s.bottomPanelHeight);
  const setHeight = useWorkbenchStore((s) => s.setBottomPanelHeight);
  const toggleBottomPanel = useWorkbenchStore((s) => s.toggleBottomPanel);
  const bottomPanelTab = useWorkbenchStore((s) => s.bottomPanelTab);
  const setBottomPanelTab = useWorkbenchStore((s) => s.setBottomPanelTab);
  const logs = useWorkbenchStore((s) => s.logs);
  const clearLogs = useWorkbenchStore((s) => s.clearLogs);
  const queryHistory = useWorkbenchStore((s) => s.queryHistory);
  const clearQueryHistoryAction = useWorkbenchStore((s) => s.clearQueryHistoryAction);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openSnippetsModal = useWorkbenchStore((s) => s.openSnippetsModal);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
    };
  }, []);

  const copyText = (text: string) => {
    void navigator.clipboard
      .writeText(text)
      .then(() => {
        const preview = text.length > 42 ? `${text.slice(0, 42)}…` : text;
        pushToast("info", t("toast.copied", { text: preview }), 2200);
      })
      .catch(() => {});
  };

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
        className="absolute top-0 left-0 h-1 w-full cursor-row-resize transition-colors hover:bg-[var(--accent)]/40"
      />

      <div
        className="flex h-8 shrink-0 items-center justify-between border-b px-2"
        style={{ borderColor: "var(--border-subtle)" }}
      >
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setBottomPanelTab("logs")}
            className="cursor-pointer rounded px-2.5 py-1 text-xs font-semibold uppercase tracking-wider"
            style={{
              backgroundColor: bottomPanelTab === "logs" ? "var(--bg-elevated)" : "transparent",
              color: bottomPanelTab === "logs" ? "var(--text-primary)" : "var(--text-muted)",
            }}
          >
            {t("bottomPanel.logsTab")}
          </button>
          <button
            type="button"
            onClick={() => setBottomPanelTab("history")}
            className="cursor-pointer rounded px-2.5 py-1 text-xs font-semibold uppercase tracking-wider"
            style={{
              backgroundColor: bottomPanelTab === "history" ? "var(--bg-elevated)" : "transparent",
              color: bottomPanelTab === "history" ? "var(--text-primary)" : "var(--text-muted)",
            }}
          >
            {t("bottomPanel.historyTab")} ({queryHistory.length})
          </button>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => {
              if (bottomPanelTab === "logs") clearLogs();
              else void clearQueryHistoryAction();
            }}
            title={
              bottomPanelTab === "logs" ? t("bottomPanel.clearLogs") : t("bottomPanel.clearHistory")
            }
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={toggleBottomPanel}
            title={t("bottomPanel.hidePanel")}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>

      {bottomPanelTab === "logs" ? (
        <div
          className="flex-1 overflow-y-auto px-3.5 py-2 font-mono text-xs leading-6 select-text"
          onContextMenu={(e) => {
            if (logs.length === 0) return;
            e.preventDefault();
            e.stopPropagation();
            setCtxMenu({
              x: e.clientX,
              y: e.clientY,
              items: [
                {
                  label: t("bottomPanel.clearLogs"),
                  icon: <Trash2 className="h-3.5 w-3.5" />,
                  onClick: () => clearLogs(),
                },
              ],
            });
          }}
        >
          {logs.length === 0 ? (
            <div style={{ color: "var(--text-muted)" }}>{t("bottomPanel.empty")}</div>
          ) : (
            logs.map((entry) => {
              const msgText = entry.key ? t(entry.key, entry.params) : (entry.message ?? "");
              const fullLine = `[${entry.timestamp}] ${entry.level.toUpperCase()} ${msgText}`;
              return (
                <div
                  key={entry.id}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    setCtxMenu({
                      x: e.clientX,
                      y: e.clientY,
                      items: [
                        {
                          label: t("bottomPanel.ctxCopyLog"),
                          icon: <Copy className="h-3.5 w-3.5" />,
                          onClick: () => copyText(fullLine),
                        },
                        {
                          label: t("bottomPanel.clearLogs"),
                          icon: <Trash2 className="h-3.5 w-3.5" />,
                          dividerBefore: true,
                          onClick: () => clearLogs(),
                        },
                      ],
                    });
                  }}
                  className="dbcat-row-hover flex gap-2 rounded px-1"
                >
                  <span className="shrink-0" style={{ color: "var(--text-muted)" }}>
                    [{entry.timestamp}]
                  </span>
                  <span className="w-11 shrink-0 uppercase" style={{ color: levelColor(entry.level) }}>
                    {entry.level}
                  </span>
                  <span className="break-all" style={{ color: "var(--text-primary)" }}>
                    {msgText}
                  </span>
                </div>
              );
            })
          )}
        </div>
      ) : (
        <div className="flex-1 overflow-y-auto px-2 py-1.5 font-mono text-xs select-text">
          {queryHistory.length === 0 ? (
            <div className="px-2 py-1" style={{ color: "var(--text-muted)" }}>
              {t("bottomPanel.historyEmpty")}
            </div>
          ) : (
            <ul className="space-y-0.5">
              {queryHistory.map((item) => (
                <li
                  key={item.id}
                  title={t("bottomPanel.historyOpenHint")}
                  onClick={() =>
                    openQueryTab({
                      connectionId: item.connection_id ?? undefined,
                      database: item.database_name ?? undefined,
                      initialSql: item.sql_text,
                    })
                  }
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    setCtxMenu({
                      x: e.clientX,
                      y: e.clientY,
                      items: [
                        {
                          label: t("bottomPanel.ctxOpenQuery"),
                          icon: <FileCode2 className="h-3.5 w-3.5" />,
                          onClick: () =>
                            openQueryTab({
                              connectionId: item.connection_id ?? undefined,
                              database: item.database_name ?? undefined,
                              initialSql: item.sql_text,
                            }),
                        },
                        {
                          label: t("bottomPanel.ctxCopySql"),
                          icon: <Copy className="h-3.5 w-3.5" />,
                          onClick: () => copyText(item.sql_text),
                        },
                        {
                          label: t("bottomPanel.ctxSaveSnippet"),
                          icon: <BookMarked className="h-3.5 w-3.5" />,
                          onClick: () => openSnippetsModal(item.sql_text),
                        },
                        {
                          label: t("bottomPanel.clearHistory"),
                          icon: <Trash2 className="h-3.5 w-3.5" />,
                          danger: true,
                          dividerBefore: true,
                          onClick: () => {
                            void clearQueryHistoryAction();
                          },
                        },
                      ],
                    });
                  }}
                  className="dbcat-row-hover flex cursor-pointer items-center gap-2 rounded px-2 py-1"
                >
                  {item.status === "success" ? (
                    <CheckCircle2 className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--success)" }} />
                  ) : (
                    <XCircle className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--danger)" }} />
                  )}
                  <span className="min-w-0 flex-1 truncate" style={{ color: "var(--text-primary)" }}>
                    {item.sql_text.replaceAll(/\s+/g, " ")}
                  </span>
                  {item.database_name && (
                    <span className="shrink-0 text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {item.database_name}
                    </span>
                  )}
                  {item.duration_ms !== null && (
                    <span className="shrink-0 text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {item.duration_ms}ms
                    </span>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {ctxMenu && (
        <ContextMenu
          x={ctxMenu.x}
          y={ctxMenu.y}
          items={ctxMenu.items}
          onClose={() => setCtxMenu(null)}
        />
      )}
    </div>
  );
}
