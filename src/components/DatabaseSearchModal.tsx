import { useEffect, useMemo, useState } from "react";
import {
  Code2,
  Columns3,
  Database,
  ExternalLink,
  Eye,
  Loader2,
  Search,
  Table2,
  X,
  Zap,
} from "lucide-react";
import { DbEngineIcon } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import {
  type DbSearchHit,
  type DbSearchResult,
  formatIpcError,
  searchDatabaseObjects,
} from "@/lib/ipc";
import { dbCacheKey, useWorkbenchStore } from "@/store/workbench";

function isSqlEngine(dbType: string): boolean {
  return dbType !== "redis" && dbType !== "mongodb";
}

function hitIcon(type: string) {
  switch (type) {
    case "table":
      return <Table2 className="h-3.5 w-3.5 shrink-0 text-sky-400" />;
    case "view":
      return <Eye className="h-3.5 w-3.5 shrink-0 text-indigo-400" />;
    case "column":
      return <Columns3 className="h-3.5 w-3.5 shrink-0 text-emerald-400" />;
    case "trigger":
      return <Zap className="h-3.5 w-3.5 shrink-0 text-amber-400" />;
    default:
      return <Code2 className="h-3.5 w-3.5 shrink-0 text-purple-400" />;
  }
}

export function DatabaseSearchModal() {
  const { t } = useI18n();
  const target = useWorkbenchStore((s) => s.dbSearchModal);
  const close = useWorkbenchStore((s) => s.closeDbSearchModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const openTableTab = useWorkbenchStore((s) => s.openTableTab);
  const openObjectDefinitionTab = useWorkbenchStore((s) => s.openObjectDefinitionTab);

  const sqlConns = useMemo(
    () => connections.filter((c) => isSqlEngine(c.db_type)),
    [connections],
  );

  const [connId, setConnId] = useState<string>(
    () =>
      target?.connectionId ||
      sqlConns.find((c) => Boolean(connectedIds[c.id]))?.id ||
      sqlConns[0]?.id ||
      "",
  );
  const [database, setDatabase] = useState<string>(() => target?.database || "");
  const [schema, setSchema] = useState<string>(() => target?.schema || "");
  const [query, setQuery] = useState("");
  const [searchTables, setSearchTables] = useState(true);
  const [searchViews, setSearchViews] = useState(true);
  const [searchColumns, setSearchColumns] = useState(true);
  const [searchRoutines, setSearchRoutines] = useState(true);
  const [searchTriggers, setSearchTriggers] = useState(true);
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<DbSearchResult | null>(null);

  const selectedConn = sqlConns.find((c) => c.id === connId);
  const dbs = databasesByConn[connId] ?? [];
  const schemas =
    database && (selectedConn?.db_type === "postgres" || selectedConn?.db_type === "mssql")
      ? schemasByDb[dbCacheKey(connId, database)] ?? []
      : [];

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [close]);

  useEffect(() => {
    if (!connId || !connectedIds[connId]) return;
    if (!databasesByConn[connId]) {
      void loadDatabases(connId);
    }
  }, [connId, connectedIds, databasesByConn, loadDatabases]);

  useEffect(() => {
    if (!connId || !database || !connectedIds[connId]) return;
    if (selectedConn?.db_type !== "postgres" && selectedConn?.db_type !== "mssql") return;
    const key = dbCacheKey(connId, database);
    if (!schemasByDb[key]) {
      void loadSchemas(connId, database);
    }
  }, [connId, database, selectedConn?.db_type, connectedIds, schemasByDb, loadSchemas]);

  const runSearch = async () => {
    const q = query.trim();
    if (!connId || !q) return;
    setLoading(true);
    setError(null);
    try {
      if (!connectedIds[connId]) {
        await connectAction(connId);
      }
      const res = await searchDatabaseObjects(connId, {
        database: database || null,
        schema: schema || null,
        query: q,
        search_tables: searchTables,
        search_views: searchViews,
        search_columns: searchColumns,
        search_routines: searchRoutines,
        search_triggers: searchTriggers,
        case_sensitive: caseSensitive,
        max_results: 200,
      });
      setResult(res);
    } catch (err) {
      setError(formatIpcError(err));
      setResult(null);
    } finally {
      setLoading(false);
    }
  };

  const handleOpenHit = async (hit: DbSearchHit) => {
    const sch = hit.schema ?? undefined;
    if (hit.object_type === "table") {
      await openTableTab(connId, hit.database, hit.object_name, sch);
      close();
      return;
    }
    if (hit.object_type === "column" && hit.parent_name) {
      await openTableTab(connId, hit.database, hit.parent_name, sch);
      close();
      return;
    }
    if (
      hit.object_type === "view" ||
      hit.object_type === "procedure" ||
      hit.object_type === "function" ||
      hit.object_type === "trigger"
    ) {
      await openObjectDefinitionTab(
        connId,
        hit.database,
        hit.object_type,
        hit.object_name,
        sch,
      );
      close();
    }
  };

  const matchedLabel = (m: string) => {
    if (m === "definition") return t("dbSearch.matchedDefinition");
    if (m === "comment") return t("dbSearch.matchedComment");
    return t("dbSearch.matchedName");
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-start justify-center pt-[8vh]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[82vh] w-[min(860px,94vw)] flex-col overflow-hidden rounded-xl border shadow-2xl"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <div
          className="flex items-center justify-between border-b px-4 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2.5">
            <Search className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <div>
              <h2 className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
                {t("dbSearch.title")}
              </h2>
              <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                {t("dbSearch.subtitle")}
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={close}
            className="dbcat-icon-btn rounded p-1"
            style={{ color: "var(--text-muted)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div
          className="space-y-3 border-b px-4 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
            <label className="block space-y-1">
              <span className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                {t("dbSearch.connectionLabel")}
              </span>
              <div className="flex items-center gap-1.5">
                {selectedConn && <DbEngineIcon dbType={selectedConn.db_type} size={14} />}
                <select
                  value={connId}
                  onChange={(e) => {
                    setConnId(e.target.value);
                    setDatabase("");
                    setSchema("");
                  }}
                  className="w-full rounded border px-2 py-1 text-xs outline-none"
                  style={{
                    backgroundColor: "var(--bg-canvas)",
                    borderColor: "var(--border-subtle)",
                    color: "var(--text-primary)",
                  }}
                >
                  {sqlConns.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name}
                    </option>
                  ))}
                </select>
              </div>
            </label>

            <label className="block space-y-1">
              <span className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                {t("dbSearch.databaseLabel")}
              </span>
              <select
                value={database}
                onChange={(e) => {
                  setDatabase(e.target.value);
                  setSchema("");
                }}
                className="w-full rounded border px-2 py-1 text-xs outline-none"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-primary)",
                }}
              >
                <option value="">{t("dbSearch.allDatabases")}</option>
                {dbs.map((db) => (
                  <option key={db} value={db}>
                    {db}
                  </option>
                ))}
              </select>
            </label>

            <label className="block space-y-1">
              <span className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                {t("dbSearch.schemaLabel")}
              </span>
              <select
                value={schema}
                disabled={schemas.length === 0}
                onChange={(e) => setSchema(e.target.value)}
                className="w-full rounded border px-2 py-1 text-xs outline-none disabled:opacity-50"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-primary)",
                }}
              >
                <option value="">{t("dbSearch.allSchemas")}</option>
                {schemas.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="flex items-center gap-2">
            <input
              type="text"
              autoFocus
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  void runSearch();
                }
              }}
              placeholder={t("dbSearch.queryPlaceholder")}
              className="flex-1 rounded-md border px-3 py-1.5 text-xs outline-none"
              style={{
                backgroundColor: "var(--bg-canvas)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            />
            <button
              type="button"
              disabled={loading || !connId || !query.trim()}
              onClick={() => void runSearch()}
              className="flex cursor-pointer items-center gap-1.5 rounded-md px-3.5 py-1.5 text-xs font-medium disabled:cursor-default disabled:opacity-50"
              style={{
                backgroundColor: "var(--accent)",
                color: "var(--accent-fg)",
              }}
            >
              {loading ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Search className="h-3.5 w-3.5" />
              )}
              {loading ? t("dbSearch.searching") : t("dbSearch.searchBtn")}
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-3 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            {[
              [searchTables, setSearchTables, t("dbSearch.scopeTables")],
              [searchViews, setSearchViews, t("dbSearch.scopeViews")],
              [searchColumns, setSearchColumns, t("dbSearch.scopeColumns")],
              [searchRoutines, setSearchRoutines, t("dbSearch.scopeRoutines")],
              [searchTriggers, setSearchTriggers, t("dbSearch.scopeTriggers")],
              [caseSensitive, setCaseSensitive, t("dbSearch.caseSensitive")],
            ].map(([checked, setter, label], idx) => (
              <label key={idx} className="flex cursor-pointer items-center gap-1.5">
                <input
                  type="checkbox"
                  checked={checked as boolean}
                  onChange={(e) => (setter as (v: boolean) => void)(e.target.checked)}
                />
                <span>{label as string}</span>
              </label>
            ))}
          </div>
        </div>

        <div className="min-h-[220px] flex-1 overflow-auto p-3">
          {error && (
            <div
              className="mb-3 rounded-md border px-3 py-2 text-xs"
              style={{
                borderColor: "rgba(239,68,68,0.4)",
                backgroundColor: "rgba(239,68,68,0.08)",
                color: "#f87171",
              }}
            >
              {error}
            </div>
          )}

          {!result && !loading && !error && (
            <div
              className="flex h-48 flex-col items-center justify-center gap-2 text-xs"
              style={{ color: "var(--text-muted)" }}
            >
              <Database className="h-6 w-6 opacity-40" />
              <span>{t("dbSearch.emptyHint")}</span>
            </div>
          )}

          {result && (
            <div className="space-y-2">
              <div
                className="flex items-center justify-between px-1 text-[11px]"
                style={{ color: "var(--text-muted)" }}
              >
                <span>
                  {t("dbSearch.summary", {
                    hits: result.hits.length,
                    scanned: result.scanned_objects,
                    ms: result.duration_ms,
                  })}
                </span>
                {result.truncated && (
                  <span className="text-amber-400">{t("dbSearch.truncatedNotice")}</span>
                )}
              </div>

              {result.hits.length === 0 ? (
                <div
                  className="py-12 text-center text-xs"
                  style={{ color: "var(--text-muted)" }}
                >
                  {t("dbSearch.noHits")}
                </div>
              ) : (
                <div className="space-y-1">
                  {result.hits.map((hit, idx) => (
                    <div
                      key={`${hit.database}-${hit.schema ?? ""}-${hit.object_type}-${hit.parent_name ?? ""}-${hit.object_name}-${idx}`}
                      className="dbcat-row-hover flex cursor-pointer items-start justify-between gap-3 rounded-md border px-3 py-2"
                      style={{ borderColor: "var(--border-subtle)" }}
                      onDoubleClick={() => void handleOpenHit(hit)}
                    >
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-center gap-1.5 text-xs">
                          {hitIcon(hit.object_type)}
                          <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                            {hit.parent_name
                              ? `${hit.parent_name}.${hit.object_name}`
                              : hit.object_name}
                          </span>
                          <span
                            className="rounded px-1.5 py-0.5 text-[10px]"
                            style={{
                              backgroundColor: "var(--bg-elevated)",
                              color: "var(--text-secondary)",
                            }}
                          >
                            {hit.object_type}
                          </span>
                          <span
                            className="rounded px-1.5 py-0.5 text-[10px]"
                            style={{
                              backgroundColor: "var(--bg-canvas)",
                              color: "var(--text-muted)",
                            }}
                          >
                            {hit.database}
                            {hit.schema ? `.${hit.schema}` : ""}
                          </span>
                          <span
                            className="rounded px-1.5 py-0.5 text-[10px]"
                            style={{ color: "var(--accent)" }}
                          >
                            {matchedLabel(hit.matched_in)}
                          </span>
                        </div>
                        <div
                          className="truncate font-mono text-[11px]"
                          style={{ color: "var(--text-secondary)" }}
                          title={hit.snippet}
                        >
                          {hit.snippet}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => void handleOpenHit(hit)}
                        className="dbcat-icon-btn flex shrink-0 items-center gap-1 rounded border px-2 py-1 text-[11px]"
                        style={{
                          borderColor: "var(--border-subtle)",
                          color: "var(--text-secondary)",
                        }}
                      >
                        <ExternalLink className="h-3 w-3" />
                        {t("dbSearch.openBtn")}
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
