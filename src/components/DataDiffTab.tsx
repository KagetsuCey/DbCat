import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { copyTextSafe } from "@/lib/format";
import {
  AlertTriangle,
  ArrowLeftRight,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  KeyRound,
  Loader2,
  Play,
  Repeat2,
  Search,
  Square,
} from "lucide-react";
import { ActionDialog } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import {
  type CellValue,
  type DataDiffOptions,
  type DataDiffResult,
  type DataDiffRow,
  type DataEndpoint,
  type DataRowDiffKind,
  type TableKeySuggestion,
  applyDataSync,
  cancelTransfer,
  compareTableData,
  formatIpcError,
  inspectTableKeys,
  onTransferProgress,
  previewDataSyncSql,
} from "@/lib/ipc";
import {
  type DataDiffTab as DataDiffTabState,
  dbCacheKey,
  useWorkbenchStore,
} from "@/store/workbench";

const MAX_PREVIEW_MUTATIONS = 500;
const MAX_DISPLAY_COLS = 8;

function formatCell(cell: CellValue | undefined): string {
  if (!cell || cell.type === "null") return "NULL";
  if (cell.type === "bool") return cell.value ? "true" : "false";
  if (cell.type === "float") return String(cell.value);
  return cell.value;
}

function rowBadgeStyle(kind: DataRowDiffKind): { bg: string; color: string; label: string } {
  switch (kind) {
    case "insert":
      return { bg: "rgba(34,197,94,0.16)", color: "#4ade80", label: "INSERT" };
    case "update":
      return { bg: "rgba(245,158,11,0.16)", color: "#fbbf24", label: "UPDATE" };
    case "delete":
      return { bg: "rgba(239,68,68,0.16)", color: "#f87171", label: "DELETE" };
  }
}

export function DataDiffTab({ tab }: { tab: DataDiffTabState }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const objectsByDb = useWorkbenchStore((s) => s.objectsByDb);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const loadDatabaseObjects = useWorkbenchStore((s) => s.loadDatabaseObjects);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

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
  const [srcTable, setSrcTable] = useState(tab.initialSource?.table ?? "");

  const [tgtConnId, setTgtConnId] = useState(
    tab.initialSource?.connectionId ?? sqlConnections[1]?.id ?? sqlConnections[0]?.id ?? "",
  );
  const [tgtDb, setTgtDb] = useState("");
  const [tgtSchema, setTgtSchema] = useState("");
  const [tgtTable, setTgtTable] = useState(tab.initialSource?.table ?? "");

  const [options, setOptions] = useState<DataDiffOptions>({
    key_columns: [],
    ignore_columns: [],
    include_inserts: true,
    include_updates: true,
    include_deletes: true,
    ignore_whitespace: false,
    max_rows_per_side: 10_000,
    max_diff_rows: 2_000,
  });

  const [keysPanelOpen, setKeysPanelOpen] = useState(false);
  const [keySuggestion, setKeySuggestion] = useState<TableKeySuggestion | null>(null);
  const [loadingKeys, setLoadingKeys] = useState(false);

  const [comparing, setComparing] = useState(false);
  const [compareProgress, setCompareProgress] = useState<string | null>(null);
  const activeTaskIdRef = useRef<string | null>(null);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [applyNotice, setApplyNotice] = useState<string | null>(null);
  const [result, setResult] = useState<DataDiffResult | null>(null);
  const [comparedTarget, setComparedTarget] = useState<DataEndpoint | null>(null);
  const [selectedIds, setSelectedIds] = useState<Record<string, boolean>>({});
  const [kindFilter, setKindFilter] = useState<"all" | DataRowDiffKind>("all");
  const [search, setSearch] = useState("");
  const [activeRowId, setActiveRowId] = useState<string | null>(null);
  const [previewSqlLines, setPreviewSqlLines] = useState<string[]>([]);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [confirmDeleteCount, setConfirmDeleteCount] = useState<number | null>(null);

  const srcConn = sqlConnections.find((c) => c.id === srcConnId);
  const tgtConn = sqlConnections.find((c) => c.id === tgtConnId);
  const srcDbs = srcConnId ? (databasesByConn[srcConnId] ?? []) : [];
  const tgtDbs = tgtConnId ? (databasesByConn[tgtConnId] ?? []) : [];
  const srcSchemas =
    srcConn?.db_type === "postgres" && srcDb
      ? (schemasByDb[dbCacheKey(srcConnId, srcDb)] ?? [])
      : [];
  const tgtSchemas =
    tgtConn?.db_type === "postgres" && tgtDb
      ? (schemasByDb[dbCacheKey(tgtConnId, tgtDb)] ?? [])
      : [];
  const srcEffSchema = srcConn?.db_type === "postgres" ? srcSchema || "public" : undefined;
  const tgtEffSchema = tgtConn?.db_type === "postgres" ? tgtSchema || "public" : undefined;
  const srcTables =
    srcConnId && srcDb
      ? (objectsByDb[dbCacheKey(srcConnId, srcDb, srcEffSchema)]?.tables ?? [])
      : [];
  const tgtTables =
    tgtConnId && tgtDb
      ? (objectsByDb[dbCacheKey(tgtConnId, tgtDb, tgtEffSchema)]?.tables ?? [])
      : [];

  const ensureEndpointLoaded = useCallback(
    async (connId: string, db: string, isPg: boolean, schema?: string) => {
      if (!connId) return;
      if (!useWorkbenchStore.getState().connectedIds[connId]) {
        const ok = await connectAction(connId);
        if (!ok) return;
      }
      if ((useWorkbenchStore.getState().databasesByConn[connId] ?? []).length === 0) {
        await loadDatabases(connId);
      }
      if (isPg && db) {
        const sKey = dbCacheKey(connId, db);
        if ((useWorkbenchStore.getState().schemasByDb[sKey] ?? []).length === 0) {
          await loadSchemas(connId, db);
        }
      }
      if (db) {
        const oKey = dbCacheKey(connId, db, isPg ? schema || "public" : undefined);
        if (!useWorkbenchStore.getState().objectsByDb[oKey]) {
          await loadDatabaseObjects(connId, db, isPg ? schema || "public" : undefined);
        }
      }
    },
    [connectAction, loadDatabases, loadSchemas, loadDatabaseObjects],
  );

  // Auto-populate source defaults & objects
  const attemptedDbLoads = useRef<Set<string>>(new Set());
  const attemptedSchemaLoads = useRef<Set<string>>(new Set());
  const attemptedObjLoads = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!srcConnId) return;
    const c = sqlConnections.find((x) => x.id === srcConnId);
    if (!c) return;
    const isPg = c.db_type === "postgres";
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
    if (isPg && srcDb && connectedIds[srcConnId]) {
      const sKey = dbCacheKey(srcConnId, srcDb);
      if (schemasByDb[sKey] === undefined && !attemptedSchemaLoads.current.has(sKey)) {
        attemptedSchemaLoads.current.add(sKey);
        void loadSchemas(srcConnId, srcDb);
      }
      if (!srcSchema) setSrcSchema("public");
    }
    if (srcDb && connectedIds[srcConnId]) {
      const oKey = dbCacheKey(srcConnId, srcDb, isPg ? srcSchema || "public" : undefined);
      if (!objectsByDb[oKey] && !attemptedObjLoads.current.has(oKey)) {
        attemptedObjLoads.current.add(oKey);
        void loadDatabaseObjects(srcConnId, srcDb, isPg ? srcSchema || "public" : undefined);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [srcConnId, srcDb, srcSchema, connectedIds, databasesByConn, schemasByDb]);

  // Auto-populate target defaults & objects
  useEffect(() => {
    if (!tgtConnId) return;
    const c = sqlConnections.find((x) => x.id === tgtConnId);
    if (!c) return;
    const isPg = c.db_type === "postgres";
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
    if (isPg && tgtDb && connectedIds[tgtConnId]) {
      const sKey = dbCacheKey(tgtConnId, tgtDb);
      if (schemasByDb[sKey] === undefined && !attemptedSchemaLoads.current.has(sKey)) {
        attemptedSchemaLoads.current.add(sKey);
        void loadSchemas(tgtConnId, tgtDb);
      }
      if (!tgtSchema) setTgtSchema("public");
    }
    if (tgtDb && connectedIds[tgtConnId]) {
      const oKey = dbCacheKey(tgtConnId, tgtDb, isPg ? tgtSchema || "public" : undefined);
      if (!objectsByDb[oKey] && !attemptedObjLoads.current.has(oKey)) {
        attemptedObjLoads.current.add(oKey);
        void loadDatabaseObjects(tgtConnId, tgtDb, isPg ? tgtSchema || "public" : undefined);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tgtConnId, tgtDb, tgtSchema, connectedIds, databasesByConn, schemasByDb]);

  // Auto-match same table name on target if target table is empty or not in list
  useEffect(() => {
    if (srcTable && !tgtTable && tgtTables.some((tbl) => tbl.name === srcTable)) {
      setTgtTable(srcTable);
    }
  }, [srcTable, tgtTable, tgtTables]);

  // Inspect keys whenever target table changes
  useEffect(() => {
    if (!tgtConnId || !tgtDb || !tgtTable || !connectedIds[tgtConnId]) {
      setKeySuggestion(null);
      return;
    }
    let cancelled = false;
    setLoadingKeys(true);
    inspectTableKeys(tgtConnId, tgtDb, tgtTable, tgtEffSchema ?? null)
      .then((res) => {
        if (cancelled) return;
        setKeySuggestion(res);
      })
      .catch(() => {
        if (!cancelled) setKeySuggestion(null);
      })
      .finally(() => {
        if (!cancelled) setLoadingKeys(false);
      });
    return () => {
      cancelled = true;
    };
  }, [tgtConnId, tgtDb, tgtTable, tgtEffSchema, connectedIds]);

  // Cancel any in-flight comparison when tab unmounts
  useEffect(() => {
    return () => {
      if (activeTaskIdRef.current) {
        void cancelTransfer(activeTaskIdRef.current);
      }
    };
  }, []);

  const clearResult = () => {
    setResult(null);
    setComparedTarget(null);
    setPreviewSqlLines([]);
  };

  const handleSwap = () => {
    setSrcConnId(tgtConnId);
    setSrcDb(tgtDb);
    setSrcSchema(tgtSchema);
    setSrcTable(tgtTable);
    setTgtConnId(srcConnId);
    setTgtDb(srcDb);
    setTgtSchema(srcSchema);
    setTgtTable(srcTable);
    clearResult();
    setApplyNotice(null);
  };

  const buildEndpoints = useCallback((): { source: DataEndpoint; target: DataEndpoint } | null => {
    if (!srcConnId || !tgtConnId || !srcDb || !tgtDb || !srcTable || !tgtTable) return null;
    return {
      source: {
        connection_id: srcConnId,
        database: srcDb,
        schema: srcConn?.db_type === "postgres" ? srcSchema || "public" : null,
        table: srcTable,
      },
      target: {
        connection_id: tgtConnId,
        database: tgtDb,
        schema: tgtConn?.db_type === "postgres" ? tgtSchema || "public" : null,
        table: tgtTable,
      },
    };
  }, [srcConnId, tgtConnId, srcDb, tgtDb, srcSchema, tgtSchema, srcTable, tgtTable, srcConn, tgtConn]);

  const runCompare = async (preserveNotice = false) => {
    const eps = buildEndpoints();
    if (!eps) {
      setError(t("dataDiff.selectBothHint"));
      return;
    }
    const taskId = `ddiff-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    activeTaskIdRef.current = taskId;
    setComparing(true);
    setCompareProgress(null);
    setError(null);
    if (!preserveNotice) setApplyNotice(null);

    let unlisten: (() => void) | null = null;
    try {
      unlisten = await onTransferProgress((p) => {
        if (p.task_id !== taskId) return;
        if (!p.done && p.current_item) {
          setCompareProgress(`${p.current_item} (${p.processed_rows})`);
        }
      });
      await ensureEndpointLoaded(
        srcConnId,
        srcDb,
        srcConn?.db_type === "postgres",
        srcSchema || "public",
      );
      await ensureEndpointLoaded(
        tgtConnId,
        tgtDb,
        tgtConn?.db_type === "postgres",
        tgtSchema || "public",
      );
      const res = await compareTableData(eps.source, eps.target, options, taskId);
      setResult(res);
      setComparedTarget(eps.target);
      const nextSel: Record<string, boolean> = {};
      for (const row of res.rows) {
        const unsafeDelete = res.source_truncated && row.kind === "delete";
        const unsafeInsert = res.target_truncated && row.kind === "insert";
        nextSel[row.id] = !unsafeDelete && !unsafeInsert;
      }
      setSelectedIds(nextSel);
      setActiveRowId(res.rows[0]?.id ?? null);
    } catch (err) {
      const msg = formatIpcError(err);
      if (msg.toLowerCase().includes("cancelled")) {
        setError(t("dataDiff.cancelledNotice"));
      } else {
        setError(msg);
        clearResult();
      }
    } finally {
      unlisten?.();
      activeTaskIdRef.current = null;
      setComparing(false);
      setCompareProgress(null);
    }
  };

  const handleCancelCompare = () => {
    if (activeTaskIdRef.current) {
      void cancelTransfer(activeTaskIdRef.current);
    }
  };

  const filteredRows = useMemo<DataDiffRow[]>(() => {
    if (!result) return [];
    const q = search.trim().toLowerCase();
    return result.rows.filter((row) => {
      if (kindFilter !== "all" && row.kind !== kindFilter) return false;
      if (!q) return true;
      if (row.key_display.toLowerCase().includes(q)) return true;
      const srcHit = row.source_values?.some((c) => formatCell(c).toLowerCase().includes(q));
      const tgtHit = row.target_values?.some((c) => formatCell(c).toLowerCase().includes(q));
      return Boolean(srcHit || tgtHit);
    });
  }, [result, kindFilter, search]);

  const selectedRows = useMemo<DataDiffRow[]>(() => {
    if (!result) return [];
    return result.rows.filter((r) => selectedIds[r.id]);
  }, [result, selectedIds]);

  const selectedMutations = useMemo(
    () => selectedRows.map((r) => r.mutation),
    [selectedRows],
  );

  // Debounced SQL preview for selected rows (capped at MAX_PREVIEW_MUTATIONS for snappy UI)
  useEffect(() => {
    if (!comparedTarget || selectedMutations.length === 0) {
      setPreviewSqlLines([]);
      setPreviewError(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      setPreviewLoading(true);
      setPreviewError(null);
      const slice = selectedMutations.slice(0, MAX_PREVIEW_MUTATIONS);
      previewDataSyncSql(comparedTarget, slice)
        .then((lines) => {
          if (!cancelled) setPreviewSqlLines(lines);
        })
        .catch((err) => {
          if (!cancelled) {
            setPreviewSqlLines([]);
            setPreviewError(formatIpcError(err));
          }
        })
        .finally(() => {
          if (!cancelled) setPreviewLoading(false);
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [comparedTarget, selectedMutations]);

  const previewSqlText = useMemo(() => previewSqlLines.join("\n"), [previewSqlLines]);

  const resolveFullSyncSql = async (): Promise<string> => {
    if (!comparedTarget || selectedMutations.length === 0) return "";
    if (selectedMutations.length <= MAX_PREVIEW_MUTATIONS) return previewSqlText;
    const fullLines = await previewDataSyncSql(comparedTarget, selectedMutations);
    return fullLines.join("\n");
  };

  const handleCopy = async () => {
    if (selectedMutations.length === 0) return;
    try {
      const fullSql = await resolveFullSyncSql();
      if (!fullSql) return;
      await copyTextSafe(fullSql);
      setCopied(true);
      pushToast("info", t("toast.copied", { text: `${selectedMutations.length} SQL` }), 2000);
      window.setTimeout(() => setCopied(false), 1600);
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleOpenInQuery = async () => {
    if (!comparedTarget || selectedMutations.length === 0) return;
    try {
      const fullSql = await resolveFullSyncSql();
      if (!fullSql) return;
      openQueryTab({
        connectionId: comparedTarget.connection_id,
        database: comparedTarget.database,
        schema: comparedTarget.schema ?? undefined,
        initialSql: `${fullSql}\n`,
        titleOverride: t("dataDiff.syncSqlTitle"),
      });
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleApply = async (confirmDestructive = false) => {
    if (!comparedTarget || selectedMutations.length === 0) return;
    setApplying(true);
    setError(null);
    setApplyNotice(null);
    try {
      const res = await applyDataSync(comparedTarget, selectedMutations, confirmDestructive);
      setApplyNotice(
        t("dataDiff.appliedNotice", {
          ins: res.inserted,
          upd: res.updated,
          del: res.deleted,
          ms: res.duration_ms,
        }),
      );
      pushToast(
        "success",
        t("dataDiff.appliedNotice", {
          ins: res.inserted,
          upd: res.updated,
          del: res.deleted,
          ms: res.duration_ms,
        }),
      );
      await runCompare(true);
    } catch (err) {
      const msg = formatIpcError(err);
      if (msg.startsWith("DESTRUCTIVE_DATA_SYNC:")) {
        const count = Number.parseInt(msg.split(":")[1] ?? "1", 10) || 1;
        setConfirmDeleteCount(count);
      } else {
        setError(msg);
      }
    } finally {
      setApplying(false);
    }
  };

  const toggleKeyCol = (col: string) => {
    setOptions((prev) => {
      const exists = prev.key_columns?.includes(col) ?? false;
      const cur = prev.key_columns ?? [];
      return {
        ...prev,
        key_columns: exists ? cur.filter((c) => c !== col) : [...cur, col],
      };
    });
  };

  const toggleIgnoreCol = (col: string) => {
    setOptions((prev) => {
      const exists = prev.ignore_columns?.includes(col) ?? false;
      const cur = prev.ignore_columns ?? [];
      return {
        ...prev,
        ignore_columns: exists ? cur.filter((c) => c !== col) : [...cur, col],
      };
    });
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  const targetReadOnly = Boolean(
    connections.find((c) => c.id === (comparedTarget?.connection_id ?? tgtConnId))?.read_only,
  );
  const activeRow = result?.rows.find((r) => r.id === activeRowId) ?? null;
  const visibleColumns = result ? result.compare_columns.slice(0, MAX_DISPLAY_COLS) : [];

  return (
    <div className="flex h-full min-h-0 flex-col select-text">
      {/* Top config bar */}
      <div
        className="shrink-0 space-y-2.5 border-b p-3 text-xs"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
      >
        <div className="flex flex-wrap items-end gap-2">
          {/* Source */}
          <div className="min-w-72 flex-1 space-y-1">
            <div className="text-[11px] font-medium" style={{ color: "var(--text-secondary)" }}>
              {t("diff.sourceLabel")}
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <select
                value={srcConnId}
                onChange={(e) => {
                  const id = e.target.value;
                  setSrcConnId(id);
                  setSrcDb("");
                  setSrcSchema("");
                  setSrcTable("");
                  clearResult();
                  if (id && !connectedIds[id]) void connectAction(id);
                }}
                className="min-w-36 flex-1 rounded border px-2 py-1.5 outline-none"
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
                  setSrcTable("");
                  clearResult();
                }}
                className="w-32 rounded border px-2 py-1.5 font-mono outline-none"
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
                    setSrcTable("");
                    setResult(null);
                  }}
                  className="w-28 rounded border px-2 py-1.5 font-mono outline-none"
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
              <select
                value={srcTable}
                onChange={(e) => {
                  setSrcTable(e.target.value);
                  clearResult();
                }}
                className="w-36 rounded border px-2 py-1.5 font-mono outline-none"
                style={inputStyle}
              >
                <option value="">{t("dataDiff.tablePlaceholder")}</option>
                {srcTable && !srcTables.some((tb) => tb.name === srcTable) && (
                  <option value={srcTable}>{srcTable}</option>
                )}
                {srcTables.map((tb) => (
                  <option key={tb.name} value={tb.name}>
                    {tb.name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <button
            type="button"
            onClick={handleSwap}
            title={t("diff.swap")}
            className="dbcat-icon-btn flex h-[30px] w-8 shrink-0 cursor-pointer items-center justify-center rounded border"
            style={{ borderColor: "var(--border-strong)", color: "var(--text-secondary)" }}
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
          </button>

          {/* Target */}
          <div className="min-w-72 flex-1 space-y-1">
            <div
              className="flex items-center gap-1.5 text-[11px] font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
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
            <div className="flex flex-wrap items-center gap-1.5">
              <select
                value={tgtConnId}
                onChange={(e) => {
                  const id = e.target.value;
                  setTgtConnId(id);
                  setTgtDb("");
                  setTgtSchema("");
                  setTgtTable("");
                  setOptions((prev) => ({ ...prev, key_columns: [], ignore_columns: [] }));
                  clearResult();
                  if (id && !connectedIds[id]) void connectAction(id);
                }}
                className="min-w-36 flex-1 rounded border px-2 py-1.5 outline-none"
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
                  setTgtTable("");
                  setOptions((prev) => ({ ...prev, key_columns: [], ignore_columns: [] }));
                  clearResult();
                }}
                className="w-32 rounded border px-2 py-1.5 font-mono outline-none"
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
                    setTgtTable("");
                    setOptions((prev) => ({ ...prev, key_columns: [], ignore_columns: [] }));
                    setResult(null);
                  }}
                  className="w-28 rounded border px-2 py-1.5 font-mono outline-none"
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
              <select
                value={tgtTable}
                onChange={(e) => {
                  setTgtTable(e.target.value);
                  setOptions((prev) => ({ ...prev, key_columns: [], ignore_columns: [] }));
                  clearResult();
                }}
                className="w-36 rounded border px-2 py-1.5 font-mono outline-none"
                style={inputStyle}
              >
                <option value="">{t("dataDiff.tablePlaceholder")}</option>
                {tgtTable && !tgtTables.some((tb) => tb.name === tgtTable) && (
                  <option value={tgtTable}>{tgtTable}</option>
                )}
                {tgtTables.map((tb) => (
                  <option key={tb.name} value={tb.name}>
                    {tb.name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {comparing ? (
            <button
              type="button"
              onClick={handleCancelCompare}
              className="flex h-[30px] shrink-0 cursor-pointer items-center gap-1.5 rounded px-3.5 text-xs font-medium"
              style={{ backgroundColor: "rgba(239,68,68,0.16)", color: "var(--danger)" }}
            >
              <Square className="h-3 w-3 fill-current" />
              {t("query.cancel")}
            </button>
          ) : (
            <button
              type="button"
              disabled={!srcConnId || !tgtConnId || !srcDb || !tgtDb || !srcTable || !tgtTable}
              onClick={() => {
                void runCompare();
              }}
              className="flex h-[30px] shrink-0 cursor-pointer items-center gap-1.5 rounded px-3.5 text-xs font-medium disabled:opacity-45"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              <Repeat2 className="h-3.5 w-3.5" />
              {t("diff.compare")}
            </button>
          )}
        </div>

        {/* Options row */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div
            className="flex flex-wrap items-center gap-3 text-[11px]"
            style={{ color: "var(--text-secondary)" }}
          >
            {(
              [
                ["include_inserts", t("dataDiff.optInserts")],
                ["include_updates", t("dataDiff.optUpdates")],
                ["include_deletes", t("dataDiff.optDeletes")],
                ["ignore_whitespace", t("dataDiff.optIgnoreWhitespace")],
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

            <label className="flex items-center gap-1.5">
              <span>{t("dataDiff.maxRowsLabel")}</span>
              <select
                value={options.max_rows_per_side}
                onChange={(e) =>
                  setOptions((prev) => ({
                    ...prev,
                    max_rows_per_side: Number(e.target.value),
                  }))
                }
                className="rounded border px-1.5 py-0.5 font-mono text-[11px] outline-none"
                style={inputStyle}
              >
                {[1000, 5000, 10000, 25000, 50000].map((lim) => (
                  <option key={lim} value={lim}>
                    {lim}
                  </option>
                ))}
              </select>
            </label>

            <button
              type="button"
              onClick={() => setKeysPanelOpen((v) => !v)}
              className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
              style={{
                borderColor:
                  keysPanelOpen ||
                  (options.key_columns?.length ?? 0) > 0 ||
                  (options.ignore_columns?.length ?? 0) > 0
                    ? "var(--accent)"
                    : "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            >
              {keysPanelOpen ? (
                <ChevronDown className="h-3 w-3" />
              ) : (
                <ChevronRight className="h-3 w-3" />
              )}
              <KeyRound className="h-3 w-3" />
              {t("dataDiff.keysAndColumns")}
            </button>
          </div>

          {comparing && compareProgress ? (
            <div className="flex items-center gap-1.5 font-mono text-[11px]" style={{ color: "var(--accent)" }}>
              <Loader2 className="h-3 w-3 animate-spin" />
              <span>{compareProgress}</span>
            </div>
          ) : result ? (
            <div className="flex items-center gap-2 font-mono text-[11px]">
              <span style={{ color: "#4ade80" }}>+{result.insert_count}</span>
              <span style={{ color: "#fbbf24" }}>~{result.update_count}</span>
              <span style={{ color: "#f87171" }}>-{result.delete_count}</span>
              <span style={{ color: "var(--text-muted)" }}>
                ={result.identical_count} · {result.duration_ms}ms
              </span>
            </div>
          ) : null}
        </div>

        {/* Collapsible Keys & Columns panel */}
        {keysPanelOpen && (
          <div
            className="grid grid-cols-1 gap-3 rounded-lg border p-2.5 text-[11px] md:grid-cols-2"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
            }}
          >
            <div>
              <div className="mb-1.5 flex items-center justify-between">
                <span className="font-medium" style={{ color: "var(--text-secondary)" }}>
                  {t("dataDiff.keyColumnsLabel")}
                </span>
                {(options.key_columns?.length ?? 0) > 0 && (
                  <button
                    type="button"
                    onClick={() => setOptions((prev) => ({ ...prev, key_columns: [] }))}
                    className="cursor-pointer text-[10px] underline"
                    style={{ color: "var(--accent)" }}
                  >
                    {t("dataDiff.resetAuto")}
                  </button>
                )}
              </div>
              {loadingKeys ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin opacity-60" />
              ) : !keySuggestion ? (
                <span style={{ color: "var(--text-muted)" }}>{t("dataDiff.pickTargetFirst")}</span>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {keySuggestion.columns.map((col) => {
                    const isExplicit = options.key_columns?.includes(col) ?? false;
                    const isAutoPk =
                      (options.key_columns?.length ?? 0) === 0 &&
                      keySuggestion.primary_key.includes(col);
                    const active = isExplicit || isAutoPk;
                    return (
                      <button
                        key={col}
                        type="button"
                        onClick={() => toggleKeyCol(col)}
                        className="cursor-pointer rounded border px-2 py-0.5 font-mono transition-colors"
                        style={{
                          borderColor: active ? "var(--accent)" : "var(--border-subtle)",
                          backgroundColor: active ? "var(--accent-soft)" : "transparent",
                          color: active ? "var(--accent)" : "var(--text-secondary)",
                        }}
                      >
                        {col}
                        {keySuggestion.primary_key.includes(col) ? " (PK)" : ""}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            <div>
              <div className="mb-1.5 flex items-center justify-between">
                <span className="font-medium" style={{ color: "var(--text-secondary)" }}>
                  {t("dataDiff.ignoreColumnsLabel")}
                </span>
                {(options.ignore_columns?.length ?? 0) > 0 && (
                  <button
                    type="button"
                    onClick={() => setOptions((prev) => ({ ...prev, ignore_columns: [] }))}
                    className="cursor-pointer text-[10px] underline"
                    style={{ color: "var(--accent)" }}
                  >
                    {t("diff.clearSelection")}
                  </button>
                )}
              </div>
              {!keySuggestion ? (
                <span style={{ color: "var(--text-muted)" }}>{t("dataDiff.pickTargetFirst")}</span>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {keySuggestion.columns.map((col) => {
                    const active = options.ignore_columns?.includes(col) ?? false;
                    return (
                      <button
                        key={col}
                        type="button"
                        onClick={() => toggleIgnoreCol(col)}
                        className="cursor-pointer rounded border px-2 py-0.5 font-mono transition-colors"
                        style={{
                          borderColor: active ? "var(--warning)" : "var(--border-subtle)",
                          backgroundColor: active ? "rgba(245,158,11,0.14)" : "transparent",
                          color: active ? "var(--warning)" : "var(--text-secondary)",
                        }}
                      >
                        {col}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Notices & errors */}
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

      {result &&
        (result.source_truncated ||
          result.target_truncated ||
          result.diff_rows_truncated ||
          result.source_only_columns.length > 0 ||
          result.target_only_columns.length > 0) && (
          <div
            className="mx-3 mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 rounded border px-3 py-1.5 text-[11px]"
            style={{
              borderColor: "rgba(245,158,11,0.35)",
              backgroundColor: "rgba(245,158,11,0.08)",
              color: "var(--warning)",
            }}
          >
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
            {result.source_truncated && <span>{t("dataDiff.sourceTruncated", { n: result.source_row_count })}</span>}
            {result.target_truncated && <span>{t("dataDiff.targetTruncated", { n: result.target_row_count })}</span>}
            {result.diff_rows_truncated && <span>{t("dataDiff.diffTruncated", { n: result.rows.length })}</span>}
            {result.source_only_columns.length > 0 && (
              <span>
                {t("dataDiff.sourceOnlyCols", { cols: result.source_only_columns.join(", ") })}
              </span>
            )}
            {result.target_only_columns.length > 0 && (
              <span>
                {t("dataDiff.targetOnlyCols", { cols: result.target_only_columns.join(", ") })}
              </span>
            )}
            {(result.source_truncated || result.target_truncated) && (
              <span className="w-full font-medium">{t("dataDiff.truncatedSafetyHint")}</span>
            )}
          </div>
        )}

      {/* Main split pane */}
      {!result ? (
        <div
          className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          <Repeat2 className="h-8 w-8 opacity-35" />
          <p>{t("dataDiff.emptyPrompt")}</p>
        </div>
      ) : result.rows.length === 0 ? (
        <div
          className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs"
          style={{ color: "var(--success)" }}
        >
          <Check className="h-8 w-8" />
          <p>{t("dataDiff.noDiffs", { count: result.identical_count })}</p>
        </div>
      ) : (
        <div className="mt-2 flex min-h-0 flex-1 overflow-hidden border-t" style={{ borderColor: "var(--border-subtle)" }}>
          {/* Left diff rows table */}
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
            {/* Filter toolbar */}
            <div
              className="flex shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2 text-xs"
              style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
            >
              <div className="flex items-center gap-1">
                {(
                  [
                    ["all", t("dataDiff.filterAll"), result.rows.length],
                    ["insert", "INSERT", result.insert_count],
                    ["update", "UPDATE", result.update_count],
                    ["delete", "DELETE", result.delete_count],
                  ] as const
                ).map(([k, label, count]) => {
                  const active = kindFilter === k;
                  return (
                    <button
                      key={k}
                      type="button"
                      onClick={() => setKindFilter(k)}
                      className="cursor-pointer rounded px-2 py-0.5 text-[11px] font-medium"
                      style={{
                        backgroundColor: active ? "var(--accent-soft)" : "var(--bg-elevated)",
                        color: active ? "var(--accent)" : "var(--text-secondary)",
                      }}
                    >
                      {label} ({count})
                    </button>
                  );
                })}
              </div>

              <div
                className="flex min-w-36 flex-1 items-center gap-1.5 rounded border px-2 py-1"
                style={inputStyle}
              >
                <Search className="h-3.5 w-3.5 shrink-0 opacity-60" />
                <input
                  type="text"
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  placeholder={t("dataDiff.searchPlaceholder")}
                  className="w-full bg-transparent text-xs outline-none"
                />
              </div>

              <button
                type="button"
                onClick={() => {
                  const all: Record<string, boolean> = {};
                  for (const row of result.rows) all[row.id] = true;
                  setSelectedIds(all);
                }}
                className="dbcat-icon-btn cursor-pointer rounded border px-2 py-1 text-[11px]"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                {t("diff.selectAll")}
              </button>
              <button
                type="button"
                onClick={() => setSelectedIds({})}
                className="dbcat-icon-btn cursor-pointer rounded border px-2 py-1 text-[11px]"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                {t("diff.clearSelection")}
              </button>
            </div>

            {/* Table */}
            <div className="min-h-0 flex-1 overflow-auto">
              <table className="w-full border-collapse text-left font-mono text-[11px]">
                <thead
                  className="sticky top-0 z-10 border-b"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    borderColor: "var(--border-subtle)",
                    color: "var(--text-secondary)",
                  }}
                >
                  <tr>
                    <th className="w-8 px-2 py-1.5" />
                    <th className="w-20 px-2 py-1.5 font-sans font-medium">{t("dataDiff.colAction")}</th>
                    <th className="min-w-28 px-2 py-1.5 font-sans font-medium">{t("dataDiff.colKey")}</th>
                    {visibleColumns.map((col) => (
                      <th key={col} className="max-w-44 truncate px-2 py-1.5 font-medium">
                        {col}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {filteredRows.map((row) => {
                    const badge = rowBadgeStyle(row.kind);
                    const checked = Boolean(selectedIds[row.id]);
                    const isActive = row.id === activeRowId;
                    return (
                      <tr
                        key={row.id}
                        onClick={() => setActiveRowId(row.id)}
                        className="dbcat-row-hover cursor-pointer border-b"
                        style={{
                          borderColor: "var(--border-subtle)",
                          backgroundColor: isActive ? "var(--accent-soft)" : undefined,
                        }}
                      >
                        <td
                          className="px-2 py-1.5"
                          onClick={(e) => e.stopPropagation()}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={(e) =>
                              setSelectedIds((prev) => ({
                                ...prev,
                                [row.id]: e.target.checked,
                              }))
                            }
                          />
                        </td>
                        <td className="px-2 py-1.5">
                          <span
                            className="rounded px-1.5 py-0.5 font-sans text-[9px] font-semibold"
                            style={{ backgroundColor: badge.bg, color: badge.color }}
                          >
                            {badge.label}
                          </span>
                        </td>
                        <td className="max-w-48 truncate px-2 py-1.5 font-semibold" style={{ color: "var(--text-primary)" }}>
                          {row.key_display}
                        </td>
                        {visibleColumns.map((col, idx) => {
                          const isChanged = row.changed_indices.includes(idx);
                          const srcCell = row.source_values?.[idx];
                          const tgtCell = row.target_values?.[idx];
                          if (row.kind === "update" && isChanged) {
                            return (
                              <td
                                key={col}
                                className="max-w-52 truncate px-2 py-1.5"
                                style={{ backgroundColor: "rgba(245,158,11,0.12)" }}
                                title={`${formatCell(tgtCell)} → ${formatCell(srcCell)}`}
                              >
                                <span className="line-through opacity-60" style={{ color: "#f87171" }}>
                                  {formatCell(tgtCell)}
                                </span>
                                <span className="mx-1 opacity-50">→</span>
                                <span style={{ color: "#4ade80" }}>{formatCell(srcCell)}</span>
                              </td>
                            );
                          }
                          const shown =
                            row.kind === "delete" ? formatCell(tgtCell) : formatCell(srcCell);
                          return (
                            <td
                              key={col}
                              className="max-w-44 truncate px-2 py-1.5"
                              style={{ color: "var(--text-secondary)" }}
                              title={shown}
                            >
                              {shown}
                            </td>
                          );
                        })}
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* Active row side-by-side inspector */}
            {activeRow && (
              <div
                className="max-h-40 shrink-0 overflow-auto border-t px-3 py-2 text-[11px]"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                <div className="mb-1.5 flex items-center gap-2 font-mono font-semibold">
                  <span style={{ color: "var(--accent)" }}>{activeRow.key_display}</span>
                  <span
                    className="rounded px-1.5 py-0.5 font-sans text-[9px]"
                    style={{
                      backgroundColor: rowBadgeStyle(activeRow.kind).bg,
                      color: rowBadgeStyle(activeRow.kind).color,
                    }}
                  >
                    {rowBadgeStyle(activeRow.kind).label}
                  </span>
                </div>
                <div className="grid grid-cols-1 gap-1 sm:grid-cols-2 lg:grid-cols-3">
                  {result.compare_columns.map((col, idx) => {
                    const changed = activeRow.changed_indices.includes(idx);
                    const tgtVal = activeRow.target_values ? formatCell(activeRow.target_values[idx]) : "—";
                    const srcVal = activeRow.source_values ? formatCell(activeRow.source_values[idx]) : "—";
                    return (
                      <div
                        key={col}
                        className="rounded border px-2 py-1 font-mono"
                        style={{
                          borderColor: changed ? "rgba(245,158,11,0.45)" : "var(--border-subtle)",
                          backgroundColor: changed ? "rgba(245,158,11,0.08)" : "var(--bg-canvas)",
                        }}
                      >
                        <div className="text-[10px]" style={{ color: "var(--text-muted)" }}>
                          {col}
                        </div>
                        <div className="truncate" title={`${tgtVal} → ${srcVal}`}>
                          {activeRow.kind === "update" && changed ? (
                            <>
                              <span style={{ color: "#f87171" }}>{tgtVal}</span>
                              <span className="mx-1 opacity-50">→</span>
                              <span style={{ color: "#4ade80" }}>{srcVal}</span>
                            </>
                          ) : activeRow.kind === "delete" ? (
                            <span style={{ color: "#f87171" }}>{tgtVal}</span>
                          ) : (
                            <span>{srcVal}</span>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </div>

          {/* Right SQL preview & apply panel */}
          <div
            className="flex w-96 shrink-0 flex-col border-l"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-subtle)",
            }}
          >
            <div
              className="flex shrink-0 items-center justify-between gap-1.5 border-b px-3 py-2 text-xs"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <span className="font-semibold">{t("dataDiff.sqlPreviewTitle")}</span>
              <span className="font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                {selectedRows.length}
              </span>
            </div>

            <div className="min-h-0 flex-1 overflow-auto p-3">
              {previewLoading ? (
                <div className="flex items-center gap-2 text-xs" style={{ color: "var(--text-muted)" }}>
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  <span>{t("table.loading")}</span>
                </div>
              ) : previewError ? (
                <div className="text-xs break-all" style={{ color: "var(--danger)" }}>
                  {previewError}
                </div>
              ) : previewSqlLines.length === 0 ? (
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  {t("dataDiff.noSelectionHint")}
                </div>
              ) : (
                <>
                  {selectedMutations.length > MAX_PREVIEW_MUTATIONS && (
                    <div className="mb-2 text-[11px]" style={{ color: "var(--warning)" }}>
                      {t("dataDiff.previewCapped", { shown: MAX_PREVIEW_MUTATIONS, total: selectedMutations.length })}
                    </div>
                  )}
                  <pre
                    className="whitespace-pre-wrap break-all rounded border p-2.5 font-mono text-[11px] leading-relaxed"
                    style={{
                      backgroundColor: "var(--bg-canvas)",
                      borderColor: "var(--border-subtle)",
                      color: "var(--text-primary)",
                    }}
                  >
                    {previewSqlText}
                  </pre>
                </>
              )}
            </div>

            <div
              className="shrink-0 space-y-2 border-t p-3 text-xs"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  disabled={!previewSqlText}
                  onClick={() => {
                    void handleCopy();
                  }}
                  className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--border-strong)" }}
                >
                  {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
                  {t("dataDiff.copySql")}
                </button>
                <button
                  type="button"
                  disabled={!previewSqlText || !comparedTarget}
                  onClick={() => {
                    void handleOpenInQuery();
                  }}
                  className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--border-strong)" }}
                >
                  <Code2 className="h-3.5 w-3.5" />
                  {t("diff.openInQuery")}
                </button>
                <button
                  type="button"
                  disabled={!previewSqlText}
                  onClick={() =>
                    useWorkbenchStore.getState().openAiAssistantModal({
                      task: "review_migration",
                      connectionId: tgtConnId || undefined,
                      database: tgtDb || undefined,
                      schema: tgtEffSchema,
                      dbType: tgtConn?.db_type,
                      sql: previewSqlText,
                    })
                  }
                  className="dbcat-icon-btn flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 disabled:opacity-40"
                  style={{ borderColor: "var(--accent-border)", color: "var(--accent)" }}
                >
                  <Bot className="h-3.5 w-3.5" />
                  {t("diff.aiReview")}
                </button>
              </div>

              <button
                type="button"
                disabled={applying || targetReadOnly || selectedMutations.length === 0}
                onClick={() => {
                  void handleApply(false);
                }}
                className="flex w-full cursor-pointer items-center justify-center gap-1.5 rounded py-2 text-xs font-medium disabled:cursor-not-allowed disabled:opacity-45"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {applying ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Play className="h-3.5 w-3.5 fill-current" />
                )}
                {t("dataDiff.applySync", { count: selectedRows.length })}
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmDeleteCount !== null && (
        <ActionDialog
          title={t("dataDiff.confirmDeleteTitle")}
          description={t("dataDiff.confirmDeleteDesc", { count: confirmDeleteCount })}
          danger
          onCancel={() => setConfirmDeleteCount(null)}
          onConfirm={async () => {
            setConfirmDeleteCount(null);
            await handleApply(true);
          }}
        />
      )}
    </div>
  );
}
