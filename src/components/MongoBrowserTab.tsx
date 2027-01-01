import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import {
  Bot,
  ChevronLeft,
  ChevronRight,
  Code2,
  Copy,
  Download,
  FileJson,
  KeyRound,
  Layers,
  Loader2,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Table2,
  Terminal,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { ActionDialog } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type IndexInfo,
  formatIpcError,
  isTauriRuntime,
  listTableIndexes,
  mongoAggregate,
  mongoCreateIndex,
  mongoDeleteDocuments,
  mongoDropIndex,
  mongoExportCollection,
  mongoFindDocuments,
  mongoImportCollection,
  mongoInsertDocument,
  mongoRunCommand,
  mongoUpdateDocument,
} from "@/lib/ipc";
import { type MongoTab, useWorkbenchStore } from "@/store/workbench";

type MongoView = "documents" | "aggregate" | "indexes" | "console";
type DocDisplayMode = "json" | "table";

const DESTRUCTIVE_MONGO_CMDS = new Set([
  "drop",
  "dropdatabase",
  "dropindexes",
  "delete",
  "shutdown",
  "killop",
  "renamecollection",
  "fsync",
]);

interface ParsedDoc {
  rawJson: string;
  obj: Record<string, unknown>;
  idJson: string | null;
}

function parseDocs(raws: string[]): ParsedDoc[] {
  return raws.map((rawJson) => {
    try {
      const obj = JSON.parse(rawJson) as Record<string, unknown>;
      const idJson = obj && Object.prototype.hasOwnProperty.call(obj, "_id") ? JSON.stringify(obj._id) : null;
      return { rawJson, obj: obj ?? {}, idJson };
    } catch {
      return { rawJson, obj: {}, idJson: null };
    }
  });
}

function formatCell(val: unknown): string {
  if (val === null || val === undefined) return "null";
  if (typeof val === "string") return val;
  if (typeof val === "number" || typeof val === "boolean") return String(val);
  try {
    return JSON.stringify(val);
  } catch {
    return String(val);
  }
}

export function MongoBrowserTab({ tab }: { tab: MongoTab }) {
  const { t } = useI18n();
  const conn = useWorkbenchStore((s) => s.connections.find((c) => c.id === tab.connectionId));
  const pushToast = useWorkbenchStore((s) => s.pushToast);
  const readOnly = conn?.read_only ?? false;

  const [view, setView] = useState<MongoView>(tab.initialView ?? "documents");
  const [displayMode, setDisplayMode] = useState<DocDisplayMode>("json");

  // Documents view state
  const [filterJson, setFilterJson] = useState("{}");
  const [sortJson, setSortJson] = useState("");
  const [projectionJson, setProjectionJson] = useState("");
  const [skip, setSkip] = useState(0);
  const [limit, setLimit] = useState(25);
  const [rawDocs, setRawDocs] = useState<string[]>([]);
  const [totalCount, setTotalCount] = useState<number | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [durationMs, setDurationMs] = useState(0);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Edit / Insert modal
  const [editorModal, setEditorModal] = useState<
    | { mode: "insert"; json: string }
    | { mode: "edit"; idJson: string; json: string }
    | null
  >(null);
  const [editorError, setEditorError] = useState<string | null>(null);
  const [isSaving, setIsSaving] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  // Aggregate view state
  const [pipelineJson, setPipelineJson] = useState('[\n  { "$limit": 20 }\n]');
  const [aggResult, setAggResult] = useState<string | null>(null);
  const [aggDurationMs, setAggDurationMs] = useState<number | null>(null);
  const [aggError, setAggError] = useState<string | null>(null);
  const [isRunningAgg, setIsRunningAgg] = useState(false);

  // Command console view state
  const [commandJson, setCommandJson] = useState('{\n  "ping": 1\n}');
  const [cmdResult, setCmdResult] = useState<string | null>(null);
  const [cmdDurationMs, setCmdDurationMs] = useState<number | null>(null);
  const [cmdError, setCmdError] = useState<string | null>(null);
  const [isRunningCmd, setIsRunningCmd] = useState(false);
  const [pendingDestructiveCmd, setPendingDestructiveCmd] = useState<string | null>(null);

  // Indexes view state
  const [indexes, setIndexes] = useState<IndexInfo[]>([]);
  const [idxLoading, setIdxLoading] = useState(false);
  const [idxError, setIdxError] = useState<string | null>(null);
  const [createIdxOpen, setCreateIdxOpen] = useState(false);
  const [idxKeysJson, setIdxKeysJson] = useState('{ "created_at": -1 }');
  const [idxName, setIdxName] = useState("");
  const [idxUnique, setIdxUnique] = useState(false);
  const [confirmDropIdx, setConfirmDropIdx] = useState<string | null>(null);

  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);

  const loadIndexes = useCallback(async () => {
    if (!tab.collection) return;
    setIdxLoading(true);
    setIdxError(null);
    try {
      const list = await listTableIndexes(tab.connectionId, tab.database, tab.collection);
      setIndexes(list);
    } catch (err) {
      setIdxError(formatIpcError(err));
    } finally {
      setIdxLoading(false);
    }
  }, [tab.connectionId, tab.database, tab.collection]);

  useEffect(() => {
    if (view === "indexes" && tab.collection) {
      void loadIndexes();
    }
  }, [view, tab.collection, loadIndexes]);

  const handleExport = async () => {
    if (!tab.collection || !isTauriRuntime()) return;
    const selected = await saveFileDialog({
      defaultPath: `${tab.collection}.ndjson`,
      filters: [
        { name: "NDJSON", extensions: ["ndjson"] },
        { name: "JSON Array", extensions: ["json"] },
      ],
    });
    if (typeof selected !== "string") return;
    const fmt = selected.toLowerCase().endsWith(".json") ? "json" : "ndjson";
    try {
      const res = await mongoExportCollection(
        tab.connectionId,
        tab.database,
        tab.collection,
        selected,
        fmt,
        filterJson,
      );
      pushToast("success", t("mongo.exportedToast", { count: res.row_count, ms: res.duration_ms }));
    } catch (err) {
      pushToast("error", formatIpcError(err));
    }
  };

  const handleImport = async () => {
    if (!tab.collection || !isTauriRuntime()) return;
    const selected = await openFileDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "JSON / NDJSON", extensions: ["json", "ndjson"] }],
    });
    if (typeof selected !== "string") return;
    const fmt = selected.toLowerCase().endsWith(".ndjson") ? "ndjson" : "json";
    try {
      const res = await mongoImportCollection(
        tab.connectionId,
        tab.database,
        tab.collection,
        selected,
        fmt,
      );
      pushToast("success", t("mongo.importedToast", { count: res.row_count, ms: res.duration_ms }));
      await loadDocuments(0);
    } catch (err) {
      pushToast("error", formatIpcError(err));
    }
  };

  const handleCreateIndex = async () => {
    if (!tab.collection) return;
    setIdxError(null);
    try {
      const created = await mongoCreateIndex(
        tab.connectionId,
        tab.database,
        tab.collection,
        idxKeysJson,
        idxUnique,
        idxName.trim() || null,
      );
      pushToast("success", t("mongo.indexCreatedToast", { name: created }));
      setCreateIdxOpen(false);
      setIdxName("");
      setIdxUnique(false);
      await loadIndexes();
    } catch (err) {
      setIdxError(formatIpcError(err));
    }
  };

  const handleDropIndex = async (name: string) => {
    if (!tab.collection) return;
    try {
      await mongoDropIndex(tab.connectionId, tab.database, tab.collection, name);
      pushToast("success", t("mongo.indexDroppedToast", { name }));
      setConfirmDropIdx(null);
      await loadIndexes();
    } catch (err) {
      pushToast("error", formatIpcError(err));
      setConfirmDropIdx(null);
    }
  };

  const docLoadSeqRef = useRef(0);
  const loadDocuments = useCallback(
    async (nextSkip = skip) => {
      if (!tab.collection) return;
      const seq = ++docLoadSeqRef.current;
      setIsLoading(true);
      setError(null);
      try {
        const res = await mongoFindDocuments({
          connectionId: tab.connectionId,
          database: tab.database,
          collection: tab.collection,
          filterJson,
          sortJson,
          projectionJson,
          skip: nextSkip,
          limit,
        });
        if (docLoadSeqRef.current !== seq) return;
        setRawDocs(res.documents_json);
        setTotalCount(res.total_count);
        setHasMore(res.has_more);
        setDurationMs(res.duration_ms);
        setSkip(nextSkip);
      } catch (err) {
        if (docLoadSeqRef.current !== seq) return;
        setError(formatIpcError(err));
      } finally {
        if (docLoadSeqRef.current === seq) setIsLoading(false);
      }
    },
    [tab.connectionId, tab.database, tab.collection, filterJson, sortJson, projectionJson, skip, limit],
  );

  useEffect(() => {
    if (view === "documents" && tab.collection) {
      void loadDocuments(0);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [view, tab.connectionId, tab.database, tab.collection]);

  const parsedDocs = useMemo(() => parseDocs(rawDocs), [rawDocs]);
  const tableColumns = useMemo(() => {
    const cols: string[] = [];
    const seen = new Set<string>();
    for (const d of parsedDocs) {
      for (const k of Object.keys(d.obj)) {
        if (!seen.has(k)) {
          seen.add(k);
          cols.push(k);
        }
      }
    }
    return cols;
  }, [parsedDocs]);

  const handleSaveEditor = async () => {
    if (!editorModal || !tab.collection) return;
    setEditorError(null);
    try {
      JSON.parse(editorModal.json);
    } catch (e) {
      setEditorError(String(e));
      return;
    }
    setIsSaving(true);
    try {
      if (editorModal.mode === "insert") {
        await mongoInsertDocument(tab.connectionId, tab.database, tab.collection, editorModal.json);
        pushToast("success", t("mongo.insertedToast"));
      } else {
        await mongoUpdateDocument(
          tab.connectionId,
          tab.database,
          tab.collection,
          editorModal.idJson,
          editorModal.json,
        );
        pushToast("success", t("mongo.updatedToast"));
      }
      setEditorModal(null);
      await loadDocuments(skip);
    } catch (err) {
      setEditorError(formatIpcError(err));
    } finally {
      setIsSaving(false);
    }
  };

  const handleDeleteDoc = async (idJson: string) => {
    if (!tab.collection) return;
    try {
      await mongoDeleteDocuments(tab.connectionId, tab.database, tab.collection, [idJson]);
      pushToast("success", t("mongo.deletedToast"));
      setConfirmDeleteId(null);
      const nextSkip = parsedDocs.length === 1 && skip > 0 ? Math.max(0, skip - limit) : skip;
      await loadDocuments(nextSkip);
    } catch (err) {
      pushToast("error", formatIpcError(err));
      setConfirmDeleteId(null);
    }
  };

  const handleRunAggregate = async () => {
    if (!tab.collection) return;
    setIsRunningAgg(true);
    setAggError(null);
    try {
      const res = await mongoAggregate(tab.connectionId, tab.database, tab.collection, pipelineJson, 100);
      setAggResult(res.result_json);
      setAggDurationMs(res.duration_ms);
    } catch (err) {
      setAggError(formatIpcError(err));
    } finally {
      setIsRunningAgg(false);
    }
  };

  const executeCommand = async (raw: string, confirmDestructive: boolean) => {
    setIsRunningCmd(true);
    setCmdError(null);
    try {
      const res = await mongoRunCommand(tab.connectionId, tab.database, raw, confirmDestructive);
      setCmdResult(res.result_json);
      setCmdDurationMs(res.duration_ms);
    } catch (err) {
      setCmdError(formatIpcError(err));
    } finally {
      setIsRunningCmd(false);
    }
  };

  const handleRunCommand = async () => {
    try {
      const parsed = JSON.parse(commandJson) as Record<string, unknown>;
      const firstKey = Object.keys(parsed)[0]?.toLowerCase();
      const hasPipelineWrite =
        firstKey === "aggregate" &&
        Array.isArray(parsed.pipeline) &&
        parsed.pipeline.some(
          (stage) =>
            stage &&
            typeof stage === "object" &&
            ("$out" in (stage as Record<string, unknown>) ||
              "$merge" in (stage as Record<string, unknown>)),
        );
      if ((firstKey && DESTRUCTIVE_MONGO_CMDS.has(firstKey)) || hasPipelineWrite) {
        setPendingDestructiveCmd(commandJson);
        return;
      }
    } catch (e) {
      setCmdError(String(e));
      return;
    }
    await executeCommand(commandJson, false);
  };

  return (
    <div className="flex h-full flex-col overflow-hidden" style={{ backgroundColor: "var(--bg-app)" }}>
      {/* Toolbar */}
      <div
        className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-2"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
      >
        <div className="flex items-center gap-2 text-xs">
          <FileJson className="h-4 w-4 text-emerald-400" />
          <span className="font-mono font-medium" style={{ color: "var(--text-primary)" }}>
            {tab.database}
            {tab.collection ? `.${tab.collection}` : ""}
          </span>
          <div
            className="ml-2 flex items-center rounded-md border p-0.5"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-panel)" }}
          >
            {(["documents", "aggregate", "indexes", "console"] as MongoView[]).map((v) => {
              const active = view === v;
              const disabled = v !== "console" && !tab.collection;
              return (
                <button
                  key={v}
                  type="button"
                  disabled={disabled}
                  onClick={() => setView(v)}
                  className="flex cursor-pointer items-center gap-1 rounded px-2 py-1 text-[11px] font-medium disabled:cursor-not-allowed disabled:opacity-40"
                  style={{
                    backgroundColor: active ? "var(--accent)" : "transparent",
                    color: active ? "var(--accent-fg)" : "var(--text-secondary)",
                  }}
                >
                  {v === "documents" && <Code2 className="h-3 w-3" />}
                  {v === "aggregate" && <Layers className="h-3 w-3" />}
                  {v === "indexes" && <KeyRound className="h-3 w-3" />}
                  {v === "console" && <Terminal className="h-3 w-3" />}
                  {t(`mongo.view.${v}`)}
                </button>
              );
            })}
          </div>
        </div>
        <div className="flex items-center gap-1.5">
          {tab.collection && (
            <>
              <button
                type="button"
                onClick={() => void handleExport()}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] dbcat-row-hover"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
              >
                <Download className="h-3 w-3" />
                {t("mongo.exportBtn")}
              </button>
              {!readOnly && (
                <button
                  type="button"
                  onClick={() => void handleImport()}
                  className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] dbcat-row-hover"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                >
                  <Upload className="h-3 w-3" />
                  {t("mongo.importBtn")}
                </button>
              )}
            </>
          )}
          <button
            type="button"
            onClick={() =>
              openAiAssistantModal({
                task: "generate_mongo_query",
                connectionId: tab.connectionId,
                database: tab.database,
                dbType: "mongodb",
                defaultPrompt: tab.collection ? `Collection: ${tab.collection} ` : "",
              })
            }
            className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] dbcat-row-hover"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
          >
            <Bot className="h-3 w-3" />
            {t("mongo.aiAssist")}
          </button>
          {readOnly && (
            <span className="rounded bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-400">
              {t("mongo.readOnlyBadge")}
            </span>
          )}
        </div>
      </div>

      {/* Documents View */}
      {view === "documents" && tab.collection && (
        <div className="flex min-h-0 flex-1 flex-col">
          <div
            className="flex flex-wrap items-center gap-2 border-b px-3 py-2 text-xs"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-panel)" }}
          >
            <input
              type="text"
              value={filterJson}
              onChange={(e) => setFilterJson(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void loadDocuments(0);
              }}
              placeholder='Filter: { "status": "active" }'
              className="min-w-[180px] flex-1 rounded border px-2 py-1 font-mono text-xs outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            />
            <input
              type="text"
              value={sortJson}
              onChange={(e) => setSortJson(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void loadDocuments(0);
              }}
              placeholder='Sort: { "_id": -1 }'
              className="w-40 rounded border px-2 py-1 font-mono text-xs outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            />
            <input
              type="text"
              value={projectionJson}
              onChange={(e) => setProjectionJson(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void loadDocuments(0);
              }}
              placeholder="Projection: {}"
              className="w-36 rounded border px-2 py-1 font-mono text-xs outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            />
            <select
              value={limit}
              onChange={(e) => setLimit(Number(e.target.value))}
              className="rounded border px-2 py-1 text-xs outline-none"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            >
              {[10, 25, 50, 100].map((n) => (
                <option key={n} value={n}>
                  {n} / page
                </option>
              ))}
            </select>
            <button
              type="button"
              onClick={() => void loadDocuments(0)}
              disabled={isLoading}
              className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-xs font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              {isLoading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
              {t("mongo.findBtn")}
            </button>
            {!readOnly && (
              <button
                type="button"
                onClick={() => {
                  setEditorError(null);
                  setEditorModal({ mode: "insert", json: "{\n  \n}" });
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs dbcat-row-hover"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
              >
                <Plus className="h-3.5 w-3.5" />
                {t("mongo.insertBtn")}
              </button>
            )}
            <div className="flex items-center rounded border p-0.5" style={{ borderColor: "var(--border-subtle)" }}>
              <button
                type="button"
                onClick={() => setDisplayMode("json")}
                className="cursor-pointer rounded px-1.5 py-0.5"
                style={{
                  backgroundColor: displayMode === "json" ? "var(--bg-hover)" : "transparent",
                  color: "var(--text-primary)",
                }}
                title="JSON"
              >
                <FileJson className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                onClick={() => setDisplayMode("table")}
                className="cursor-pointer rounded px-1.5 py-0.5"
                style={{
                  backgroundColor: displayMode === "table" ? "var(--bg-hover)" : "transparent",
                  color: "var(--text-primary)",
                }}
                title="Table"
              >
                <Table2 className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          {error && (
            <div className="border-b border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-400">
              {error}
            </div>
          )}

          <div className="min-h-0 flex-1 overflow-auto p-3">
            {parsedDocs.length === 0 ? (
              <div className="flex h-full items-center justify-center text-xs" style={{ color: "var(--text-muted)" }}>
                {isLoading ? t("welcome.loading") : t("mongo.emptyDocs")}
              </div>
            ) : displayMode === "json" ? (
              <div className="space-y-2">
                {parsedDocs.map((d, idx) => (
                  <div
                    key={d.idJson ?? idx}
                    className="rounded-lg border p-2.5"
                    style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
                  >
                    <div className="mb-1.5 flex items-center justify-between text-[11px]">
                      <span className="font-mono" style={{ color: "var(--text-muted)" }}>
                        #{skip + idx + 1} {d.idJson ? `· _id: ${d.idJson}` : ""}
                      </span>
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          onClick={() => {
                            void copyTextSafe(d.rawJson).then((ok) => {
                              if (ok) pushToast("info", t("mongo.copiedToast"));
                            });
                          }}
                          className="dbcat-icon-btn rounded p-1"
                          title="Copy"
                        >
                          <Copy className="h-3.5 w-3.5" />
                        </button>
                        {!readOnly && d.idJson && (
                          <>
                            <button
                              type="button"
                              onClick={() => {
                                setEditorError(null);
                                setEditorModal({ mode: "edit", idJson: d.idJson!, json: d.rawJson });
                              }}
                              className="dbcat-icon-btn rounded p-1"
                              title={t("mongo.editTitle")}
                            >
                              <Pencil className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              onClick={() => setConfirmDeleteId(d.idJson)}
                              className="dbcat-icon-btn rounded p-1 text-red-400"
                              title={t("mongo.deleteTitle")}
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                            </button>
                          </>
                        )}
                      </div>
                    </div>
                    <pre
                      className="overflow-x-auto whitespace-pre-wrap break-all font-mono text-xs leading-relaxed"
                      style={{ color: "var(--text-primary)" }}
                    >
                      {d.rawJson}
                    </pre>
                  </div>
                ))}
              </div>
            ) : (
              <div className="overflow-auto rounded-lg border" style={{ borderColor: "var(--border-subtle)" }}>
                <table className="w-full border-collapse text-left font-mono text-xs">
                  <thead style={{ backgroundColor: "var(--bg-surface)" }}>
                    <tr>
                      {tableColumns.map((col) => (
                        <th
                          key={col}
                          className="border-b px-2.5 py-1.5 font-medium"
                          style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                        >
                          {col}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {parsedDocs.map((d, idx) => (
                      <tr key={d.idJson ?? idx} className="dbcat-row-hover">
                        {tableColumns.map((col) => (
                          <td
                            key={col}
                            className="max-w-xs truncate border-b px-2.5 py-1.5"
                            style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
                          >
                            {formatCell(d.obj[col])}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          <div
            className="flex shrink-0 items-center justify-between border-t px-3 py-1.5 text-[11px]"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-muted)",
            }}
          >
            <span>
              {parsedDocs.length} docs
              {totalCount !== null ? ` / ${totalCount}` : ""} · {durationMs}ms
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={skip === 0 || isLoading}
                onClick={() => void loadDocuments(Math.max(0, skip - limit))}
                className="dbcat-icon-btn rounded p-1 disabled:opacity-40"
              >
                <ChevronLeft className="h-3.5 w-3.5" />
              </button>
              <span className="font-mono">
                {skip + 1}-{skip + parsedDocs.length}
              </span>
              <button
                type="button"
                disabled={!hasMore || isLoading}
                onClick={() => void loadDocuments(skip + limit)}
                className="dbcat-icon-btn rounded p-1 disabled:opacity-40"
              >
                <ChevronRight className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Aggregate View */}
      {view === "aggregate" && tab.collection && (
        <div className="flex min-h-0 flex-1 flex-col gap-2 p-3">
          <div className="flex items-center justify-between text-xs">
            <span style={{ color: "var(--text-secondary)" }}>{t("mongo.pipelineLabel")}</span>
            <button
              type="button"
              disabled={isRunningAgg}
              onClick={() => void handleRunAggregate()}
              className="flex cursor-pointer items-center gap-1 rounded px-3 py-1 text-xs font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              {isRunningAgg ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
              {t("mongo.runBtn")}
            </button>
          </div>
          <textarea
            value={pipelineJson}
            onChange={(e) => setPipelineJson(e.target.value)}
            rows={7}
            className="w-full rounded-lg border p-2.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          />
          {aggError && <div className="rounded border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-400">{aggError}</div>}
          <div
            className="min-h-0 flex-1 overflow-auto rounded-lg border p-2.5"
            style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
          >
            <div className="mb-1 flex justify-between text-[11px]" style={{ color: "var(--text-muted)" }}>
              <span>{t("mongo.resultLabel")}</span>
              {aggDurationMs !== null && <span>{aggDurationMs}ms</span>}
            </div>
            <pre className="whitespace-pre-wrap break-all font-mono text-xs" style={{ color: "var(--text-primary)" }}>
              {aggResult ?? ""}
            </pre>
          </div>
        </div>
      )}

      {/* Console View */}
      {view === "console" && (
        <div className="flex min-h-0 flex-1 flex-col gap-2 p-3">
          <div className="flex items-center justify-between text-xs">
            <span style={{ color: "var(--text-secondary)" }}>{t("mongo.commandLabel")}</span>
            <button
              type="button"
              disabled={isRunningCmd}
              onClick={() => void handleRunCommand()}
              className="flex cursor-pointer items-center gap-1 rounded px-3 py-1 text-xs font-medium"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              {isRunningCmd ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
              {t("mongo.runBtn")}
            </button>
          </div>
          <textarea
            value={commandJson}
            onChange={(e) => setCommandJson(e.target.value)}
            rows={7}
            className="w-full rounded-lg border p-2.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          />
          {cmdError && <div className="rounded border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-400">{cmdError}</div>}
          <div
            className="min-h-0 flex-1 overflow-auto rounded-lg border p-2.5"
            style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
          >
            <div className="mb-1 flex justify-between text-[11px]" style={{ color: "var(--text-muted)" }}>
              <span>{t("mongo.resultLabel")}</span>
              {cmdDurationMs !== null && <span>{cmdDurationMs}ms</span>}
            </div>
            <pre className="whitespace-pre-wrap break-all font-mono text-xs" style={{ color: "var(--text-primary)" }}>
              {cmdResult ?? ""}
            </pre>
          </div>
        </div>
      )}

      {/* Insert/Edit Modal */}
      {editorModal && (
        <div className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4">
          <div className="dbcat-modal flex w-full max-w-2xl flex-col rounded-xl border p-4">
            <div className="mb-3 flex items-center justify-between">
              <h3 className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
                {editorModal.mode === "insert" ? t("mongo.insertTitle") : t("mongo.editTitle")}
              </h3>
              <button
                type="button"
                onClick={() => setEditorModal(null)}
                className="dbcat-icon-btn rounded p-1"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <textarea
              value={editorModal.json}
              onChange={(e) => setEditorModal({ ...editorModal, json: e.target.value })}
              rows={14}
              className="w-full rounded-lg border p-2.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
                color: "var(--text-primary)",
              }}
            />
            {editorError && (
              <div className="mt-2 text-xs text-red-400">{editorError}</div>
            )}
            <div className="mt-3 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setEditorModal(null)}
                className="cursor-pointer rounded border px-3 py-1.5 text-xs dbcat-row-hover"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
              >
                {t("mongo.cancelBtn")}
              </button>
              <button
                type="button"
                disabled={isSaving}
                onClick={() => void handleSaveEditor()}
                className="flex cursor-pointer items-center gap-1 rounded px-3 py-1.5 text-xs font-medium"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {isSaving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t("mongo.saveBtn")}
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmDeleteId && (
        <ActionDialog
          title={t("mongo.deleteTitle")}
          description={`${t("mongo.deleteDesc")} ${confirmDeleteId}`}
          danger
          onCancel={() => setConfirmDeleteId(null)}
          onConfirm={() => void handleDeleteDoc(confirmDeleteId)}
        />
      )}

      {/* Indexes View */}
      {view === "indexes" && tab.collection && (
        <div className="flex min-h-0 flex-1 flex-col gap-2 p-3">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium" style={{ color: "var(--text-secondary)" }}>
              {tab.database}.{tab.collection} — {t("mongo.view.indexes")}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => void loadIndexes()}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs dbcat-row-hover"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
              >
                <RefreshCw className={`h-3.5 w-3.5 ${idxLoading ? "animate-spin" : ""}`} />
              </button>
              {!readOnly && (
                <button
                  type="button"
                  onClick={() => {
                    setIdxError(null);
                    setCreateIdxOpen(true);
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-xs font-medium"
                  style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                >
                  <Plus className="h-3.5 w-3.5" />
                  {t("mongo.createIndexBtn")}
                </button>
              )}
            </div>
          </div>
          {idxError && (
            <div className="rounded border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-400">
              {idxError}
            </div>
          )}
          <div
            className="min-h-0 flex-1 overflow-auto rounded-lg border"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
          >
            <table className="w-full border-collapse text-left font-mono text-xs">
              <thead>
                <tr>
                  <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                    Name
                  </th>
                  <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                    Keys
                  </th>
                  <th className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                    Unique
                  </th>
                  <th className="border-b px-3 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>
                    Actions
                  </th>
                </tr>
              </thead>
              <tbody>
                {indexes.length === 0 ? (
                  <tr>
                    <td colSpan={4} className="px-3 py-6 text-center" style={{ color: "var(--text-muted)" }}>
                      {t("mongo.noIndexes")}
                    </td>
                  </tr>
                ) : (
                  indexes.map((idx) => (
                    <tr key={idx.name} className="dbcat-row-hover">
                      <td className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                        {idx.name}
                      </td>
                      <td className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                        {idx.columns.join(", ")}
                      </td>
                      <td className="border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                        {idx.non_unique ? "NO" : "YES"}
                      </td>
                      <td className="border-b px-3 py-2 text-right" style={{ borderColor: "var(--border-subtle)" }}>
                        {!readOnly && idx.name !== "_id_" && (
                          <button
                            type="button"
                            onClick={() => setConfirmDropIdx(idx.name)}
                            className="dbcat-icon-btn rounded p-1 text-red-400"
                            title={t("mongo.dropIndexTitle")}
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </div>
        </div>
      )}

      {createIdxOpen && (
        <div className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4">
          <div className="dbcat-modal flex w-full max-w-md flex-col gap-3 rounded-xl border p-4">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
                {t("mongo.createIndexTitle")}
              </h3>
              <button type="button" onClick={() => setCreateIdxOpen(false)} className="dbcat-icon-btn rounded p-1">
                <X className="h-4 w-4" />
              </button>
            </div>
            <label className="text-xs">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("mongo.indexKeysLabel")}
              </span>
              <input
                type="text"
                value={idxKeysJson}
                onChange={(e) => setIdxKeysJson(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-primary)",
                }}
              />
            </label>
            <label className="text-xs">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("mongo.indexNameLabel")}
              </span>
              <input
                type="text"
                value={idxName}
                onChange={(e) => setIdxName(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-primary)",
                }}
              />
            </label>
            <label className="flex cursor-pointer items-center gap-2 text-xs">
              <input type="checkbox" checked={idxUnique} onChange={(e) => setIdxUnique(e.target.checked)} />
              <span style={{ color: "var(--text-secondary)" }}>{t("mongo.indexUniqueLabel")}</span>
            </label>
            {idxError && <div className="text-xs text-red-400">{idxError}</div>}
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setCreateIdxOpen(false)}
                className="cursor-pointer rounded border px-3 py-1.5 text-xs dbcat-row-hover"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
              >
                {t("mongo.cancelBtn")}
              </button>
              <button
                type="button"
                onClick={() => void handleCreateIndex()}
                className="cursor-pointer rounded px-3 py-1.5 text-xs font-medium"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {t("mongo.saveBtn")}
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmDropIdx && (
        <ActionDialog
          title={t("mongo.dropIndexTitle")}
          description={`${t("mongo.dropIndexDesc")} ${confirmDropIdx}`}
          danger
          onCancel={() => setConfirmDropIdx(null)}
          onConfirm={() => void handleDropIndex(confirmDropIdx)}
        />
      )}

      {pendingDestructiveCmd && (
        <ActionDialog
          title={t("mongo.confirmDestructiveTitle")}
          description={t("mongo.confirmDestructiveDesc")}
          danger
          onCancel={() => setPendingDestructiveCmd(null)}
          onConfirm={() => {
            const raw = pendingDestructiveCmd;
            setPendingDestructiveCmd(null);
            void executeCommand(raw, true);
          }}
        />
      )}
    </div>
  );
}
