import { Suspense, lazy, useEffect, useMemo, useRef, useState } from "react";
import {
  BarChart3,
  BookMarked,
  Bot,
  Code2,
  Copy,
  Database,
  Download,
  FileCode2,
  Filter,
  FolderOpen,
  Gauge,
  GitCompareArrows,
  GitFork,
  HeartPulse,
  Loader2,
  Lock,
  Pin,
  Play,
  Plus,
  RefreshCw,
  Repeat2,
  Save,
  ShieldCheck,
  Sparkles,
  Square,
  StepForward,
  Table2,
  Trash2,
  Upload,
  Wrench,
  X,
} from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { DataGrid } from "@/components/DataGrid";
import { DbCatLogo } from "@/components/DbCatLogo";
import { DB_ENGINE_LIST, DbEngineIcon, DbEnginePill } from "@/components/DbEngineIcon";
import { SqlParamsModal } from "@/components/SqlParamsModal";
import { useI18n } from "@/i18n";
import type { CopySqlDialect } from "@/lib/copyAsSql";
import { type SqlParamDescriptor, scanSqlParams } from "@/lib/sqlParams";
import { saveQueryTabToFile } from "@/lib/sqlFileActions";
import { type StatementDialect, findStatementAtCursor } from "@/lib/sqlStatement";

const SqlEditor = lazy(() =>
  import("@/components/SqlEditor").then((m) => ({ default: m.SqlEditor })),
);
const ResultChartView = lazy(() =>
  import("@/components/ResultChartView").then((m) => ({ default: m.ResultChartView })),
);
const ResultDiffView = lazy(() =>
  import("@/components/ResultDiffView").then((m) => ({ default: m.ResultDiffView })),
);
const TableDesigner = lazy(() =>
  import("@/components/TableDesigner").then((m) => ({ default: m.TableDesigner })),
);
const ExplainPanel = lazy(() =>
  import("@/components/ExplainPanel").then((m) => ({ default: m.ExplainPanel })),
);
const RedisBrowserTab = lazy(() =>
  import("@/components/RedisBrowserTab").then((m) => ({ default: m.RedisBrowserTab })),
);
const MongoBrowserTab = lazy(() =>
  import("@/components/MongoBrowserTab").then((m) => ({ default: m.MongoBrowserTab })),
);
const SchemaDiffTab = lazy(() =>
  import("@/components/SchemaDiffTab").then((m) => ({ default: m.SchemaDiffTab })),
);
const DataDiffTab = lazy(() =>
  import("@/components/DataDiffTab").then((m) => ({ default: m.DataDiffTab })),
);
const ErDiagramTab = lazy(() =>
  import("@/components/ErDiagramTab").then((m) => ({ default: m.ErDiagramTab })),
);
const ServerMonitorTab = lazy(() =>
  import("@/components/ServerMonitorTab").then((m) => ({ default: m.ServerMonitorTab })),
);
import {
  type ClickHouseTableStats,
  type FilterOp,
  type TableFilter,
  applyTableMutations,
  clickhouseTableStats,
  formatIpcError,
  previewTableMutations,
} from "@/lib/ipc";
import { formatShortcut } from "@/lib/platform";
import {
  type QueryTab,
  type TableTab,
  type WorkbenchTab,
  dbCacheKey,
  tableCacheKey,
  useWorkbenchStore,
} from "@/store/workbench";

const FILTER_OPS: { value: FilterOp; label: string; needsValue: boolean }[] = [
  { value: "eq", label: "=", needsValue: true },
  { value: "neq", label: "!=", needsValue: true },
  { value: "gt", label: ">", needsValue: true },
  { value: "gte", label: ">=", needsValue: true },
  { value: "lt", label: "<", needsValue: true },
  { value: "lte", label: "<=", needsValue: true },
  { value: "contains", label: "LIKE %x%", needsValue: true },
  { value: "starts_with", label: "LIKE x%", needsValue: true },
  { value: "is_null", label: "IS NULL", needsValue: false },
  { value: "is_not_null", label: "IS NOT NULL", needsValue: false },
];

function WelcomeView() {
  const { t } = useI18n();
  const runtimeInfo = useWorkbenchStore((s) => s.runtimeInfo);
  const connections = useWorkbenchStore((s) => s.connections);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openRedisTab = useWorkbenchStore((s) => s.openRedisTab);
  const openMongoTab = useWorkbenchStore((s) => s.openMongoTab);
  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);

  const loadingText = t("welcome.loading");
  const cards = [
    {
      icon: FolderOpen,
      label: t("welcome.dataDirLabel"),
      value: runtimeInfo?.data_dir ?? loadingText,
      hint: runtimeInfo?.is_debug ? t("welcome.dataDirDebugHint") : t("welcome.dataDirReleaseHint"),
      engines: false,
    },
    {
      icon: ShieldCheck,
      label: t("welcome.webviewLabel"),
      value: runtimeInfo?.webview_dir ?? loadingText,
      hint: t("welcome.webviewHint"),
      engines: false,
    },
    {
      icon: Lock,
      label: t("welcome.vaultLabel"),
      value: runtimeInfo?.encryption_mode ?? "portable (ChaCha20-Poly1305)",
      hint: t("welcome.vaultHint"),
      engines: false,
    },
    {
      icon: Database,
      label: t("welcome.driversLabel"),
      value: runtimeInfo?.supported_drivers.join(" / ") ?? "MySQL / MariaDB",
      hint: t("welcome.driversHint"),
      engines: true,
    },
  ];

  const shortcuts = [
    { label: t("welcome.shortcutPalette"), combo: formatShortcut("Mod+K") },
    { label: t("welcome.shortcutNewQuery"), combo: formatShortcut("Mod+T") },
    { label: t("welcome.shortcutToggleSidebar"), combo: formatShortcut("Mod+B") },
    { label: t("welcome.shortcutToggleOutput"), combo: formatShortcut("Mod+J") },
    { label: t("welcome.shortcutRunSql"), combo: formatShortcut("Mod+Enter") },
  ];

  const quickConns = connections.slice(0, 6);

  return (
    <div className="flex h-full flex-col overflow-y-auto p-6">
      <div className="mx-auto w-full max-w-4xl">
        <div
          className="mb-6 flex flex-wrap items-center justify-between gap-4 rounded-xl border p-5"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
            boxShadow: "var(--shadow-sm)",
          }}
        >
          <div className="flex items-center gap-4">
            <DbCatLogo size={48} className="shrink-0" />
            <div>
              <h1 className="text-2xl font-semibold tracking-tight">{t("welcome.title")}</h1>
              <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
                {t("welcome.subtitle")}
              </p>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => openNewConnectionModal()}
              className="flex cursor-pointer items-center gap-1.5 rounded-md px-3.5 py-2 text-[13px] font-medium transition-all hover:opacity-90 active:scale-[0.98]"
              style={{
                backgroundColor: "var(--accent)",
                color: "var(--accent-fg)",
                boxShadow: "var(--shadow-sm)",
              }}
            >
              <Plus className="h-4 w-4" />
              {t("welcome.newConnection")}
            </button>
            <button
              type="button"
              onClick={() => openQueryTab()}
              className="dbcat-icon-btn flex cursor-pointer items-center gap-1.5 rounded-md border px-3.5 py-2 text-[13px] font-medium"
              style={{
                backgroundColor: "var(--bg-elevated)",
                borderColor: "var(--border-strong)",
                color: "var(--text-primary)",
              }}
            >
              <Code2 className="h-4 w-4" style={{ color: "var(--accent)" }} />
              {t("welcome.openScratchQuery")}
            </button>
            <button
              type="button"
              onClick={() => openAiAssistantModal({ task: "generate_sql" })}
              className="flex cursor-pointer items-center gap-1.5 rounded-md border px-3.5 py-2 text-[13px] font-medium transition-opacity hover:opacity-90"
              style={{
                backgroundColor: "var(--accent-soft)",
                borderColor: "var(--accent-border)",
                color: "var(--accent)",
              }}
            >
              <Bot className="h-4 w-4" />
              {t("welcome.aiAssistant")}
            </button>
          </div>
        </div>

        {quickConns.length > 0 && (
          <div className="mb-5">
            <h2
              className="mb-2.5 text-xs font-semibold uppercase tracking-wider"
              style={{ color: "var(--text-secondary)" }}
            >
              {t("welcome.quickConnectTitle")}
            </h2>
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 md:grid-cols-3">
              {quickConns.map((conn) => {
                const isConnected = !!connectedIds[conn.id];
                const subtitle =
                  conn.db_type === "sqlite"
                    ? conn.host
                    : `${conn.host}:${conn.port}`;
                return (
                  <button
                    key={conn.id}
                    type="button"
                    onClick={() => {
                      void (async () => {
                        const ok = isConnected ? true : await connectAction(conn.id);
                        if (!ok) return;
                        if (conn.db_type === "redis") {
                          openRedisTab(conn.id, 0, "browser");
                        } else if (conn.db_type === "mongodb") {
                          openMongoTab(conn.id, conn.database_name ?? "admin", undefined, "console");
                        } else {
                          openQueryTab({ connectionId: conn.id });
                        }
                      })();
                    }}
                    className="dbcat-row-hover group flex cursor-pointer items-center gap-3 rounded-lg border px-3.5 py-2.5 text-left"
                    style={{
                      backgroundColor: "var(--bg-surface)",
                      borderColor: "var(--border-subtle)",
                      borderLeftWidth: conn.color_tag ? "3px" : "1px",
                      borderLeftColor: conn.color_tag ?? "var(--border-subtle)",
                    }}
                  >
                    <div className="relative shrink-0">
                      <DbEngineIcon dbType={conn.db_type} size={20} />
                      {isConnected && (
                        <span
                          className="absolute -right-0.5 -bottom-0.5 h-2 w-2 rounded-full"
                          style={{
                            backgroundColor: "var(--success)",
                            boxShadow: "0 0 0 2px var(--bg-surface)",
                          }}
                        />
                      )}
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-[13px] font-medium" style={{ color: "var(--text-primary)" }}>
                          {conn.name}
                        </span>
                        {isConnected && (
                          <span
                            className="shrink-0 rounded px-1 py-0.5 text-[10px] font-medium leading-none"
                            style={{
                              backgroundColor: "rgba(34,197,94,0.14)",
                              color: "var(--success)",
                            }}
                          >
                            {t("welcome.connectedTag")}
                          </span>
                        )}
                      </div>
                      <div
                        className="truncate font-mono text-[11px]"
                        style={{ color: "var(--text-muted)" }}
                      >
                        {subtitle}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          </div>
        )}

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          {cards.map((card) => {
            const Icon = card.icon;
            return (
              <div
                key={card.label}
                className="rounded-lg border p-4"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                <div
                  className="flex items-center gap-2 text-[13px] font-medium"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <span
                    className="flex h-6 w-6 items-center justify-center rounded-md"
                    style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                  >
                    <Icon className="h-3.5 w-3.5" />
                  </span>
                  <span>{card.label}</span>
                </div>
                {card.engines ? (
                  <div className="mt-2.5 flex flex-wrap gap-1.5">
                    {DB_ENGINE_LIST.map((eng) => (
                      <DbEnginePill key={eng.id} dbType={eng.id} showIcon />
                    ))}
                  </div>
                ) : (
                  <div
                    className="mt-2.5 truncate font-mono text-[13px] select-text"
                    title={card.value}
                    style={{ color: "var(--text-primary)" }}
                  >
                    {card.value}
                  </div>
                )}
                <div className="mt-1.5 text-xs" style={{ color: "var(--text-muted)" }}>
                  {card.hint}
                </div>
              </div>
            );
          })}
        </div>

        <div
          className="mt-5 rounded-lg border p-4"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
          }}
        >
          <h2
            className="mb-3 text-xs font-semibold uppercase tracking-wider"
            style={{ color: "var(--text-secondary)" }}
          >
            {t("welcome.shortcutsTitle")}
          </h2>
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {shortcuts.map((s) => (
              <div key={s.label} className="flex items-center justify-between text-[13px]">
                <span style={{ color: "var(--text-secondary)" }}>{s.label}</span>
                <kbd className="dbcat-kbd">{s.combo}</kbd>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

function QueryTabView({ tab }: { tab: QueryTab }) {
  const { t } = useI18n();
  const theme = useWorkbenchStore((s) => s.theme);
  const connections = useWorkbenchStore((s) => s.connections);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const objectsByDb = useWorkbenchStore((s) => s.objectsByDb);
  const columnsByTable = useWorkbenchStore((s) => s.columnsByTable);
  const updateQueryTab = useWorkbenchStore((s) => s.updateQueryTab);
  const setQueryTabParamValues = useWorkbenchStore((s) => s.setQueryTabParamValues);
  const runQueryInTab = useWorkbenchStore((s) => s.runQueryInTab);
  const explainQueryInTab = useWorkbenchStore((s) => s.explainQueryInTab);
  const cancelQueryInTab = useWorkbenchStore((s) => s.cancelQueryInTab);
  const openSnippetsModal = useWorkbenchStore((s) => s.openSnippetsModal);
  const pinQueryResult = useWorkbenchStore((s) => s.pinQueryResult);
  const unpinQueryResult = useWorkbenchStore((s) => s.unpinQueryResult);
  const pushToast = useWorkbenchStore((s) => s.pushToast);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const loadDatabaseObjects = useWorkbenchStore((s) => s.loadDatabaseObjects);

  const [selection, setSelection] = useState("");
  const [paramPrompt, setParamPrompt] = useState<{
    mode: "run" | "explain";
    sql: string;
    params: SqlParamDescriptor[];
  } | null>(null);
  const [editorRatio, setEditorRatio] = useState(0.46);
  const [lastDataResultIdx, setLastDataResultIdx] = useState(0);
  const [activePinId, setActivePinId] = useState<string | null>(null);
  const [compareMode, setCompareMode] = useState(false);
  const cursorOffsetRef = useRef(0);
  const splitContainerRef = useRef<HTMLDivElement | null>(null);
  const cleanupSplitRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (tab.activeResultIndex >= 0) {
      setLastDataResultIdx(tab.activeResultIndex);
    }
  }, [tab.activeResultIndex]);

  useEffect(() => {
    return () => {
      cleanupSplitRef.current?.();
      cleanupSplitRef.current = null;
    };
  }, []);

  const selectedConn = connections.find((c) => c.id === tab.connectionId);
  const isPostgres = selectedConn?.db_type === "postgres" || selectedConn?.db_type === "mssql";
  const isMssql = selectedConn?.db_type === "mssql";
  const isSqlite = selectedConn?.db_type === "sqlite";
  const activeSchema = isPostgres ? (tab.schema ?? (isMssql ? "dbo" : "public")) : undefined;

  // Auto-load schemas (PG) and table names for autocomplete when database/schema changes.
  useEffect(() => {
    if (!tab.connectionId || !tab.database) return;
    if (isPostgres && !schemasByDb[dbCacheKey(tab.connectionId, tab.database)]) {
      void loadSchemas(tab.connectionId, tab.database);
    }
    const cacheKey = dbCacheKey(tab.connectionId, tab.database, activeSchema);
    if (!objectsByDb[cacheKey]) {
      void loadDatabaseObjects(tab.connectionId, tab.database, activeSchema);
    }
  }, [
    tab.connectionId,
    tab.database,
    activeSchema,
    isPostgres,
    schemasByDb,
    objectsByDb,
    loadSchemas,
    loadDatabaseObjects,
  ]);

  const dbs = tab.connectionId ? (databasesByConn[tab.connectionId] ?? []) : [];
  const schemas =
    isPostgres && tab.connectionId && tab.database
      ? (schemasByDb[dbCacheKey(tab.connectionId, tab.database)] ?? [])
      : [];

  const completionSchema = useMemo(() => {
    if (!tab.connectionId || !tab.database) return undefined;
    const objs = objectsByDb[dbCacheKey(tab.connectionId, tab.database, activeSchema)];
    if (!objs) return undefined;
    const map: Record<string, string[]> = {};
    for (const tbl of [...objs.tables, ...objs.views]) {
      const cols =
        columnsByTable[tableCacheKey(tab.connectionId, tab.database, tbl.name, activeSchema)];
      map[tbl.name] = cols ? cols.map((c) => c.name) : [];
    }
    return map;
  }, [tab.connectionId, tab.database, activeSchema, objectsByDb, columnsByTable]);

  const sqlDialect: "mysql" | "mariadb" | "postgres" | "sqlite" | "mssql" =
    selectedConn?.db_type === "mariadb"
      ? "mariadb"
      : isMssql
        ? "mssql"
        : isPostgres
          ? "postgres"
          : isSqlite
            ? "sqlite"
            : "mysql";

  const statementDialect: StatementDialect =
    selectedConn?.db_type === "clickhouse" ? "clickhouse" : sqlDialect;

  const copySqlDialect: CopySqlDialect = statementDialect;

  const handleRunCurrentStatement = (offset?: number) => {
    const stmt = findStatementAtCursor(tab.sql, offset ?? cursorOffsetRef.current, statementDialect);
    if (stmt) triggerSqlAction("run", stmt.text);
  };

  const triggerSqlAction = (mode: "run" | "explain", sqlOverride?: string) => {
    const candidate = (sqlOverride ?? tab.sql).trim();
    if (!candidate) return;
    if (!tab.connectionId) {
      if (mode === "run") void runQueryInTab(tab.id, candidate);
      else void explainQueryInTab(tab.id, candidate);
      return;
    }
    const detected = scanSqlParams(candidate, sqlDialect);
    if (detected.length > 0) {
      setParamPrompt({ mode, sql: candidate, params: detected });
      return;
    }
    if (mode === "run") void runQueryInTab(tab.id, candidate);
    else void explainQueryInTab(tab.id, candidate);
  };

  const handleFormatSql = async () => {
    try {
      const { format } = await import("sql-formatter");
      const formatted = format(tab.sql, {
        language:
          sqlDialect === "postgres"
            ? "postgresql"
            : sqlDialect === "mssql"
              ? "tsql"
              : sqlDialect === "sqlite"
                ? "sqlite"
                : sqlDialect === "mariadb"
                  ? "mariadb"
                  : "mysql",
        keywordCase: "upper",
        tabWidth: 2,
      });
      updateQueryTab(tab.id, { sql: formatted });
    } catch {
      // ignore unparseable partial SQL
    }
  };

  const startSplitResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    cleanupSplitRef.current?.();
    const container = splitContainerRef.current;
    if (!container) return;

    const rect = container.getBoundingClientRect();
    const onMove = (e: MouseEvent) => {
      const next = (e.clientY - rect.top) / Math.max(1, rect.height);
      setEditorRatio(Math.max(0.2, Math.min(0.8, next)));
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      cleanupSplitRef.current = null;
    };
    cleanupSplitRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
  };

  const results = tab.response?.results ?? [];
  const pinnedResults = tab.pinnedResults ?? [];
  const activePinned = activePinId
    ? pinnedResults.find((p) => p.id === activePinId) ?? null
    : null;
  const activeResult = results[tab.activeResultIndex];
  const showingMessages = !activePinned && !compareMode && tab.activeResultIndex === -1;
  const showingPlan = !activePinned && !compareMode && tab.activeResultIndex === -2;
  const showingChart = !activePinned && !compareMode && tab.activeResultIndex === -3;
  const chartResultIdx = Math.min(lastDataResultIdx, Math.max(0, results.length - 1));
  const chartResult = activePinned?.result ?? results[chartResultIdx];
  const canShowChart = Boolean(
    chartResult && chartResult.columns.length > 0 && chartResult.rows.length > 0,
  );
  const comparableOptions = useMemo(() => {
    const opts: { id: string; label: string; result: (typeof results)[number] }[] = [];
    results.forEach((r, idx) => {
      if (r.columns.length > 0) {
        opts.push({
          id: `live-${idx}`,
          label: `${t("resultPin.liveLabel")} #${idx + 1} (${r.rows.length})`,
          result: r,
        });
      }
    });
    pinnedResults.forEach((p) => {
      opts.push({
        id: p.id,
        label: `${p.label} (${p.result.rows.length})`,
        result: p.result,
      });
    });
    return opts;
  }, [results, pinnedResults, t]);
  const isDirtyFile = Boolean(tab.filePath && tab.sql !== tab.savedSql);

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Toolbar */}
      <div
        className="flex min-h-10 shrink-0 flex-wrap items-center gap-2 border-b px-3 py-1 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {tab.isRunning ? (
          <button
            type="button"
            onClick={() => {
              void cancelQueryInTab(tab.id);
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium"
            style={{ backgroundColor: "rgba(239, 68, 68, 0.16)", color: "var(--danger)" }}
          >
            <Square className="h-3.5 w-3.5 fill-current" />
            {t("query.cancel")}
          </button>
        ) : (
          <button
            type="button"
            onClick={() => triggerSqlAction("run")}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium"
            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {t("query.run", { shortcut: formatShortcut("Mod+Enter") })}
          </button>
        )}

        {!tab.isRunning && (
          <button
            type="button"
            disabled={!tab.sql.trim()}
            onClick={() => handleRunCurrentStatement()}
            title={`${t("query.runCurrent")} (${formatShortcut("Mod+Shift+Enter")})`}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs font-medium disabled:opacity-40"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
              color: "var(--text-primary)",
            }}
          >
            <StepForward className="h-3.5 w-3.5" />
            {t("query.runCurrent")}
          </button>
        )}

        {!tab.isRunning && selection.trim().length > 0 && (
          <button
            type="button"
            onClick={() => triggerSqlAction("run", selection)}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs font-medium"
            style={{ borderColor: "var(--accent)", color: "var(--accent)" }}
          >
            <Play className="h-3 w-3" />
            {t("query.runSelection")}
          </button>
        )}

        {tab.objectMeta && selectedConn?.read_only && (
          <span
            className="inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] font-medium"
            style={{
              backgroundColor: "rgba(245, 158, 11, 0.16)",
              color: "var(--warning)",
            }}
          >
            <Lock className="h-3 w-3" />
            {t("query.readOnlyObjectBadge")}
          </span>
        )}

        <button
          type="button"
          onClick={() => {
            void handleFormatSql();
          }}
          title={`${t("query.format")} (${formatShortcut("Mod+Shift+F")})`}
          className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-primary)",
          }}
        >
          <Sparkles className="h-3.5 w-3.5" />
          {t("query.format")}
        </button>

        <button
          type="button"
          onClick={() => {
            useWorkbenchStore.getState().openAiAssistantModal({
              task: selection.trim() ? "explain_or_rewrite" : "generate_sql",
              queryTabId: tab.id,
              connectionId: tab.connectionId,
              database: tab.database,
              schema: activeSchema,
              dbType: selectedConn?.db_type,
              sql: selection.trim() || tab.sql || undefined,
            });
          }}
          className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
          style={{
            borderColor: "var(--accent)",
            backgroundColor: "var(--accent-soft)",
            color: "var(--accent)",
          }}
        >
          <Bot className="h-3.5 w-3.5" />
          {t("query.aiAssist")}
        </button>

        <button
          type="button"
          disabled={tab.isRunning || tab.isExplaining || !tab.connectionId || !tab.sql.trim()}
          onClick={() => triggerSqlAction("explain", selection.trim() || undefined)}
          className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs disabled:opacity-40"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-primary)",
          }}
        >
          {tab.isExplaining ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Gauge className="h-3.5 w-3.5" />
          )}
          {tab.isExplaining ? t("query.explaining") : t("query.explain")}
        </button>

        <button
          type="button"
          disabled={!tab.sql.trim()}
          onClick={() => openSnippetsModal(selection.trim() || tab.sql)}
          className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs disabled:opacity-40"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-primary)",
          }}
        >
          <BookMarked className="h-3.5 w-3.5" />
          {t("query.saveSnippet")}
        </button>

        <button
          type="button"
          onClick={() => void saveQueryTabToFile(tab, false)}
          title={`${t("query.saveSqlFile")} (${formatShortcut("Mod+S")})`}
          className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-xs"
          style={{
            borderColor: isDirtyFile ? "var(--warning)" : "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: isDirtyFile ? "var(--warning)" : "var(--text-primary)",
          }}
        >
          <Save className="h-3.5 w-3.5" />
          {t("query.saveSqlFile")}
          {isDirtyFile && <span aria-label={t("query.unsavedChanges")}>●</span>}
        </button>

        {tab.filePath && (
          <button
            type="button"
            onClick={() => void saveQueryTabToFile(tab, true)}
            title={tab.filePath}
            className="dbcat-icon-btn max-w-[160px] truncate rounded border px-2 py-1 font-mono text-[10px]"
            style={{
              borderColor: "var(--border-subtle)",
              color: "var(--text-muted)",
            }}
          >
            {tab.filePath.split(/[\\/]/).pop()}
          </button>
        )}

        <span className="h-4 w-px" style={{ backgroundColor: "var(--border-strong)" }} />

        <select
          value={tab.connectionId ?? ""}
          onChange={(e) => {
            const nextId = e.target.value || undefined;
            const nextConn = connections.find((c) => c.id === nextId);
            updateQueryTab(tab.id, {
              connectionId: nextId,
              database:
                nextConn?.database_name ?? (nextConn?.db_type === "sqlite" ? "main" : undefined),
              schema:
                nextConn?.db_type === "postgres"
                  ? "public"
                  : nextConn?.db_type === "mssql"
                    ? "dbo"
                    : undefined,
            });
            if (nextId && !databasesByConn[nextId]) {
              void loadDatabases(nextId);
            }
          }}
          className="max-w-48 rounded border px-2 py-1 text-xs outline-none"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-strong)",
            color: "var(--text-primary)",
          }}
        >
          <option value="">{t("query.selectConnection")}</option>
          {connections
            .filter((c) => c.db_type !== "redis" && c.db_type !== "mongodb")
            .map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
        </select>

        <select
          value={tab.database ?? ""}
          disabled={!tab.connectionId}
          onChange={(e) => {
            const nextDb = e.target.value || undefined;
            updateQueryTab(tab.id, {
              database: nextDb,
              schema: isPostgres ? (isMssql ? "dbo" : "public") : undefined,
            });
            if (isPostgres && tab.connectionId && nextDb) {
              void loadSchemas(tab.connectionId, nextDb);
            }
          }}
          className="max-w-44 rounded border px-2 py-1 font-mono text-xs outline-none disabled:opacity-50"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-strong)",
            color: "var(--text-primary)",
          }}
        >
          <option value="">{t("query.selectDatabase")}</option>
          {tab.database && !dbs.includes(tab.database) && (
            <option value={tab.database}>{tab.database}</option>
          )}
          {dbs.map((db) => (
            <option key={db} value={db}>
              {db}
            </option>
          ))}
        </select>

        {isPostgres && (
          <select
            value={tab.schema ?? "public"}
            disabled={!tab.connectionId || !tab.database}
            onChange={(e) => updateQueryTab(tab.id, { schema: e.target.value || "public" })}
            title={t("query.selectSchema")}
            className="max-w-36 rounded border px-2 py-1 font-mono text-xs outline-none disabled:opacity-50"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {tab.schema && !schemas.includes(tab.schema) && (
              <option value={tab.schema}>{tab.schema}</option>
            )}
            {!tab.schema && !schemas.includes("public") && <option value="public">public</option>}
            {schemas.map((sch) => (
              <option key={sch} value={sch}>
                {sch}
              </option>
            ))}
          </select>
        )}

        <div className="ml-auto flex items-center gap-1.5" style={{ color: "var(--text-muted)" }}>
          <button
            type="button"
            disabled={!tab.connectionId || tab.isRunning || !tab.sql.trim()}
            onClick={() => {
              if (!tab.connectionId) return;
              useWorkbenchStore.getState().openExportModal({
                kind: "query",
                connectionId: tab.connectionId,
                database: tab.database,
                schema: activeSchema,
                sql: selection.trim() || tab.sql,
              });
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-xs disabled:opacity-40"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
              color: "var(--text-primary)",
            }}
          >
            <Download className="h-3.5 w-3.5" />
            {t("query.exportResult")}
          </button>
          <span>{t("query.maxRows")}</span>
          <select
            value={tab.maxRows}
            onChange={(e) => updateQueryTab(tab.id, { maxRows: Number(e.target.value) })}
            className="rounded border px-2 py-1 font-mono text-xs outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {[200, 500, 1000, 5000, 10000].map((lim) => (
              <option key={lim} value={lim}>
                {lim}
              </option>
            ))}
          </select>
        </div>
      </div>

      {/* Resizable Editor / Results split */}
      <div ref={splitContainerRef} className="flex min-h-0 flex-1 flex-col overflow-hidden">
        <div style={{ height: `${editorRatio * 100}%` }} className="min-h-0 shrink-0">
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <SqlEditor
              value={tab.sql}
              onChange={(next) => updateQueryTab(tab.id, { sql: next })}
              onRun={(selectedText) => triggerSqlAction("run", selectedText)}
              onRunCurrent={(pos) => handleRunCurrentStatement(pos)}
              onCursorChange={(pos) => {
                cursorOffsetRef.current = pos;
              }}
              onFormat={() => {
                void handleFormatSql();
              }}
              theme={theme}
              dialect={statementDialect}
              schema={completionSchema}
              defaultSchema={activeSchema ?? tab.database}
              onSelectionChange={setSelection}
            />
          </Suspense>
        </div>

        <div
          role="separator"
          aria-orientation="horizontal"
          onMouseDown={startSplitResize}
          className="h-1 shrink-0 cursor-row-resize border-y transition-colors hover:bg-sky-400/50"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
          }}
        />

        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {tab.isRunning ? (
            <div
              className="flex h-full items-center justify-center gap-2 text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>{t("table.loading")}</span>
            </div>
          ) : tab.error ? (
            <div
              className="m-3 space-y-2 rounded border p-3 font-mono text-xs break-all select-text"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239, 68, 68, 0.1)",
                color: "var(--danger)",
              }}
            >
              <div>{tab.error}</div>
              <button
                type="button"
                onClick={() =>
                  useWorkbenchStore.getState().openAiAssistantModal({
                    task: "fix_sql_error",
                    queryTabId: tab.id,
                    connectionId: tab.connectionId,
                    database: tab.database,
                    schema: activeSchema,
                    dbType: selectedConn?.db_type,
                    sql: tab.sql,
                    errorMessage: tab.error,
                  })
                }
                className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 font-sans text-[11px] font-medium"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                <Bot className="h-3.5 w-3.5" />
                {t("query.aiFixError")}
              </button>
            </div>
          ) : !tab.response && !tab.explainPlan && pinnedResults.length === 0 ? (
            <div
              className="flex h-full items-center justify-center text-xs"
              style={{ color: "var(--text-muted)" }}
            >
              {t("query.emptyHint")}
            </div>
          ) : (
            <>
              <div
                className="flex h-8 shrink-0 items-center gap-1 overflow-x-auto border-b px-2 text-xs"
                style={{
                  backgroundColor: "var(--bg-elevated)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                {results.map((r, idx) => (
                  <button
                    key={idx}
                    type="button"
                    onClick={() => {
                      setActivePinId(null);
                      setCompareMode(false);
                      updateQueryTab(tab.id, { activeResultIndex: idx });
                    }}
                    className="cursor-pointer rounded px-2.5 py-1 text-xs font-medium whitespace-nowrap"
                    style={{
                      backgroundColor:
                        !activePinned && !compareMode && tab.activeResultIndex === idx
                          ? "var(--bg-canvas)"
                          : "transparent",
                      color:
                        !activePinned && !compareMode && tab.activeResultIndex === idx
                          ? "var(--text-primary)"
                          : "var(--text-secondary)",
                    }}
                  >
                    {t("query.resultTab", { n: idx + 1 })} ({r.rows.length})
                  </button>
                ))}
                {pinnedResults.map((pin) => {
                  const isActivePin = !compareMode && activePinned?.id === pin.id;
                  return (
                    <div
                      key={pin.id}
                      onClick={() => {
                        setCompareMode(false);
                        setActivePinId(pin.id);
                      }}
                      className="flex cursor-pointer items-center gap-1 rounded px-2 py-1 text-xs font-medium whitespace-nowrap"
                      style={{
                        backgroundColor: isActivePin ? "var(--bg-canvas)" : "transparent",
                        color: isActivePin ? "var(--accent)" : "var(--text-secondary)",
                      }}
                    >
                      <Pin className="h-3 w-3" />
                      <span>
                        {pin.label} ({pin.result.rows.length})
                      </span>
                      <button
                        type="button"
                        title={t("resultPin.unpin")}
                        onClick={(e) => {
                          e.stopPropagation();
                          if (activePinId === pin.id) setActivePinId(null);
                          unpinQueryResult(tab.id, pin.id);
                        }}
                        className="dbcat-icon-btn ml-0.5 rounded p-0.5 opacity-60 hover:opacity-100"
                      >
                        <X className="h-2.5 w-2.5" />
                      </button>
                    </div>
                  );
                })}
                {tab.response && (
                  <button
                    type="button"
                    onClick={() => {
                      setActivePinId(null);
                      setCompareMode(false);
                      updateQueryTab(tab.id, { activeResultIndex: -1 });
                    }}
                    className="cursor-pointer rounded px-2.5 py-1 text-xs font-medium whitespace-nowrap"
                    style={{
                      backgroundColor: showingMessages ? "var(--bg-canvas)" : "transparent",
                      color: showingMessages ? "var(--text-primary)" : "var(--text-secondary)",
                    }}
                  >
                    {t("query.messagesTab")}
                  </button>
                )}
                {tab.explainPlan && (
                  <button
                    type="button"
                    onClick={() => {
                      setActivePinId(null);
                      setCompareMode(false);
                      updateQueryTab(tab.id, { activeResultIndex: -2 });
                    }}
                    className="cursor-pointer rounded px-2.5 py-1 text-xs font-medium whitespace-nowrap"
                    style={{
                      backgroundColor: showingPlan ? "var(--bg-canvas)" : "transparent",
                      color: showingPlan ? "var(--accent)" : "var(--text-secondary)",
                    }}
                  >
                    {t("query.planTab")}
                  </button>
                )}
                {canShowChart && (
                  <button
                    type="button"
                    onClick={() => {
                      setActivePinId(null);
                      setCompareMode(false);
                      updateQueryTab(tab.id, { activeResultIndex: -3 });
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-xs font-medium whitespace-nowrap"
                    style={{
                      backgroundColor: showingChart ? "var(--bg-canvas)" : "transparent",
                      color: showingChart ? "var(--accent)" : "var(--text-secondary)",
                    }}
                  >
                    <BarChart3 className="h-3.5 w-3.5" />
                    {t("query.chartTab")}
                  </button>
                )}

                <div className="ml-auto flex shrink-0 items-center gap-1 pl-2">
                  {activeResult && !activePinned && !compareMode && activeResult.columns.length > 0 && (
                    <button
                      type="button"
                      disabled={pinnedResults.length >= 8}
                      onClick={() => {
                        if (pinnedResults.length >= 8) {
                          pushToast("info", t("resultPin.pinMaxReached"));
                          return;
                        }
                        pinQueryResult(tab.id, activeResult, tab.sql);
                      }}
                      title={
                        pinnedResults.length >= 8
                          ? t("resultPin.pinMaxReached")
                          : t("resultPin.pinBtn")
                      }
                      className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] disabled:cursor-default disabled:opacity-40"
                      style={{
                        borderColor: "var(--border-subtle)",
                        color: "var(--text-secondary)",
                      }}
                    >
                      <Pin className="h-3 w-3" />
                      {t("resultPin.pinBtn")}
                    </button>
                  )}
                  {comparableOptions.length >= 2 && (
                    <button
                      type="button"
                      onClick={() => setCompareMode((v) => !v)}
                      className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] font-medium"
                      style={{
                        borderColor: compareMode ? "var(--accent)" : "var(--border-subtle)",
                        backgroundColor: compareMode ? "var(--accent-soft)" : "transparent",
                        color: compareMode ? "var(--accent)" : "var(--text-secondary)",
                      }}
                    >
                      <GitCompareArrows className="h-3 w-3" />
                      {compareMode ? t("resultPin.exitCompare") : t("resultPin.compareBtn")}
                    </button>
                  )}
                </div>
              </div>

              <div className="min-h-0 flex-1 overflow-hidden">
                {compareMode ? (
                  <Suspense fallback={null}>
                    <ResultDiffView options={comparableOptions} />
                  </Suspense>
                ) : activePinned ? (
                  <DataGrid
                    result={activePinned.result}
                    dialect={copySqlDialect}
                    tableName={tab.objectMeta?.name}
                    schemaName={activeSchema}
                  />
                ) : showingPlan && tab.explainPlan ? (
                  <Suspense fallback={null}>
                    <ExplainPanel
                      plan={tab.explainPlan}
                      onAiAnalyze={() => {
                        const txt = tab.explainPlan?.json_plan
                          ? tab.explainPlan.json_plan
                          : JSON.stringify(tab.explainPlan?.tabular.rows ?? []);
                        const warn = (tab.explainPlan?.warnings ?? []).join("\n");
                        useWorkbenchStore.getState().openAiAssistantModal({
                          task: "analyze_explain",
                          queryTabId: tab.id,
                          connectionId: tab.connectionId,
                          database: tab.database,
                          schema: activeSchema,
                          dbType: selectedConn?.db_type,
                          sql: tab.sql,
                          explainText: warn ? `Warnings:\n${warn}\n\nPlan:\n${txt}` : txt,
                        });
                      }}
                    />
                  </Suspense>
                ) : showingMessages && tab.response ? (
                  <div className="space-y-2 p-4 font-mono text-xs select-text">
                    <div style={{ color: "var(--success)" }}>
                      {t("query.executedSummary", {
                        count: tab.response.executed_statements,
                        ms: tab.response.total_duration_ms,
                      })}
                    </div>
                    {results.map((r, idx) => (
                      <div key={idx} style={{ color: "var(--text-secondary)" }}>
                        #{idx + 1}: {t("grid.rows", { count: r.rows.length })} ·{" "}
                        {t("query.affectedRows", { rows: r.affected_rows })} ·{" "}
                        {t("grid.duration", { ms: r.duration_ms })}
                        {r.last_insert_id
                          ? ` · ${t("query.lastInsertId", { id: r.last_insert_id })}`
                          : ""}
                      </div>
                    ))}
                  </div>
                ) : showingChart && chartResult ? (
                  <Suspense fallback={null}>
                    <ResultChartView result={chartResult} />
                  </Suspense>
                ) : activeResult ? (
                  <DataGrid
                    result={activeResult}
                    dialect={copySqlDialect}
                    tableName={tab.objectMeta?.name}
                    schemaName={activeSchema}
                  />
                ) : null}
              </div>
            </>
          )}
        </div>
      </div>

      <SqlParamsModal
        open={paramPrompt !== null}
        mode={paramPrompt?.mode ?? "run"}
        sql={paramPrompt?.sql ?? ""}
        dialect={sqlDialect}
        params={paramPrompt?.params ?? []}
        initialValues={tab.paramValues}
        onCancel={() => setParamPrompt(null)}
        onSubmit={(substitutedSql, savedValues) => {
          const mode = paramPrompt?.mode ?? "run";
          setQueryTabParamValues(tab.id, savedValues);
          setParamPrompt(null);
          if (mode === "explain") void explainQueryInTab(tab.id, substitutedSql);
          else void runQueryInTab(tab.id, substitutedSql);
        }}
      />
    </div>
  );
}

function TableTabView({ tab }: { tab: TableTab }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const loadTablePage = useWorkbenchStore((s) => s.loadTablePage);
  const setTableFilters = useWorkbenchStore((s) => s.setTableFilters);
  const toggleTableSort = useWorkbenchStore((s) => s.toggleTableSort);
  const openDdlTab = useWorkbenchStore((s) => s.openDdlTab);
  const openDesignTableTab = useWorkbenchStore((s) => s.openDesignTableTab);
  const openExportModal = useWorkbenchStore((s) => s.openExportModal);
  const openImportModal = useWorkbenchStore((s) => s.openImportModal);
  const openMockDataModal = useWorkbenchStore((s) => s.openMockDataModal);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);

  const [filterBarOpen, setFilterBarOpen] = useState(false);
  const [draftFilters, setDraftFilters] = useState<TableFilter[]>(tab.filters);

  useEffect(() => {
    setDraftFilters(tab.filters);
  }, [tab.filters]);

  const conn = connections.find((c) => c.id === tab.connectionId);
  const isCh = conn?.db_type === "clickhouse";
  const isMssql = conn?.db_type === "mssql";
  const isMongo = conn?.db_type === "mongodb";
  const isOltp = !isCh && !isMssql && !isMongo;
  const canExport = isOltp || isCh || isMssql;
  const canEdit = isOltp || isMssql;
  const cols = tab.pageData?.result.columns ?? [];

  const [chStatsModal, setChStatsModal] = useState<ClickHouseTableStats | null>(null);
  const [chStatsLoading, setChStatsLoading] = useState(false);

  const openChStats = async () => {
    setChStatsLoading(true);
    try {
      const s = await clickhouseTableStats(tab.connectionId, tab.database, tab.table);
      setChStatsModal(s);
    } catch (err) {
      addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    } finally {
      setChStatsLoading(false);
    }
  };

  const addFilterRow = () => {
    const firstCol = cols[0]?.name ?? "";
    setDraftFilters((prev) => [...prev, { column: firstCol, op: "eq", value: "" }]);
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div
        className="flex min-h-10 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <div className="flex min-w-0 items-center gap-1.5 font-mono">
          <Table2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
          <span className="truncate" style={{ color: "var(--text-secondary)" }}>
            {conn?.name ?? tab.connectionId} / {tab.database}
            {tab.schema ? ` / ${tab.schema}` : ""} /
          </span>
          <span className="truncate font-semibold" style={{ color: "var(--text-primary)" }}>
            {tab.table}
          </span>
        </div>

        <div className="flex shrink-0 flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => {
              setFilterBarOpen((v) => {
                const next = !v;
                if (next && draftFilters.length === 0 && cols.length > 0) {
                  setDraftFilters([{ column: cols[0].name, op: "eq", value: "" }]);
                }
                return next;
              });
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor:
                filterBarOpen || tab.filters.length > 0 ? "var(--accent)" : "var(--border-subtle)",
              backgroundColor:
                filterBarOpen || tab.filters.length > 0
                  ? "var(--accent-soft)"
                  : "var(--bg-elevated)",
              color:
                filterBarOpen || tab.filters.length > 0 ? "var(--accent)" : "var(--text-primary)",
            }}
          >
            <Filter className="h-3.5 w-3.5" />
            {t("table.filter")}
            {tab.filters.length > 0 ? ` (${tab.filters.length})` : ""}
          </button>

          <button
            type="button"
            onClick={() => {
              void loadTablePage(tab.id);
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
            }}
          >
            <RefreshCw className={`h-3.5 w-3.5 ${tab.isLoading ? "animate-spin" : ""}`} />
            {t("table.refresh")}
          </button>

          {canExport && (
            <button
              type="button"
              onClick={() =>
                openExportModal({
                  kind: "table",
                  connectionId: tab.connectionId,
                  database: tab.database,
                  schema: tab.schema,
                  table: tab.table,
                  filters: tab.filters,
                  sort: tab.sort,
                })
              }
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              <Download className="h-3.5 w-3.5" />
              {t("table.exportBtn")}
            </button>
          )}

          {isCh && (
            <button
              type="button"
              disabled={chStatsLoading}
              onClick={() => {
                void openChStats();
              }}
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              {chStatsLoading ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Gauge className="h-3.5 w-3.5" />
              )}
              {t("ch.statsBtn")}
            </button>
          )}

          {isOltp && (
            <>
              <button
                type="button"
                onClick={() =>
                  openImportModal({
                    kind: "table",
                    connectionId: tab.connectionId,
                    database: tab.database,
                    schema: tab.schema,
                    table: tab.table,
                  })
                }
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <Upload className="h-3.5 w-3.5" />
                {t("table.importBtn")}
              </button>

              <button
                type="button"
                onClick={() =>
                  openMockDataModal({
                    connectionId: tab.connectionId,
                    database: tab.database,
                    schema: tab.schema,
                    table: tab.table,
                  })
                }
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <Sparkles className="h-3.5 w-3.5" />
                {t("table.mockData")}
              </button>

              <button
                type="button"
                onClick={() => {
                  void openDesignTableTab(tab.connectionId, tab.database, tab.table, tab.schema);
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                }}
              >
                <Wrench className="h-3.5 w-3.5" />
                {t("table.design")}
              </button>
            </>
          )}

          <button
            type="button"
            onClick={() => {
              void openDdlTab(tab.connectionId, tab.database, tab.table, tab.schema);
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
            }}
          >
            <FileCode2 className="h-3.5 w-3.5" />
            {t("table.showDdl")}
          </button>

          <button
            type="button"
            onClick={() => {
              const dt = conn?.db_type;
              let selectSql: string;
              if (dt === "postgres") {
                const sEsc = (tab.schema ?? "public").replaceAll('"', '""');
                const tEsc = tab.table.replaceAll('"', '""');
                selectSql = `SELECT * FROM "${sEsc}"."${tEsc}" LIMIT 100;\n`;
              } else if (dt === "mssql") {
                const sEsc = (tab.schema ?? "dbo").replaceAll("]", "]]");
                const tEsc = tab.table.replaceAll("]", "]]");
                selectSql = `SELECT TOP 100 * FROM [${sEsc}].[${tEsc}];\n`;
              } else if (dt === "sqlite") {
                const tEsc = tab.table.replaceAll('"', '""');
                selectSql = `SELECT * FROM "${tEsc}" LIMIT 100;\n`;
              } else {
                const escaped = tab.table.replaceAll("`", "``");
                selectSql = `SELECT * FROM \`${escaped}\` LIMIT 100;\n`;
              }
              openQueryTab({
                connectionId: tab.connectionId,
                database: tab.database,
                schema: tab.schema,
                initialSql: selectSql,
              });
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--accent)",
              backgroundColor: "var(--accent-soft)",
              color: "var(--accent)",
            }}
          >
            <Code2 className="h-3.5 w-3.5" />
            {t("table.openSql")}
          </button>
        </div>
      </div>

      {/* Filter Bar */}
      {filterBarOpen && (
        <div
          className="space-y-2 border-b px-3 py-2 text-xs"
          style={{
            backgroundColor: "var(--bg-elevated)",
            borderColor: "var(--border-subtle)",
          }}
        >
          {draftFilters.map((f, idx) => {
            const opMeta = FILTER_OPS.find((o) => o.value === f.op) ?? FILTER_OPS[0];
            return (
              <div key={idx} className="flex flex-wrap items-center gap-2">
                <select
                  value={f.column}
                  onChange={(e) =>
                    setDraftFilters((prev) =>
                      prev.map((item, i) => (i === idx ? { ...item, column: e.target.value } : item)),
                    )
                  }
                  className="rounded border px-2 py-1 font-mono text-xs outline-none"
                  style={{
                    backgroundColor: "var(--bg-canvas)",
                    borderColor: "var(--border-strong)",
                    color: "var(--text-primary)",
                  }}
                >
                  {cols.map((c) => (
                    <option key={c.name} value={c.name}>
                      {c.name}
                    </option>
                  ))}
                </select>

                <select
                  value={f.op}
                  onChange={(e) =>
                    setDraftFilters((prev) =>
                      prev.map((item, i) =>
                        i === idx ? { ...item, op: e.target.value as FilterOp } : item,
                      ),
                    )
                  }
                  className="rounded border px-2 py-1 font-mono text-xs outline-none"
                  style={{
                    backgroundColor: "var(--bg-canvas)",
                    borderColor: "var(--border-strong)",
                    color: "var(--text-primary)",
                  }}
                >
                  {FILTER_OPS.map((op) => (
                    <option key={op.value} value={op.value}>
                      {op.label}
                    </option>
                  ))}
                </select>

                {opMeta.needsValue && (
                  <input
                    type="text"
                    value={f.value ?? ""}
                    placeholder={t("table.filterPlaceholder")}
                    onChange={(e) =>
                      setDraftFilters((prev) =>
                        prev.map((item, i) =>
                          i === idx ? { ...item, value: e.target.value } : item,
                        ),
                      )
                    }
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        void setTableFilters(tab.id, draftFilters);
                      }
                    }}
                    className="min-w-44 flex-1 rounded border px-2.5 py-1 font-mono text-xs outline-none focus:border-sky-400"
                    style={{
                      backgroundColor: "var(--bg-canvas)",
                      borderColor: "var(--border-strong)",
                      color: "var(--text-primary)",
                    }}
                  />
                )}

                <button
                  type="button"
                  onClick={() => setDraftFilters((prev) => prev.filter((_, i) => i !== idx))}
                  className="cursor-pointer opacity-70 hover:opacity-100"
                  style={{ color: "var(--danger)" }}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            );
          })}

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={addFilterRow}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px]"
              style={{
                borderColor: "var(--border-strong)",
                backgroundColor: "var(--bg-surface)",
              }}
            >
              <Plus className="h-3 w-3" />
              {t("table.addFilter")}
            </button>
            <button
              type="button"
              onClick={() => {
                void setTableFilters(tab.id, draftFilters);
              }}
              className="cursor-pointer rounded px-2.5 py-1 text-[11px] font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              {t("table.applyFilter")}
            </button>
            <button
              type="button"
              onClick={() => {
                setDraftFilters([]);
                void setTableFilters(tab.id, []);
              }}
              className="cursor-pointer rounded border px-2 py-1 text-[11px]"
              style={{
                borderColor: "var(--border-subtle)",
                color: "var(--text-secondary)",
              }}
            >
              {t("table.clearFilter")}
            </button>
          </div>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-hidden">
        {tab.isLoading && !tab.pageData ? (
          <div
            className="flex h-full items-center justify-center gap-2 text-xs"
            style={{ color: "var(--text-secondary)" }}
          >
            <Loader2 className="h-4 w-4 animate-spin" />
            <span>{t("table.loading")}</span>
          </div>
        ) : tab.error ? (
          <div
            className="m-3 rounded border p-3 font-mono text-xs break-all select-text"
            style={{
              borderColor: "var(--danger)",
              backgroundColor: "rgba(239, 68, 68, 0.1)",
              color: "var(--danger)",
            }}
          >
            {tab.error}
          </div>
        ) : tab.pageData ? (
          <DataGrid
            result={tab.pageData.result}
            dialect={
              conn?.db_type === "mariadb" ||
              conn?.db_type === "postgres" ||
              conn?.db_type === "sqlite" ||
              conn?.db_type === "mssql" ||
              conn?.db_type === "clickhouse"
                ? conn.db_type
                : "mysql"
            }
            tableName={tab.table}
            schemaName={tab.schema}
            sort={tab.sort}
            onSort={(col) => {
              void toggleTableSort(tab.id, col);
            }}
            editable={canEdit}
            readOnlyConnection={Boolean(conn?.read_only)}
            primaryKeyColumns={tab.pageData.primary_key_columns}
            onPreviewMutations={(mutations) =>
              previewTableMutations(
                tab.database,
                tab.table,
                mutations,
                tab.schema ?? null,
                conn?.db_type ?? null,
              )
            }
            onCommitMutations={async (mutations) => {
              const res = await applyTableMutations(
                tab.connectionId,
                tab.database,
                tab.table,
                mutations,
                tab.schema ?? null,
              );
              addLogKey("info", "logs.mutationsCommitted", {
                inserted: res.inserted,
                updated: res.updated,
                deleted: res.deleted,
                ms: res.duration_ms,
              });
              await loadTablePage(tab.id);
            }}
            pagination={{
              page: tab.pageData.page,
              pageSize: tab.pageData.page_size,
              hasMore: tab.pageData.has_more,
              totalRows: tab.pageData.total_rows,
              onPageChange: (nextPage) => {
                void loadTablePage(tab.id, nextPage, tab.pageSize);
              },
              onPageSizeChange: (nextSize) => {
                void loadTablePage(tab.id, 1, nextSize);
              },
            }}
          />
        ) : (
          <div
            className="flex h-full flex-col items-center justify-center gap-3 text-xs"
            style={{ color: "var(--text-muted)" }}
          >
            <span>{t("table.restoredHint")}</span>
            <button
              type="button"
              onClick={() => {
                void loadTablePage(tab.id, tab.page, tab.pageSize);
              }}
              className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 text-xs font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              <RefreshCw className="h-3.5 w-3.5" />
              {t("table.loadData")}
            </button>
          </div>
        )}
      </div>

      {chStatsModal && (
        <div className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4">
          <div className="dbcat-modal flex max-h-[82vh] w-full max-w-2xl flex-col rounded-xl border p-4">
            <div className="mb-3 flex items-center justify-between">
              <div>
                <h3 className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
                  {t("ch.statsTitle")} — {chStatsModal.database}.{chStatsModal.table}
                </h3>
                <p className="text-xs" style={{ color: "var(--text-muted)" }}>
                  {chStatsModal.engine}
                </p>
              </div>
              <button
                type="button"
                onClick={() => setChStatsModal(null)}
                className="dbcat-icon-btn rounded p-1"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="mb-3 grid grid-cols-2 gap-2 text-xs sm:grid-cols-4">
              {[
                { label: t("ch.statsRows"), value: chStatsModal.total_rows.toLocaleString() },
                { label: t("ch.statsParts"), value: chStatsModal.total_parts.toLocaleString() },
                {
                  label: t("ch.statsDisk"),
                  value: `${(chStatsModal.total_bytes_on_disk / 1024).toFixed(1)} KB`,
                },
                {
                  label: t("ch.statsRatio"),
                  value:
                    chStatsModal.compression_ratio > 0
                      ? `${chStatsModal.compression_ratio.toFixed(2)}x`
                      : "-",
                },
              ].map((card) => (
                <div
                  key={card.label}
                  className="rounded-lg border p-2.5"
                  style={{
                    backgroundColor: "var(--bg-surface)",
                    borderColor: "var(--border-subtle)",
                  }}
                >
                  <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {card.label}
                  </div>
                  <div className="mt-0.5 font-mono font-semibold" style={{ color: "var(--text-primary)" }}>
                    {card.value}
                  </div>
                </div>
              ))}
            </div>
            <div
              className="min-h-0 flex-1 overflow-auto rounded-lg border"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <table className="w-full border-collapse text-left font-mono text-xs">
                <thead style={{ backgroundColor: "var(--bg-surface)" }}>
                  <tr>
                    <th className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                      {t("ch.colPartition")}
                    </th>
                    <th className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                      {t("ch.statsParts")}
                    </th>
                    <th className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                      {t("ch.statsRows")}
                    </th>
                    <th className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                      {t("ch.statsDisk")}
                    </th>
                    <th className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                      {t("ch.statsUncompressed")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {chStatsModal.partitions.length === 0 ? (
                    <tr>
                      <td colSpan={5} className="px-3 py-6 text-center" style={{ color: "var(--text-muted)" }}>
                        {t("ch.noPartitions")}
                      </td>
                    </tr>
                  ) : (
                    chStatsModal.partitions.map((p) => (
                      <tr key={p.partition} className="dbcat-row-hover">
                        <td className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                          {p.partition}
                        </td>
                        <td className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                          {p.parts}
                        </td>
                        <td className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                          {p.rows.toLocaleString()}
                        </td>
                        <td className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                          {(p.bytes_on_disk / 1024).toFixed(1)} KB
                        </td>
                        <td className="border-b px-2.5 py-1.5" style={{ borderColor: "var(--border-subtle)" }}>
                          {(p.data_uncompressed_bytes / 1024).toFixed(1)} KB
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function TabWorkspace() {
  const { t } = useI18n();
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const setActiveTab = useWorkbenchStore((s) => s.setActiveTab);
  const closeTab = useWorkbenchStore((s) => s.closeTab);
  const closeOtherTabs = useWorkbenchStore((s) => s.closeOtherTabs);
  const closeTabsToRight = useWorkbenchStore((s) => s.closeTabsToRight);
  const closeAllTabs = useWorkbenchStore((s) => s.closeAllTabs);
  const duplicateTab = useWorkbenchStore((s) => s.duplicateTab);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const connections = useWorkbenchStore((s) => s.connections);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [tabCtxMenu, setTabCtxMenu] = useState<{
    x: number;
    y: number;
    items: ContextMenuItem[];
  } | null>(null);

  const openTabContextMenu = (e: React.MouseEvent, tab: WorkbenchTab, idx: number) => {
    e.preventDefault();
    e.stopPropagation();
    const isLast = idx >= tabs.length - 1;
    const items: ContextMenuItem[] = [];
    if (tab.type === "query") {
      items.push(
        {
          label: t("tabs.ctxDuplicate"),
          icon: <FileCode2 className="h-3.5 w-3.5" />,
          onClick: () => duplicateTab(tab.id),
        },
        {
          label: t("tabs.ctxCopySql"),
          icon: <Copy className="h-3.5 w-3.5" />,
          disabled: !tab.sql.trim(),
          onClick: () => {
            void navigator.clipboard
              .writeText(tab.sql)
              .then(() => {
                const preview = tab.sql.length > 42 ? `${tab.sql.slice(0, 42)}…` : tab.sql;
                pushToast("info", t("toast.copied", { text: preview }), 2200);
              })
              .catch(() => {});
          },
        },
      );
    }
    items.push(
      {
        label: t("tabs.ctxClose"),
        icon: <X className="h-3.5 w-3.5" />,
        dividerBefore: items.length > 0,
        onClick: () => closeTab(tab.id),
      },
      {
        label: t("tabs.ctxCloseOthers"),
        disabled: tabs.length <= 1,
        onClick: () => closeOtherTabs(tab.id),
      },
      {
        label: t("tabs.ctxCloseRight"),
        disabled: isLast,
        onClick: () => closeTabsToRight(tab.id),
      },
      {
        label: t("tabs.ctxCloseAll"),
        danger: true,
        dividerBefore: true,
        onClick: () => closeAllTabs(),
      },
    );
    setTabCtxMenu({ x: e.clientX, y: e.clientY, items });
  };

  const activeTab = tabs.find((tab) => tab.id === activeTabId) ?? tabs[0];

  const getTabTitle = (tab: WorkbenchTab) => {
    if (tab.type === "welcome") return t("tabs.welcome");
    if (tab.type === "table") return tab.table;
    if (tab.type === "redis") return `db${tab.dbIndex}`;
    if (tab.type === "mongo") {
      return tab.collection ? `${tab.database}.${tab.collection}` : `${tab.database} (Console)`;
    }
    if (tab.type === "schema_diff") return t("tabs.schemaDiffTitle");
    if (tab.type === "data_diff") return t("tabs.dataDiffTitle");
    if (tab.type === "er_diagram") {
      return `${t("tabs.erDiagramTitle")}: ${tab.schema ? `${tab.database}.${tab.schema}` : tab.database}`;
    }
    if (tab.type === "monitor") {
      const cname = connections.find((c) => c.id === tab.connectionId)?.name ?? "";
      return cname ? `${t("tabs.monitorTitle")}: ${cname}` : t("tabs.monitorTitle");
    }
    if (tab.type === "designer") {
      return tab.mode === "create"
        ? t("designer.newTableTitle")
        : `${tab.tableName ?? tab.draft.name}`;
    }
    return tab.titleOverride ?? t("tabs.queryTitle", { n: tab.queryIndex });
  };

  return (
    <section
      className="flex min-h-0 flex-1 flex-col"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      {/* Tab bar */}
      <div
        className="flex h-10 shrink-0 items-center overflow-x-auto border-b"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {tabs.map((tab, idx) => {
          const isActive = tab.id === activeTab?.id;
          const title = getTabTitle(tab);
          const tabConnId =
            tab.type === "query" ||
            tab.type === "table" ||
            tab.type === "designer" ||
            tab.type === "redis" ||
            tab.type === "mongo" ||
            tab.type === "er_diagram" ||
            tab.type === "monitor"
              ? tab.connectionId
              : undefined;
          const tabColorTag = tabConnId
            ? connections.find((c) => c.id === tabConnId)?.color_tag
            : undefined;
          return (
            <div
              key={tab.id}
              onClick={() => setActiveTab(tab.id)}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  closeTab(tab.id);
                }
              }}
              onContextMenu={(e) => openTabContextMenu(e, tab, idx)}
              className={`group flex h-full cursor-pointer items-center gap-2 border-r px-3.5 text-[13px] transition-colors ${
                isActive ? "" : "dbcat-row-hover"
              }`}
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: isActive ? "var(--bg-canvas)" : "transparent",
                color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
                borderTop: isActive ? "2px solid var(--accent)" : "2px solid transparent",
              }}
            >
              {tabColorTag && (
                <span
                  className="h-1.5 w-1.5 shrink-0 rounded-full"
                  style={{ backgroundColor: tabColorTag }}
                />
              )}
              {tab.type === "query" ? (
                <Code2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "table" ? (
                <Table2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "designer" ? (
                <Wrench className="h-4 w-4 shrink-0" style={{ color: "var(--warning)" }} />
              ) : tab.type === "redis" ? (
                <DbEngineIcon dbType="redis" size={14} className="shrink-0" />
              ) : tab.type === "mongo" ? (
                <DbEngineIcon dbType="mongodb" size={14} className="shrink-0" />
              ) : tab.type === "schema_diff" ? (
                <GitCompareArrows className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "data_diff" ? (
                <Repeat2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "er_diagram" ? (
                <GitFork className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "monitor" ? (
                <HeartPulse className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : (
                <DbCatLogo size={15} withBackground={false} className="shrink-0" />
              )}
              <span className="whitespace-nowrap">
                {title}
                {tab.type === "query" && tab.filePath && tab.sql !== tab.savedSql && (
                  <span
                    className="ml-1 inline-block text-[10px]"
                    style={{ color: "var(--warning)" }}
                    title={t("query.unsavedChanges")}
                  >
                    ●
                  </span>
                )}
              </span>
              <button
                type="button"
                aria-label={t("tabs.closeTab", { title })}
                onClick={(e) => {
                  e.stopPropagation();
                  closeTab(tab.id);
                }}
                className="dbcat-icon-btn ml-1 flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-60 transition-opacity hover:opacity-100"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          );
        })}
        <button
          type="button"
          onClick={() => openQueryTab()}
          title={t("tabs.newQueryTooltip", { shortcut: formatShortcut("Mod+T") })}
          className="dbcat-icon-btn mx-1.5 flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          <Plus className="h-4 w-4" />
        </button>
      </div>

      {/* Tab content */}
      <div className="min-h-0 flex-1 overflow-hidden">
        {activeTab?.type === "welcome" ? (
          <WelcomeView />
        ) : activeTab?.type === "query" ? (
          <QueryTabView key={activeTab.id} tab={activeTab} />
        ) : activeTab?.type === "table" ? (
          <TableTabView key={activeTab.id} tab={activeTab} />
        ) : activeTab?.type === "redis" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <RedisBrowserTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "mongo" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <MongoBrowserTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "schema_diff" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <SchemaDiffTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "data_diff" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <DataDiffTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "er_diagram" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <ErDiagramTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "monitor" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <ServerMonitorTab key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : activeTab?.type === "designer" ? (
          <Suspense
            fallback={
              <div
                className="flex h-full items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <Loader2 className="h-4 w-4 animate-spin" />
              </div>
            }
          >
            <TableDesigner key={activeTab.id} tab={activeTab} />
          </Suspense>
        ) : null}
      </div>

      {tabCtxMenu && (
        <ContextMenu
          x={tabCtxMenu.x}
          y={tabCtxMenu.y}
          items={tabCtxMenu.items}
          onClose={() => setTabCtxMenu(null)}
        />
      )}
    </section>
  );
}
