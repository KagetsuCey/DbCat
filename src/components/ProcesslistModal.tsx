import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Activity, HeartPulse, Loader2, RefreshCw, Search, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type ProcessInfo,
  formatIpcError,
  killSession,
  listProcesslist,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function ProcesslistModal() {
  const { t } = useI18n();
  const initialConnId = useWorkbenchStore((s) => s.processlistConnId);
  const close = useWorkbenchStore((s) => s.closeProcesslistModal);
  const openMonitorTab = useWorkbenchStore((s) => s.openMonitorTab);
  const connections = useWorkbenchStore((s) => s.connections);

  const [connId, setConnId] = useState("");
  const [rows, setRows] = useState<ProcessInfo[]>([]);
  const [filter, setFilter] = useState("");
  const [hideSleep, setHideSleep] = useState(true);
  const [intervalSec, setIntervalSec] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmKillKey, setConfirmKillKey] = useState<string | null>(null);
  const reqSeqRef = useRef(0);
  const confirmTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (initialConnId !== null) {
      setConnId(initialConnId);
      setRows([]);
      setError(null);
      setConfirmKillKey(null);
    }
  }, [initialConnId]);

  const serverConnections = useMemo(
    () => connections.filter((c) => c.db_type !== "sqlite"),
    [connections],
  );
  const activeConn = serverConnections.find((c) => c.id === connId);

  const fetchList = useCallback(async () => {
    if (!connId) return;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setError(null);
    try {
      const list = await listProcesslist(connId);
      if (reqSeqRef.current === seq) {
        setRows(list);
      }
    } catch (err) {
      if (reqSeqRef.current === seq) {
        setError(formatIpcError(err));
      }
    } finally {
      if (reqSeqRef.current === seq) {
        setLoading(false);
      }
    }
  }, [connId]);

  useEffect(() => {
    if (initialConnId === null || !connId) return;
    void fetchList();
  }, [initialConnId, connId, fetchList]);

  useEffect(() => {
    if (initialConnId === null || !connId || intervalSec <= 0) return;
    const timer = window.setInterval(() => {
      void fetchList();
    }, intervalSec * 1000);
    return () => window.clearInterval(timer);
  }, [initialConnId, connId, intervalSec, fetchList]);

  useEffect(() => {
    if (initialConnId === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [initialConnId, close]);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return rows.filter((r) => {
      const cmd = r.command.toLowerCase();
      if (hideSleep && (cmd === "sleep" || cmd === "idle")) return false;
      if (!q) return true;
      return (
        r.user.toLowerCase().includes(q) ||
        r.host.toLowerCase().includes(q) ||
        (r.db?.toLowerCase().includes(q) ?? false) ||
        (r.info?.toLowerCase().includes(q) ?? false) ||
        String(r.id).includes(q)
      );
    });
  }, [rows, filter, hideSleep]);

  if (initialConnId === null) return null;

  const handleKill = async (id: number, queryOnly: boolean) => {
    const key = `${id}:${queryOnly ? "q" : "c"}`;
    if (confirmKillKey !== key) {
      setConfirmKillKey(key);
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
      confirmTimerRef.current = window.setTimeout(() => {
        setConfirmKillKey((prev) => (prev === key ? null : prev));
        confirmTimerRef.current = null;
      }, 3000);
      return;
    }
    if (confirmTimerRef.current !== null) {
      window.clearTimeout(confirmTimerRef.current);
      confirmTimerRef.current = null;
    }
    setConfirmKillKey(null);
    try {
      await killSession(connId, id, queryOnly);
      await fetchList();
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex h-[82vh] w-full max-w-6xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Activity className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("processlist.title")}</h2>
            <span className="font-mono text-xs" style={{ color: "var(--text-muted)" }}>
              ({filtered.length})
            </span>
          </div>
          <div className="flex items-center gap-2">
            {connId && (
              <button
                type="button"
                onClick={() => {
                  openMonitorTab(connId, "overview");
                  close();
                }}
                className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px]"
                style={{ borderColor: "var(--border-subtle)", color: "var(--accent)" }}
              >
                <HeartPulse className="h-3.5 w-3.5" />
                {t("topBar.serverMonitor")}
              </button>
            )}
            <button
              type="button"
              onClick={close}
              className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* Toolbar */}
        <div
          className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2 text-xs"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <select
            value={connId}
            onChange={(e) => setConnId(e.target.value)}
            className="max-w-52 rounded border px-2 py-1 outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {serverConnections.length === 0 ? (
              <option value="">—</option>
            ) : (
              serverConnections.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.name}
                </option>
              ))
            )}
          </select>

          <div
            className="flex min-w-44 flex-1 items-center gap-1.5 rounded border px-2.5 py-1"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
          >
            <Search className="h-3.5 w-3.5 opacity-60" />
            <input
              type="text"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={t("processlist.search")}
              className="w-full bg-transparent outline-none"
            />
          </div>

          <label className="flex cursor-pointer items-center gap-1.5">
            <input
              type="checkbox"
              checked={hideSleep}
              onChange={(e) => setHideSleep(e.target.checked)}
            />
            <span>{t("processlist.hideSleep")}</span>
          </label>

          <select
            value={intervalSec}
            onChange={(e) => setIntervalSec(Number(e.target.value))}
            className="rounded border px-2 py-1 outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            <option value={0}>
              {t("processlist.autoRefresh")}: {t("processlist.off")}
            </option>
            <option value={2}>2s</option>
            <option value={5}>5s</option>
            <option value={10}>10s</option>
          </select>

          <button
            type="button"
            disabled={loading || !connId}
            onClick={() => {
              void fetchList();
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-50"
            style={{
              borderColor: "var(--border-strong)",
              backgroundColor: "var(--bg-surface)",
            }}
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            {t("processlist.refresh")}
          </button>
        </div>

        {serverConnections.length === 0 ? (
          <div
            className="border-b px-4 py-2 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "rgba(245,158,11,0.1)",
              color: "var(--warning)",
            }}
          >
            {t("processlist.unsupportedSqlite")}
          </div>
        ) : activeConn?.read_only ? (
          <div
            className="border-b px-4 py-1.5 text-[11px]"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "rgba(245,158,11,0.1)",
              color: "var(--warning)",
            }}
          >
            {t("processlist.readOnlyHint")}
          </div>
        ) : null}

        {error && (
          <div
            className="m-3 rounded border px-3 py-2 text-xs break-all"
            style={{
              borderColor: "var(--danger)",
              backgroundColor: "rgba(239,68,68,0.1)",
              color: "var(--danger)",
            }}
          >
            {error}
          </div>
        )}

        <div className="min-h-0 flex-1 overflow-auto text-xs select-text">
          {loading && rows.length === 0 ? (
            <div className="flex h-full items-center justify-center gap-2">
              <Loader2 className="h-4 w-4 animate-spin" />
            </div>
          ) : filtered.length === 0 ? (
            <div className="py-12 text-center" style={{ color: "var(--text-muted)" }}>
              {t("processlist.empty")}
            </div>
          ) : (
            <table className="w-full border-collapse font-mono text-[11px]">
              <thead
                className="sticky top-0"
                style={{ backgroundColor: "var(--bg-elevated)" }}
              >
                <tr>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colId")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colUser")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colHost")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colDb")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colCmd")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colTime")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colState")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-left" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colInfo")}
                  </th>
                  <th className="border-b px-2.5 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>
                    {t("processlist.colActions")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((p) => {
                  const qKey = `${p.id}:q`;
                  const cKey = `${p.id}:c`;
                  const disabledKill = Boolean(activeConn?.read_only);
                  return (
                    <tr
                      key={p.id}
                      className="border-b hover:bg-white/5"
                      style={{ borderColor: "var(--border-subtle)" }}
                    >
                      <td className="px-2.5 py-1.5 whitespace-nowrap">{p.id}</td>
                      <td className="px-2.5 py-1.5 whitespace-nowrap">{p.user}</td>
                      <td className="max-w-36 truncate px-2.5 py-1.5" title={p.host}>
                        {p.host}
                      </td>
                      <td className="px-2.5 py-1.5 whitespace-nowrap">{p.db ?? "-"}</td>
                      <td className="px-2.5 py-1.5 whitespace-nowrap">{p.command}</td>
                      <td
                        className="px-2.5 py-1.5 text-right whitespace-nowrap"
                        style={{ color: p.time >= 10 ? "var(--warning)" : undefined }}
                      >
                        {p.time}
                      </td>
                      <td className="max-w-36 truncate px-2.5 py-1.5" title={p.state ?? ""}>
                        {p.state ?? "-"}
                      </td>
                      <td
                        className="max-w-xs truncate px-2.5 py-1.5"
                        title={p.info ?? ""}
                        style={{ color: p.info ? "var(--text-primary)" : "var(--text-muted)" }}
                      >
                        {p.info ? p.info.replaceAll(/\s+/g, " ") : "-"}
                      </td>
                      <td className="px-2.5 py-1.5 text-right whitespace-nowrap">
                        <div className="inline-flex gap-1">
                          <button
                            type="button"
                            disabled={disabledKill}
                            onClick={() => {
                              void handleKill(p.id, true);
                            }}
                            className="cursor-pointer rounded border px-1.5 py-0.5 font-sans text-[10px] disabled:opacity-40"
                            style={{
                              borderColor:
                                confirmKillKey === qKey ? "var(--warning)" : "var(--border-subtle)",
                              color: confirmKillKey === qKey ? "var(--warning)" : "var(--text-secondary)",
                            }}
                          >
                            {confirmKillKey === qKey
                              ? t("processlist.confirmKill")
                              : t("processlist.killQuery")}
                          </button>
                          <button
                            type="button"
                            disabled={disabledKill}
                            onClick={() => {
                              void handleKill(p.id, false);
                            }}
                            className="cursor-pointer rounded border px-1.5 py-0.5 font-sans text-[10px] disabled:opacity-40"
                            style={{
                              borderColor:
                                confirmKillKey === cKey ? "var(--danger)" : "var(--border-subtle)",
                              color: "var(--danger)",
                            }}
                          >
                            {confirmKillKey === cKey
                              ? t("processlist.confirmKill")
                              : t("processlist.killConn")}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}
