import { useEffect, useMemo, useRef, useState } from "react";
import { Database, Search, Server } from "lucide-react";
import { useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function Sidebar() {
  const { t } = useI18n();
  const sidebarWidth = useWorkbenchStore((s) => s.sidebarWidth);
  const setSidebarWidth = useWorkbenchStore((s) => s.setSidebarWidth);
  const connections = useWorkbenchStore((s) => s.connections);
  const [filter, setFilter] = useState("");
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
    };
  }, []);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return connections;
    return connections.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.host.toLowerCase().includes(q) ||
        c.db_type.toLowerCase().includes(q),
    );
  }, [connections, filter]);

  const startResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    cleanupResizeRef.current?.();
    const startX = event.clientX;
    const startWidth = sidebarWidth;

    const onMove = (e: MouseEvent) => {
      setSidebarWidth(startWidth + (e.clientX - startX));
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

  return (
    <aside
      className="relative flex h-full shrink-0 flex-col border-r"
      style={{
        width: sidebarWidth,
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div
        className="flex items-center justify-between border-b px-3.5 py-2.5 text-xs font-semibold uppercase tracking-wider"
        style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
      >
        <span>{t("sidebar.connections")}</span>
        <span className="font-mono text-xs" style={{ color: "var(--text-muted)" }}>
          {filtered.length}
        </span>
      </div>

      <div className="p-2.5">
        <div
          className="flex items-center gap-2 rounded border px-2.5 py-1.5"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-subtle)",
          }}
        >
          <Search className="h-4 w-4 shrink-0" style={{ color: "var(--text-muted)" }} />
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={t("sidebar.filterPlaceholder")}
            className="w-full bg-transparent text-[13px] outline-none select-text"
            style={{ color: "var(--text-primary)" }}
          />
        </div>
      </div>

      <div className="flex-1 overflow-y-auto px-2.5 pb-2.5">
        {filtered.length === 0 ? (
          <div
            className="mt-6 flex flex-col items-center rounded-md border border-dashed px-4 py-6 text-center"
            style={{ borderColor: "var(--border-strong)", color: "var(--text-muted)" }}
          >
            <Server className="mb-2 h-7 w-7 opacity-60" />
            <p className="text-[13px] font-medium" style={{ color: "var(--text-secondary)" }}>
              {t("sidebar.emptyTitle")}
            </p>
            <p className="mt-1.5 text-xs leading-relaxed">{t("sidebar.emptyDesc")}</p>
          </div>
        ) : (
          <ul className="space-y-0.5">
            {filtered.map((conn) => (
              <li
                key={conn.id}
                className="flex items-center gap-2 rounded px-2.5 py-2 text-[13px] transition-colors"
                style={{ color: "var(--text-primary)" }}
              >
                <span
                  className="h-2 w-2 shrink-0 rounded-full"
                  style={{ backgroundColor: conn.color_tag ?? "var(--accent)" }}
                />
                <Database className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
                <span className="truncate font-medium">{conn.name}</span>
                <span
                  className="ml-auto font-mono text-[11px] uppercase"
                  style={{ color: "var(--text-muted)" }}
                >
                  {conn.db_type}
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>

      {/* Drag resize handle */}
      <div
        role="separator"
        aria-orientation="vertical"
        onMouseDown={startResize}
        className="absolute top-0 right-0 h-full w-1 cursor-col-resize transition-colors hover:bg-sky-400/50"
      />
    </aside>
  );
}
