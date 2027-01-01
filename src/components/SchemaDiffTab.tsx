import { useI18n } from "@/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowLeftRight,
  Bot,
  Check,
  Code2,
  Copy,
  GitCompareArrows,
  Loader2,
  Play,
  Search,
} from "lucide-react";
import { ActionDialog } from "@/components/ContextMenu";
import { copyTextSafe } from "@/lib/format";
import {
  type DiffAction,
  type SchemaDiffItem,
  type SchemaDiffOptions,
  type SchemaDiffResult,
  type SchemaEndpoint,
  applySchemaDiff,
  compareSchemas,
  formatIpcError,
} from "@/lib/ipc";
import { type SchemaDiffTab as SchemaDiffTabState, useWorkbenchStore } from "@/store/workbench";

function actionBadgeStyle(action: DiffAction): { bg: string; color: string; label: string } {
  switch (action) {
    case "create":
      return { bg: "rgba(34,197,94,0.16)", color: "#4ade80", label: "CREATE" };
    case "alter":
      return { bg: "rgba(245,158,11,0.16)", color: "#fbbf24", label: "ALTER" };
    case "drop":
      return { bg: "rgba(239,68,68,0.16)", color: "#f87171", label: "DROP" };
  }
}

export function SchemaDiffTab({ tab }: { tab: SchemaDiffTabState }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const loadDatabaseObjects = useWorkbenchStore((s) => s.loadDatabaseObjects);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);

  const sqlConnections = useMemo(
    () =>
      connections.filter(
        (c) =>
          c.db_type !== "redis" &&
          c.db_type !== "clickhouse" &&
          c.db_type !== "mssql" &&
          c.db_type !== "mongodb",
      ),
    [connections],
  );

  const [srcConnId, setSrcConnId] = useState(
    tab.initialSource?.connectionId ?? sqlConnections[0]?.id ?? "",
  );
  const [srcDb, setSrcDb] = useState(tab.initialSource?.database ?? "");
  const [srcSchema, setSrcSchema] = useState(tab.initialSource?.schema ?? "");

  const [tgtConnId, setTgtConnId] = useState(
    tab.initialSource?.connectionId ?? sqlConnections[1]?.id ?? sqlConnections[0]?.id ?? "",
  );
  const [tgtDb, setTgtDb] = useState("");
  const [tgtSchema, setTgtSchema] = useState("");

  const [options, setOptions] = useState<SchemaDiffOptions>({
    include_drops: true,
    include_views: true,
    ignore_comments: false,
    ignore_table_options: false,
  });

  const [comparing, setComparing] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [applyNotice, setApplyNotice] = useState<string | null>(null);
  const [result, setResult] = useState<SchemaDiffResult | null>(null);
  const [selectedIds, setSelectedIds] = useState<Record<string, boolean>>({});
  const [filter, setFilter] = useState("");
  const [copied, setCopied] = useState(false);
  const [confirmDestructiveCount, setConfirmDestructiveCount] = useState<number | null>(null);

  const srcConn = sqlConnections.find((c) => c.id === srcConnId);
  const tgtConn = sqlConnections.find((c) => c.id === tgtConnId);
  const srcDbs = srcConnId ? (databasesByConn[srcConnId] ?? []) : [];
  const tgtDbs = tgtConnId ? (databasesByConn[tgtConnId] ?? []) : [];
  const srcSchemas =
    srcConn?.db_type === "postgres" && srcDb
      ? (schemasByDb[`${srcConnId}::${srcDb}`] ?? [])
      : [];
  const tgtSchemas =
    tgtConn?.db_type === "postgres" && tgtDb
      ? (schemasByDb[`${tgtConnId}::${tgtDb}`] ?? [])
      : [];

  const ensureLoaded = useCallback(
    async (connId: string, db: string, isPg: boolean) => {
      if (!connId) return;
      if (!connectedIds[connId]) {
        await connectAction(connId);
      }
      if ((useWorkbenchStore.getState().databasesByConn[connId] ?? []).length === 0) {
        await loadDatabases(connId);
      }
      if (isPg && db) {
        const key = `${connId}::${db}`;
        if ((useWorkbenchStore.getState().schemasByDb[key] ?? []).length === 0) {
          await loadSchemas(connId, db);
        }
      }
    },
    [connectedIds, connectAction, loadDatabases, loadSchemas],
  );

  // Auto-populate defaults when source connection changes
  const attemptedDbLoads = useRef<Set<string>>(new Set());
  const attemptedSchemaLoads = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!srcConnId) return;
    const c = sqlConnections.find((x) => x.id === srcConnId);
    if (!c) return;
    if (
      connectedIds[srcConnId] &&
      databasesByConn[srcConnId] === undefined &&
      !attemptedDbLoads.current.has(srcConnId)
    ) {
      attemptedDbLoads.current.add(srcConnId);
      void loadDatabases(srcConnId);
    }
    if (!srcDb) {
      const fallback =
        c.db_type === "sqlite"
          ? "main"
          : (c.database_name ?? databasesByConn[srcConnId]?.[0] ?? "");
      if (fallback) setSrcDb(fallback);
    }
    if (c.db_type === "postgres" && srcDb && connectedIds[srcConnId]) {
      const key = `${srcConnId}::${srcDb}`;
      if (schemasByDb[key] === undefined && !attemptedSchemaLoads.current.has(key)) {
        attemptedSchemaLoads.current.add(key);
        void loadSchemas(srcConnId, srcDb);
      }
      if (!srcSchema) setSrcSchema("public");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [srcConnId, srcDb, connectedIds, databasesByConn, schemasByDb]);

  // Auto-populate defaults when target connection changes
  useEffect(() => {
    if (!tgtConnId) return;
    const c = sqlConnections.find((x) => x.id === tgtConnId);
    if (!c) return;
    if (
      connectedIds[tgtConnId] &&
      databasesByConn[tgtConnId] === undefined &&
      !attemptedDbLoads.current.has(tgtConnId)
    ) {
      attemptedDbLoads.current.add(tgtConnId);
      void loadDatabases(tgtConnId);
    }
    if (!tgtDb) {
      const fallback =
        c.db_type === "sqlite"
          ? "main"
          : (c.database_name ?? databasesByConn[tgtConnId]?.[0] ?? "");
      if (fallback) setTgtDb(fallback);
    }
    if (c.db_type === "postgres" && tgtDb && connectedIds[tgtConnId]) {
      const key = `${tgtConnId}::${tgtDb}`;
      if (schemasByDb[key] === undefined && !attemptedSchemaLoads.current.has(key)) {
        attemptedSchemaLoads.current.add(key);
        void loadSchemas(tgtConnId, tgtDb);
      }
      if (!tgtSchema) setTgtSchema("public");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tgtConnId, tgtDb, connectedIds, databasesByConn, schemasByDb]);

  const handleSwap = () => {
    setSrcConnId(tgtConnId);
    setSrcDb(tgtDb);
    setSrcSchema(tgtSchema);
    setTgtConnId(srcConnId);
    setTgtDb(srcDb);
    setTgtSchema(srcSchema);
    setResult(null);
    setApplyNotice(null);
  };

  const buildEndpoints = (): { source: SchemaEndpoint; target: SchemaEndpoint } | null => {
    if (!srcConnId || !tgtConnId || !srcDb || !tgtDb) return null;
    return {
      source: {
        connection_id: srcConnId,
        database: srcDb,
        schema: srcConn?.db_type === "postgres" ? srcSchema || "public" : null,
      },
      target: {
        connection_id: tgtConnId,
        database: tgtDb,
        schema: tgtConn?.db_type === "postgres" ? tgtSchema || "public" : null,
      },
    };
  };

  const runCompare = async (preserveNotice = false) => {
    const eps = buildEndpoints();
    if (!eps) {
      setError(t("diff.selectBothHint"));
      return;
    }
    setComparing(true);
    setError(null);
    if (!preserveNotice) {
      setApplyNotice(null);
    }
    try {
      await ensureLoaded(srcConnId, srcDb, srcConn?.db_type === "postgres");
      await ensureLoaded(tgtConnId, tgtDb, tgtConn?.db_type === "postgres");
      const res = await compareSchemas(eps.source, eps.target, options);
      setResult(res);
      const nextSel: Record<string, boolean> = {};
      for (const item of res.items) {
        nextSel[item.id] = true;
      }
      setSelectedIds(nextSel);
    } catch (err) {
      setError(formatIpcError(err));
      setResult(null);
    } finally {
      setComparing(false);
    }
  };

  const filteredItems = useMemo<SchemaDiffItem[]>(() => {
    if (!result) return [];
    const q = filter.trim().toLowerCase();
    if (!q) return result.items;
    return result.items.filter(
      (i) =>
        i.name.toLowerCase().includes(q) ||
        i.action.toLowerCase().includes(q) ||
        i.kind.toLowerCase().includes(q),
    );
  }, [result, filter]);

  const selectedStatements = useMemo(() => {
    if (!result) return [];
    const out: string[] = [];
    for (const item of result.items) {
      if (selectedIds[item.id]) {
        out.push(...item.statements);
      }
    }
    return out;
  }, [result, selectedIds]);

  const previewSql = useMemo(() => {
    if (!result) return "";
    const blocks: string[] = [];
    for (const item of result.items) {
      if (!selectedIds[item.id]) continue;
      blocks.push(
        `-- [${item.action.toUpperCase()} ${item.kind.toUpperCase()}] ${item.name}\n${item.statements.join("\n")}`,
      );
    }
    return blocks.join("\n\n");
  }, [result, selectedIds]);

  const handleCopy = async () => {
    if (!previewSql) return;
    await copyTextSafe(previewSql);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  };

  const handleOpenInQuery = () => {
    if (!previewSql || !tgtConnId) return;
    openQueryTab({
      connectionId: tgtConnId,
      database: tgtDb,
      schema: tgtConn?.db_type === "postgres" ? tgtSchema || "public" : undefined,
      initialSql: previewSql,
      titleOverride: t("diff.migrationTitle"),
    });
  };

  const handleApply = async (confirmDestructive = false) => {
    const eps = buildEndpoints();
    if (!eps || selectedStatements.length === 0) return;
    setApplying(true);
    setError(null);
    setApplyNotice(null);
    try {
      const res = await applySchemaDiff(eps.target, selectedStatements, confirmDestructive);
      setApplyNotice(
        t("diff.appliedNotice", { count: res.executed_statements, ms: res.duration_ms }),
      );
      await loadDatabaseObjects(
        eps.target.connection_id,
        eps.target.database,
        eps.target.schema ?? undefined,
      );
      await runCompare(true);
    } catch (err) {
      const msg = formatIpcError(err);
      if (msg.startsWith("DESTRUCTIVE_SCHEMA_DIFF:")) {
        const count = Number.parseInt(msg.split(":")[1] ?? "1", 10) || 1;
        setConfirmDestructiveCount(count);
      } else {
        setError(msg);
      }
    } finally {
      setApplying(false);
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  const targetReadOnly = Boolean(tgtConn?.read_only);
  const selectedCount = result ? result.items.filter((i) => selectedIds[i.id]).length : 0;

  return (
    <div className="flex h-full min-h-0 flex-col select-text">
      {/* Top configuration bar */}
      <div
        className="shrink-0 space-y-2.5 border-b p-3 text-xs"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
      >
        <div className="flex flex-wrap items-end gap-2">
          {/* Source */}
          <div className="min-w-60 flex-1 space-y-1">
            <div className="text-[11px] font-medium" style={{ color: "var(--text-secondary)" }}>
              {t("diff.sourceLabel")}
            </div>
            <div className="flex items-center gap-1.5">
              <select
                value={srcConnId}
                onChange={(e) => {
                  const id = e.target.value;
                  setSrcConnId(id);
                  setSrcDb("");
                  setSrcSchema("");
                  setResult(null);
                  if (id && !connectedIds[id]) {
                    void connectAction(id);
                  }
                }}
                className="min-w-0 flex-1 rounded border px-2 py-1.5 outline-none"
                style={inputStyle}
              >
                {sqlConnections.length === 0 && <option value="">—</option>}
                {sqlConnections.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name} ({c.db_type})
                  </option>
                ))}
              </select>
              <select
                value={srcDb}
                onChange={(e) => {
                  setSrcDb(e.target.value);
                  setSrcSchema(srcConn?.db_type === "postgres" ? "public" : "");
                  setResult(null);
                }}
                className="w-36 rounded border px-2 py-1.5 font-mono outline-none"
                style={inputStyle}
              >
                {srcDbs.length === 0 && srcDb && <option value={srcDb}>{srcDb}</option>}
                {srcDbs.length === 0 && !srcDb && <option value="">{t("diff.database")}</option>}
                {srcDbs.map((db) => (
                  <option key={db} value={db}>
                    {db}
                  </option>
                ))}
              </select>
              {srcConn?.db_type === "postgres" && (
                <select
                  value={srcSchema}
                  onChange={(e) => {
                    setSrcSchema(e.target.value);
                    setResult(null);
                  }}
                  className="w-32 rounded border px-2 py-1.5 font-mono outline-none"
                  style={inputStyle}
                >
                  {srcSchemas.length === 0 && (
                    <option value={srcSchema || "public"}>{srcSchema || "public"}</option>
                  )}
                  {srcSchemas.map((s) => (
                    <option key={s} value={s}>
                      {s}
                    </option>
                  ))}
                </select>
              )}
            </div>
          </div>

          <button
            type="button"
            onClick={handleSwap}
            title={t("diff.swap")}
            className="flex h-[30px] w-8 shrink-0 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
            style={{ borderColor: "var(--border-strong)", color: "var(--text-secondary)" }}
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
          </button>

          {/* Target */}
          <div className="min-w-60 flex-1 space-y-1">
            <div className="flex items-center gap-1.5 text-[11px] font-medium" style={{ color: "var(--text-secondary)" }}>
              <span>{t("diff.targetLabel")}</span>
              {targetReadOnly && (
                <span
                  className="rounded px-1 text-[10px]"
                  style={{ backgroundColor: "rgba(245,158,11,0.16)", color: "var(--warning)" }}
                >
                  {t("sidebar.readOnlyBadge")}
                </span>
              )}
            </div>
            <div className="flex items-center gap-1.5">
              <select
                value={tgtConnId}
                onChange={(e) => {
                  const id = e.target.value;
                  setTgtConnId(id);
                  setTgtDb("");
                  setTgtSchema("");
                  setResult(null);
                  if (id && !connectedIds[id]) {
                    void connectAction(id);
                  }
                }}
                className="min-w-0 flex-1 rounded border px-2 py-1.5 outline-none"
                style={inputStyle}
              >
                {sqlConnections.length === 0 && <option value="">—</option>}
                {sqlConnections.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name} ({c.db_type})
                  </option>
                ))}
              </select>
              <select
                value={tgtDb}
                onChange={(e) => {
                  setTgtDb(e.target.value);
                  setTgtSchema(tgtConn?.db_type === "postgres" ? "public" : "");
                  setResult(null);
                }}
                className="w-36 rounded border px-2 py-1.5 font-mono outline-none"
                style={inputStyle}
              >
                {tgtDbs.length === 0 && tgtDb && <option value={tgtDb}>{tgtDb}</option>}
                {tgtDbs.length === 0 && !tgtDb && <option value="">{t("diff.database")}</option>}
                {tgtDbs.map((db) => (
                  <option key={db} value={db}>
                    {db}
                  </option>
                ))}
              </select>
              {tgtConn?.db_type === "postgres" && (
                <select
                  value={tgtSchema}
                  onChange={(e) => {
                    setTgtSchema(e.target.value);
                    setResult(null);
                  }}
                  className="w-32 rounded border px-2 py-1.5 font-mono outline-none"
                  style={inputStyle}
                >
                  {tgtSchemas.length === 0 && (
                    <option value={tgtSchema || "public"}>{tgtSchema || "public"}</option>
                  )}
                  {tgtSchemas.map((s) => (
                    <option key={s} value={s}>
                      {s}
                    </option>
                  ))}
                </select>
              )}
            </div>
          </div>

          <button
            type="button"
            disabled={comparing || !srcConnId || !tgtConnId || !srcDb || !tgtDb}
            onClick={() => {
              void runCompare();
            }}
            className="flex h-[30px] shrink-0 cursor-pointer items-center gap-1.5 rounded px-3.5 text-xs font-medium disabled:opacity-45"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            {comparing ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <GitCompareArrows className="h-3.5 w-3.5" />
            )}
            {t("diff.compare")}
          </button>
        </div>

        {/* Options row */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-4 text-[11px]" style={{ color: "var(--text-secondary)" }}>
            {(
              [
                ["include_drops", t("diff.optIncludeDrops")],
                ["include_views", t("diff.optIncludeViews")],
                ["ignore_comments", t("diff.optIgnoreComments")],
                ["ignore_table_options", t("diff.optIgnoreOptions")],
              ] as const
            ).map(([key, label]) => (
              <label key={key} className="flex cursor-pointer items-center gap-1.5">
                <input
                  type="checkbox"
                  checked={options[key]}
                  onChange={(e) => setOptions((prev) => ({ ...prev, [key]: e.target.checked }))}
                />
                <span>{label}</span>
              </label>
            ))}
          </div>

          {result && (
            <div className="font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
              {t("diff.summary", {
                diffs: result.items.length,
                tables: result.identical_tables,
                views: result.identical_views,
                ms: result.duration_ms,
              })}
            </div>
          )}
        </div>
      </div>

      {error && (
        <div
          className="mx-3 mt-2 rounded border px-3 py-1.5 text-xs break-all"
          style={{
            borderColor: "var(--danger)",
            backgroundColor: "rgba(239,68,68,0.1)",
            color: "var(--danger)",
          }}
        >
          {error}
        </div>
      )}

      {applyNotice && (
        <div
          className="mx-3 mt-2 rounded border px-3 py-1.5 text-xs"
          style={{
            borderColor: "var(--success)",
            backgroundColor: "rgba(34,197,94,0.1)",
            color: "var(--success)",
          }}
        >
          {applyNotice}
        </div>
      )}

      {/* Main split pane */}
      {!result ? (
        <div
          className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          <GitCompareArrows className="h-8 w-8 opacity-35" />
          <p>{t("diff.emptyPrompt")}</p>
        </div>
      ) : result.items.length === 0 ? (
        <div
          className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs"
          style={{ color: "var(--success)" }}
        >
          <Check className="h-8 w-8" />
          <p>{t("diff.noDiffs")}</p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left diff list */}
          <div
            className="flex w-96 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
          >
            <div className="flex items-center gap-1.5 border-b p-2 text-xs" style={{ borderColor: "var(--border-subtle)" }}>
              <div
                className="flex min-w-0 flex-1 items-center gap-1.5 rounded border px-2 py-1"
                style={inputStyle}
              >
                <Search className="h-3.5 w-3.5 shrink-0 opacity-60" />
                <input
                  type="text"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  placeholder={t("diff.filterPlaceholder")}
                  className="w-full bg-transparent text-xs outline-none"
                />
              </div>
              <button
                type="button"
                onClick={() => {
                  const all: Record<string, boolean> = {};
                  for (const item of result.items) all[item.id] = true;
                  setSelectedIds(all);
                }}
                className="cursor-pointer rounded border px-2 py-1 text-[11px] hover:bg-white/5"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                {t("diff.selectAll")}
              </button>
              <button
                type="button"
                onClick={() => setSelectedIds({})}
                className="cursor-pointer rounded border px-2 py-1 text-[11px] hover:bg-white/5"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                {t("diff.clearSelection")}
              </button>
            </div>

            <div className="flex-1 space-y-1 overflow-y-auto p-2">
              {filteredItems.map((item) => {
                const badge = actionBadgeStyle(item.action);
                const checked = Boolean(selectedIds[item.id]);
                return (
                  <label
                    key={item.id}
                    className="block cursor-pointer rounded-md border p-2 text-xs transition-colors hover:bg-white/5"
                    style={{
                      borderColor: checked ? "var(--accent)" : "var(--border-subtle)",
                      backgroundColor: checked ? "var(--accent-soft)" : "var(--bg-canvas)",
                    }}
                  >
                    <div className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={(e) =>
                          setSelectedIds((prev) => ({ ...prev, [item.id]: e.target.checked }))
                        }
                      />
                      <span
                        className="shrink-0 rounded px-1.5 py-0.5 text-[9px] font-semibold"
                        style={{ backgroundColor: badge.bg, color: badge.color }}
                      >
                        {badge.label}
                      </span>
                      <span className="truncate font-mono font-medium">{item.name}</span>
                      <span
                        className="ml-auto shrink-0 rounded px-1 text-[9px] uppercase"
                        style={{
                          backgroundColor: "var(--bg-elevated)",
                          color: "var(--text-muted)",
                        }}
                      >
                        {item.kind}
                      </span>
                      {item.destructive && (
                        <AlertTriangle
                          className="h-3.5 w-3.5 shrink-0"
                          style={{ color: "var(--danger)" }}
                        />
                      )}
                    </div>
                    {item.changes.length > 0 && (
                      <ul
                        className="mt-1.5 space-y-0.5 pl-6 font-mono text-[10px]"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        {item.changes.map((c, idx) => (
                          <li key={idx} className="truncate" title={c}>
                            {c}
                          </li>
                        ))}
                      </ul>
                    )}
                  </label>
                );
              })}
            </div>
          </div>

          {/* Right SQL preview */}
          <div className="flex min-w-0 flex-1 flex-col">
            <div
              className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-2 text-xs"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <span className="font-medium">
                {t("diff.previewTitle", { count: selectedCount })}
              </span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={!previewSql}
                  onClick={() => {
                    void handleCopy();
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                >
                  {copied ? <Check className="h-3.5 w-3.5 text-emerald-400" /> : <Copy className="h-3.5 w-3.5" />}
                  {copied ? t("diff.copied") : t("diff.copySql")}
                </button>
                <button
                  type="button"
                  disabled={!previewSql}
                  onClick={() =>
                    useWorkbenchStore.getState().openAiAssistantModal({
                      task: "review_migration",
                      connectionId: tgtConnId || undefined,
                      database: tgtDb || undefined,
                      schema: tgtConn?.db_type === "postgres" ? tgtSchema || "public" : undefined,
                      dbType: tgtConn?.db_type,
                      sql: previewSql,
                    })
                  }
                  className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--accent)", backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                >
                  <Bot className="h-3.5 w-3.5" />
                  {t("diff.aiReview")}
                </button>
                <button
                  type="button"
                  disabled={!previewSql}
                  onClick={handleOpenInQuery}
                  className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                >
                  <Code2 className="h-3.5 w-3.5" />
                  {t("diff.openInQuery")}
                </button>
                <button
                  type="button"
                  disabled={applying || targetReadOnly || selectedStatements.length === 0}
                  onClick={() => {
                    void handleApply(false);
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded px-3 py-1 font-medium disabled:opacity-40"
                  style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                >
                  {applying ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Play className="h-3.5 w-3.5" />
                  )}
                  {t("diff.applyTarget")}
                </button>
              </div>
            </div>
            <div className="flex-1 overflow-auto p-4" style={{ backgroundColor: "var(--bg-canvas)" }}>
              {previewSql ? (
                <pre className="font-mono text-xs leading-relaxed whitespace-pre-wrap break-words">
                  {previewSql}
                </pre>
              ) : (
                <div className="py-12 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                  {t("diff.noneSelected")}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {confirmDestructiveCount !== null && (
        <ActionDialog
          title={t("diff.destructiveTitle")}
          description={t("diff.destructiveDesc", { count: confirmDestructiveCount })}
          danger
          onCancel={() => setConfirmDestructiveCount(null)}
          onConfirm={async () => {
            setConfirmDestructiveCount(null);
            await handleApply(true);
          }}
        />
      )}
    </div>
  );
}
