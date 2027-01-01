import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Bot,
  Code2,
  HeartPulse,
  Loader2,
  Lock,
  RefreshCw,
  Search,
  Timer,
} from "lucide-react";
import { DbEngineIcon } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import { formatBytes } from "@/lib/format";
import {
  type ServerDiagnosticsReport,
  type ServerMetricsSnapshot,
  formatIpcError,
  getServerDiagnostics,
  getServerMetrics,
  killSession,
} from "@/lib/ipc";
import {
  type MonitorSamplePoint,
  appendMonitorSample,
  computeMonitorPoint,
  formatUptime,
} from "@/lib/monitorMetrics";
import { type MonitorTab, useWorkbenchStore } from "@/store/workbench";

type MonitorView = "overview" | "locks" | "slow_queries";

function SparklineCard({
  title,
  currentLabel,
  values,
  color,
  unit = "",
}: {
  title: string;
  currentLabel: string;
  values: number[];
  color: string;
  unit?: string;
}) {
  const width = 320;
  const height = 84;
  const padY = 8;
  const safeVals = values.length > 0 ? values : [0];
  const minVal = Math.min(...safeVals);
  const maxVal = Math.max(...safeVals, minVal + 1);
  const span = maxVal - minVal || 1;
  const stepX = safeVals.length > 1 ? width / (safeVals.length - 1) : width;

  const coords = safeVals.map((v, idx) => {
    const x = safeVals.length > 1 ? idx * stepX : width;
    const y = height - padY - ((v - minVal) / span) * (height - padY * 2);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const linePath = `M ${coords.join(" L ")}`;
  const areaPath =
    safeVals.length > 1
      ? `${linePath} L ${width},${height} L 0,${height} Z`
      : `M 0,${height - padY} L ${width},${height - padY} L ${width},${height} L 0,${height} Z`;

  return (
    <div
      className="flex flex-col gap-2 rounded-lg border p-3"
      style={{
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-[11px] font-medium" style={{ color: "var(--text-secondary)" }}>
          {title}
        </span>
        <span className="font-mono text-sm font-semibold" style={{ color }}>
          {currentLabel}
        </span>
      </div>
      <svg viewBox={`0 0 ${width} ${height}`} className="h-20 w-full overflow-visible">
        <line
          x1={0}
          y1={padY}
          x2={width}
          y2={padY}
          stroke="var(--border-subtle)"
          strokeDasharray="3 3"
        />
        <line
          x1={0}
          y1={height / 2}
          x2={width}
          y2={height / 2}
          stroke="var(--border-subtle)"
          strokeDasharray="3 3"
        />
        <path d={areaPath} fill={color} fillOpacity={0.12} />
        <path d={linePath} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" />
      </svg>
      <div
        className="flex items-center justify-between font-mono text-[10px]"
        style={{ color: "var(--text-muted)" }}
      >
        <span>
          min {minVal.toFixed(1)}
          {unit}
        </span>
        <span>
          max {maxVal.toFixed(1)}
          {unit}
        </span>
      </div>
    </div>
  );
}

export function ServerMonitorTab({ tab }: { tab: MonitorTab }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const serverConns = useMemo(
    () => connections.filter((c) => c.db_type !== "sqlite"),
    [connections],
  );
  const [connId, setConnId] = useState(
    () => tab.connectionId || serverConns.find((c) => Boolean(connectedIds[c.id]))?.id || serverConns[0]?.id || "",
  );
  const [view, setView] = useState<MonitorView>(tab.initialView ?? "overview");
  const [pollMs, setPollMs] = useState<number>(2000);
  const [latest, setLatest] = useState<ServerMetricsSnapshot | null>(null);
  const [history, setHistory] = useState<MonitorSamplePoint[]>([]);
  const [diag, setDiag] = useState<ServerDiagnosticsReport | null>(null);
  const [loadingMetrics, setLoadingMetrics] = useState(false);
  const [loadingDiag, setLoadingDiag] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [slowFilter, setSlowFilter] = useState("");
  const [expandedDigestIdx, setExpandedDigestIdx] = useState<number | null>(null);
  const [confirmKillPid, setConfirmKillPid] = useState<string | null>(null);

  const prevSnapRef = useRef<ServerMetricsSnapshot | null>(null);
  const reqSeqRef = useRef(0);
  const diagSeqRef = useRef(0);
  const confirmTimerRef = useRef<number | null>(null);
  const conn = serverConns.find((c) => c.id === connId);

  useEffect(() => {
    return () => {
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (tab.initialView) {
      setView(tab.initialView);
    }
  }, [tab.initialView]);

  const fetchMetrics = useCallback(async () => {
    if (!connId) return;
    const seq = ++reqSeqRef.current;
    setLoadingMetrics(true);
    try {
      if (!useWorkbenchStore.getState().connectedIds[connId]) {
        await connectAction(connId);
      }
      const snap = await getServerMetrics(connId);
      if (reqSeqRef.current !== seq) return;
      const point = computeMonitorPoint(prevSnapRef.current, snap);
      prevSnapRef.current = snap;
      setLatest(snap);
      setHistory((prev) => appendMonitorSample(prev, point, 60));
      setError(null);
    } catch (err) {
      if (reqSeqRef.current === seq) {
        setError(formatIpcError(err));
      }
    } finally {
      if (reqSeqRef.current === seq) {
        setLoadingMetrics(false);
      }
    }
  }, [connId, connectAction]);

  const fetchDiagnostics = useCallback(async () => {
    if (!connId) return;
    const seq = ++diagSeqRef.current;
    setLoadingDiag(true);
    try {
      if (!useWorkbenchStore.getState().connectedIds[connId]) {
        await connectAction(connId);
      }
      const report = await getServerDiagnostics(connId, 50);
      if (diagSeqRef.current !== seq) return;
      setDiag(report);
      setError(null);
    } catch (err) {
      if (diagSeqRef.current === seq) {
        setError(formatIpcError(err));
      }
    } finally {
      if (diagSeqRef.current === seq) {
        setLoadingDiag(false);
      }
    }
  }, [connId, connectAction]);

  useEffect(() => {
    prevSnapRef.current = null;
    setLatest(null);
    setHistory([]);
    setDiag(null);
    setError(null);
    setConfirmKillPid(null);
    setExpandedDigestIdx(null);
    if (!connId) return;
    void fetchMetrics();
    void fetchDiagnostics();
  }, [connId, fetchMetrics, fetchDiagnostics]);

  useEffect(() => {
    if (!connId || pollMs <= 0) return;
    const timer = window.setInterval(() => {
      if (view === "overview") void fetchMetrics();
      else void fetchDiagnostics();
    }, pollMs);
    return () => window.clearInterval(timer);
  }, [connId, pollMs, view, fetchMetrics, fetchDiagnostics]);

  const handleKillBlocker = async (pidStr: string) => {
    const pid = Number(pidStr);
    if (!Number.isFinite(pid) || pid <= 0 || conn?.read_only) return;
    if (confirmKillPid !== pidStr) {
      setConfirmKillPid(pidStr);
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
      confirmTimerRef.current = window.setTimeout(() => {
        setConfirmKillPid((prev) => (prev === pidStr ? null : prev));
        confirmTimerRef.current = null;
      }, 3000);
      return;
    }
    if (confirmTimerRef.current !== null) {
      window.clearTimeout(confirmTimerRef.current);
      confirmTimerRef.current = null;
    }
    setConfirmKillPid(null);
    try {
      await killSession(connId, pid, false);
      pushToast("success", t("monitor.blockerKilled", { pid: pidStr }));
      void fetchDiagnostics();
    } catch (err) {
      pushToast("error", formatIpcError(err), 4500);
    }
  };

  const filteredSlow = useMemo(() => {
    const list = diag?.slow_queries ?? [];
    const q = slowFilter.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (s) =>
        s.digest.toLowerCase().includes(q) ||
        (s.database?.toLowerCase().includes(q) ?? false),
    );
  }, [diag, slowFilter]);

  const lastPoint = history[history.length - 1];
  const isSqlEngine = conn && conn.db_type !== "redis" && conn.db_type !== "mongodb";

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {/* Header */}
      <div
        className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <HeartPulse className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
        <span className="font-semibold" style={{ color: "var(--text-primary)" }}>
          {t("monitor.title")}
        </span>

        <div className="flex items-center gap-1.5">
          {conn && <DbEngineIcon dbType={conn.db_type} size={14} />}
          <select
            value={connId}
            onChange={(e) => setConnId(e.target.value)}
            className="max-w-56 rounded border px-2 py-1 text-xs outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            {serverConns.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        </div>

        <div
          className="flex items-center gap-1 rounded-md border p-0.5"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-canvas)",
          }}
        >
          {(
            [
              ["overview", t("monitor.tabOverview"), <Activity key="a" className="h-3.5 w-3.5" />],
              ["locks", `${t("monitor.tabLocks")} (${diag?.locks.length ?? 0})`, <Lock key="l" className="h-3.5 w-3.5" />],
              ["slow_queries", `${t("monitor.tabSlow")} (${diag?.slow_queries.length ?? 0})`, <Timer key="s" className="h-3.5 w-3.5" />],
            ] as const
          ).map(([key, label, icon]) => (
            <button
              key={key}
              type="button"
              onClick={() => setView(key)}
              className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium"
              style={{
                backgroundColor: view === key ? "var(--accent)" : "transparent",
                color: view === key ? "var(--accent-fg)" : "var(--text-secondary)",
              }}
            >
              {icon}
              {label}
            </button>
          ))}
        </div>

        <div className="ml-auto flex items-center gap-2">
          <select
            value={pollMs}
            onChange={(e) => setPollMs(Number(e.target.value))}
            className="rounded border px-2 py-1 text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            <option value={1000}>{t("monitor.poll1s")}</option>
            <option value={2000}>{t("monitor.poll2s")}</option>
            <option value={5000}>{t("monitor.poll5s")}</option>
            <option value={0}>{t("monitor.pollPaused")}</option>
          </select>

          <button
            type="button"
            onClick={() => {
              void fetchMetrics();
              void fetchDiagnostics();
            }}
            className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-[11px]"
            style={{
              borderColor: "var(--border-subtle)",
              color: "var(--text-secondary)",
            }}
          >
            {(loadingMetrics || loadingDiag) ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5" />
            )}
            {t("monitor.refresh")}
          </button>
        </div>
      </div>

      {error && (
        <div
          className="border-b px-4 py-2 font-mono text-xs break-all"
          style={{
            borderColor: "var(--danger)",
            backgroundColor: "rgba(239,68,68,0.08)",
            color: "var(--danger)",
          }}
        >
          {error}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto p-4">
        {serverConns.length === 0 ? (
          <div className="py-16 text-center text-xs" style={{ color: "var(--text-muted)" }}>
            {t("monitor.noServerConns")}
          </div>
        ) : view === "overview" ? (
          <div className="space-y-4">
            {/* KPI Summary Cards */}
            <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
              <div
                className="rounded-lg border p-3"
                style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
              >
                <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("monitor.kpiQps")}
                </div>
                <div className="mt-1 font-mono text-xl font-semibold" style={{ color: "var(--accent)" }}>
                  {lastPoint ? lastPoint.qps.toFixed(1) : "—"}
                </div>
              </div>

              <div
                className="rounded-lg border p-3"
                style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
              >
                <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("monitor.kpiConnections")}
                </div>
                <div className="mt-1 font-mono text-xl font-semibold" style={{ color: "#34d399" }}>
                  {latest ? `${latest.connections_active} / ${latest.connections_total}` : "—"}
                </div>
                {latest?.connections_max ? (
                  <div className="font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                    max {latest.connections_max}
                  </div>
                ) : null}
              </div>

              <div
                className="rounded-lg border p-3"
                style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
              >
                <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("monitor.kpiMemory")}
                </div>
                <div className="mt-1 font-mono text-xl font-semibold" style={{ color: "#fbbf24" }}>
                  {latest?.memory_used_bytes != null ? formatBytes(latest.memory_used_bytes) : "—"}
                </div>
              </div>

              <div
                className="rounded-lg border p-3"
                style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
              >
                <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("monitor.kpiCacheHit")}
                </div>
                <div className="mt-1 font-mono text-xl font-semibold" style={{ color: "#a78bfa" }}>
                  {latest?.cache_hit_ratio != null ? `${latest.cache_hit_ratio.toFixed(1)}%` : "—"}
                </div>
              </div>
            </div>

            {/* Live SVG Sparklines */}
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
              <SparklineCard
                title={t("monitor.chartQps")}
                currentLabel={lastPoint ? `${lastPoint.qps.toFixed(1)} /s` : "—"}
                values={history.map((p) => p.qps)}
                color="#38bdf8"
              />
              <SparklineCard
                title={t("monitor.chartConnections")}
                currentLabel={lastPoint ? `${lastPoint.connectionsTotal}` : "—"}
                values={history.map((p) => p.connectionsTotal)}
                color="#34d399"
              />
              <SparklineCard
                title={t("monitor.chartMemory")}
                currentLabel={
                  lastPoint?.memoryMb != null ? `${lastPoint.memoryMb.toFixed(1)} MB` : "—"
                }
                values={history.map((p) => p.memoryMb ?? 0)}
                color="#fbbf24"
                unit=" MB"
              />
              <SparklineCard
                title={t("monitor.chartNetwork")}
                currentLabel={
                  lastPoint?.netOutKbps != null || lastPoint?.netInKbps != null
                    ? `${(lastPoint?.netInKbps ?? 0).toFixed(1)}↓ / ${(lastPoint?.netOutKbps ?? 0).toFixed(1)}↑ KB/s`
                    : "—"
                }
                values={history.map((p) => (p.netInKbps ?? 0) + (p.netOutKbps ?? 0))}
                color="#a78bfa"
                unit=" KB/s"
              />
            </div>

            {/* Extra KPIs */}
            <div className="grid grid-cols-2 gap-2 md:grid-cols-4">
              <div
                className="rounded border px-3 py-2 text-xs"
                style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
              >
                <div className="text-[10px]" style={{ color: "var(--text-muted)" }}>
                  {t("monitor.uptime")}
                </div>
                <div className="font-mono font-medium" style={{ color: "var(--text-primary)" }}>
                  {formatUptime(latest?.uptime_secs)}
                </div>
              </div>
              {latest?.extra_kpis.map((kv) => (
                <div
                  key={kv.label}
                  className="rounded border px-3 py-2 text-xs"
                  style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
                >
                  <div className="text-[10px]" style={{ color: "var(--text-muted)" }}>
                    {kv.label}
                  </div>
                  <div className="truncate font-mono font-medium" style={{ color: "var(--text-primary)" }} title={kv.value}>
                    {kv.value}
                  </div>
                </div>
              ))}
            </div>
          </div>
        ) : view === "locks" ? (
          <div className="space-y-3">
            {diag?.locks_note && (
              <div
                className="rounded border px-3 py-2 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-surface)",
                  color: "var(--text-secondary)",
                }}
              >
                {diag.locks_note}
              </div>
            )}
            {(diag?.locks.length ?? 0) === 0 ? (
              <div className="py-14 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                {t("monitor.noLocks")}
              </div>
            ) : (
              <div className="overflow-auto rounded-lg border" style={{ borderColor: "var(--border-subtle)" }}>
                <table className="w-full border-collapse text-left text-xs">
                  <thead style={{ backgroundColor: "var(--bg-surface)", color: "var(--text-secondary)" }}>
                    <tr>
                      <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colBlocker")}</th>
                      <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colWaiting")}</th>
                      <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colWaitMs")}</th>
                      <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colType")}</th>
                      <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colQuery")}</th>
                      <th className="border-b px-3 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>{t("monitor.colAction")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {diag?.locks.map((lk, idx) => {
                      const canKill =
                        !conn?.read_only &&
                        /^\d+$/.test(lk.blocking_pid) &&
                        Number(lk.blocking_pid) > 0;
                      const badgeColor =
                        lk.wait_duration_ms >= 5000
                          ? "#fb7185"
                          : lk.wait_duration_ms >= 1000
                            ? "#fbbf24"
                            : "var(--text-secondary)";
                      return (
                        <tr key={`${lk.blocking_pid}-${lk.waiting_pid}-${idx}`} className="dbcat-row-hover">
                          <td className="border-b px-3 py-2 font-mono" style={{ borderColor: "var(--border-subtle)" }}>
                            {lk.blocking_pid}
                            {lk.blocking_user ? ` (${lk.blocking_user})` : ""}
                          </td>
                          <td className="border-b px-3 py-2 font-mono" style={{ borderColor: "var(--border-subtle)" }}>
                            {lk.waiting_pid}
                            {lk.waiting_user ? ` (${lk.waiting_user})` : ""}
                          </td>
                          <td className="border-b px-3 py-2 font-mono font-medium" style={{ borderColor: "var(--border-subtle)", color: badgeColor }}>
                            {lk.wait_duration_ms} ms
                          </td>
                          <td className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                            {lk.lock_type}
                            {lk.object_name ? ` · ${lk.object_name}` : ""}
                          </td>
                          <td className="max-w-md truncate border-b px-3 py-2 font-mono text-[11px]" style={{ borderColor: "var(--border-subtle)" }} title={lk.waiting_query}>
                            {lk.waiting_query || "—"}
                          </td>
                          <td className="border-b px-3 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>
                            {canKill && (
                              <button
                                type="button"
                                onClick={() => void handleKillBlocker(lk.blocking_pid)}
                                className="cursor-pointer rounded border px-2 py-0.5 text-[11px]"
                                style={{
                                  borderColor: "rgba(244,63,94,0.5)",
                                  backgroundColor:
                                    confirmKillPid === lk.blocking_pid
                                      ? "rgba(244,63,94,0.2)"
                                      : "transparent",
                                  color: "#fb7185",
                                }}
                              >
                                {confirmKillPid === lk.blocking_pid
                                  ? t("monitor.confirmKill")
                                  : t("monitor.killBlocker")}
                              </button>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        ) : (
          <div className="space-y-3">
            {diag?.slow_queries_note && (
              <div
                className="rounded border px-3 py-2 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-surface)",
                  color: "var(--text-secondary)",
                }}
              >
                {diag.slow_queries_note}
              </div>
            )}

            <div className="relative max-w-sm">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 opacity-50" />
              <input
                type="text"
                value={slowFilter}
                onChange={(e) => setSlowFilter(e.target.value)}
                placeholder={t("monitor.filterSlowPlaceholder")}
                className="w-full rounded border py-1 pr-2.5 pl-8 text-xs outline-none"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-primary)",
                }}
              />
            </div>

            {filteredSlow.length === 0 ? (
              <div className="py-14 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                {t("monitor.noSlow")}
              </div>
            ) : (
              <div className="space-y-1.5">
                {filteredSlow.map((entry, idx) => {
                  const isOpen = expandedDigestIdx === idx;
                  return (
                    <div
                      key={idx}
                      className="rounded-lg border p-3 text-xs"
                      style={{
                        backgroundColor: "var(--bg-surface)",
                        borderColor: "var(--border-subtle)",
                      }}
                    >
                      <div className="flex flex-wrap items-center gap-3">
                        <span className="font-mono font-semibold text-amber-400">
                          avg {entry.avg_time_ms.toFixed(1)} ms
                        </span>
                        <span className="font-mono" style={{ color: "var(--text-secondary)" }}>
                          total {entry.total_time_ms.toFixed(1)} ms
                        </span>
                        <span className="font-mono" style={{ color: "var(--text-muted)" }}>
                          calls {entry.calls}
                        </span>
                        {entry.rows_examined != null && (
                          <span className="font-mono" style={{ color: "var(--text-muted)" }}>
                            rows {entry.rows_examined}
                          </span>
                        )}
                        {entry.database && (
                          <span
                            className="rounded px-1.5 py-0.5 font-mono text-[10px]"
                            style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}
                          >
                            {entry.database}
                          </span>
                        )}
                        <div className="ml-auto flex items-center gap-1.5">
                          {isSqlEngine && (
                            <>
                              <button
                                type="button"
                                onClick={() =>
                                  openQueryTab({
                                    connectionId: connId,
                                    database: entry.database ?? undefined,
                                    initialSql: `${entry.digest}\n`,
                                  })
                                }
                                className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
                                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                              >
                                <Code2 className="h-3 w-3" />
                                {t("monitor.openInQuery")}
                              </button>
                              <button
                                type="button"
                                onClick={() =>
                                  openAiAssistantModal({
                                    task: "generate_sql",
                                    connectionId: connId,
                                    database: entry.database ?? undefined,
                                    dbType: conn?.db_type,
                                    sql: entry.digest,
                                    defaultPrompt: "Optimize this slow query and suggest indexes.",
                                  })
                                }
                                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
                                style={{
                                  borderColor: "var(--accent)",
                                  backgroundColor: "var(--accent-soft)",
                                  color: "var(--accent)",
                                }}
                              >
                                <Bot className="h-3 w-3" />
                                {t("monitor.aiOptimize")}
                              </button>
                            </>
                          )}
                        </div>
                      </div>
                      <pre
                        onClick={() => setExpandedDigestIdx(isOpen ? null : idx)}
                        className={`mt-2 cursor-pointer font-mono text-[11px] whitespace-pre-wrap select-text ${
                          isOpen ? "" : "line-clamp-2"
                        }`}
                        style={{ color: "var(--text-primary)" }}
                      >
                        {entry.digest}
                      </pre>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
