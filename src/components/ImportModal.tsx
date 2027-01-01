import { useEffect, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, Loader2, Upload, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type ColumnInfo,
  type ImportFormat,
  type ImportMode,
  type ImportPreview,
  type TransferProgress,
  cancelTransfer,
  formatIpcError,
  importSqlFile,
  importTableData,
  isTauriRuntime,
  listTableColumns,
  onTransferProgress,
  previewImportFile,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function guessFormat(path: string): ImportFormat {
  const lower = path.toLowerCase();
  if (lower.endsWith(".json") || lower.endsWith(".ndjson") || lower.endsWith(".jsonl")) return "json";
  if (lower.endsWith(".xlsx") || lower.endsWith(".xls")) return "xlsx";
  return "csv";
}

export function ImportModal() {
  const { t } = useI18n();
  const target = useWorkbenchStore((s) => s.importModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const close = useWorkbenchStore((s) => s.closeImportModal);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);
  const loadDatabaseObjects = useWorkbenchStore((s) => s.loadDatabaseObjects);
  const tabs = useWorkbenchStore((s) => s.tabs);
  const loadTablePage = useWorkbenchStore((s) => s.loadTablePage);

  const [filePath, setFilePath] = useState("");
  const [format, setFormat] = useState<ImportFormat>("csv");
  const [csvDelimiter, setCsvDelimiter] = useState(",");
  const [hasHeader, setHasHeader] = useState(true);
  const [sheetName, setSheetName] = useState<string>("");
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [targetColumns, setTargetColumns] = useState<ColumnInfo[]>([]);
  const [mappings, setMappings] = useState<Record<number, string>>({});
  const [mode, setMode] = useState<ImportMode>("insert");
  const [batchSize, setBatchSize] = useState("500");
  const [emptyAsNull, setEmptyAsNull] = useState(true);
  const [truncateFirst, setTruncateFirst] = useState(false);
  const [continueOnError, setContinueOnError] = useState(false);

  const [busy, setBusy] = useState(false);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState<string | null>(null);
  const [progress, setProgress] = useState<TransferProgress | null>(null);
  const [resultMsg, setResultMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [errors, setErrors] = useState<string[]>([]);

  useEffect(() => {
    if (!target) return;
    setFilePath("");
    setFormat("csv");
    setPreview(null);
    setMappings({});
    setSheetName("");
    setMode("insert");
    setTruncateFirst(false);
    setContinueOnError(false);
    setBusy(false);
    setActiveTaskId(null);
    setProgress(null);
    setResultMsg(null);
    setErrors([]);

    if (target.kind === "table") {
      void listTableColumns(
        target.connectionId,
        target.database,
        target.table,
        target.schema ?? null,
      )
        .then(setTargetColumns)
        .catch(() => setTargetColumns([]));
    } else {
      setTargetColumns([]);
    }
  }, [target]);

  useEffect(() => {
    if (!target) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [target, busy, close]);

  useEffect(() => {
    if (!preview || targetColumns.length === 0) return;
    setMappings((prev) => {
      if (Object.keys(prev).length > 0) return prev;
      const next: Record<number, string> = {};
      preview.columns.forEach((src, idx) => {
        const match = targetColumns.find(
          (tc) => tc.name.toLowerCase() === src.trim().toLowerCase(),
        );
        if (match) next[idx] = match.name;
      });
      return next;
    });
  }, [preview, targetColumns]);

  useEffect(() => {
    if (!activeTaskId) return;
    let unlisten: (() => void) | undefined;
    void onTransferProgress((p) => {
      if (p.task_id === activeTaskId) setProgress(p);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [activeTaskId]);

  const loadPreview = async (
    path: string,
    fmt: ImportFormat,
    delim: string,
    header: boolean,
    sheet?: string,
  ) => {
    if (!target || target.kind !== "table" || !path.trim()) return;
    setPreviewLoading(true);
    setResultMsg(null);
    try {
      const p = await previewImportFile({
        filePath: path.trim(),
        format: fmt,
        csvDelimiter: delim,
        hasHeader: header,
        sheetName: sheet || null,
      });
      setPreview(p);
      if (fmt === "xlsx" && !sheet && p.sheet_names.length > 0) {
        setSheetName(p.sheet_names[0]);
      }
      // Auto-match source columns to target table columns case-insensitively.
      const nextMap: Record<number, string> = {};
      p.columns.forEach((src, idx) => {
        const match = targetColumns.find(
          (tc) => tc.name.toLowerCase() === src.trim().toLowerCase(),
        );
        if (match) nextMap[idx] = match.name;
      });
      setMappings(nextMap);
    } catch (err) {
      setPreview(null);
      setResultMsg({ ok: false, text: formatIpcError(err) });
    } finally {
      setPreviewLoading(false);
    }
  };

  if (!target) return null;

  const targetConn = target
    ? connections.find((c) => c.id === target.connectionId)
    : undefined;
  const isPostgres = targetConn?.db_type === "postgres";

  const isSql = target.kind === "sql_file";
  const title = isSql
    ? t("import.titleSql", { database: target.database ?? "" })
    : t("import.titleTable", { table: target.table });

  const pickFile = async () => {
    if (!isTauriRuntime()) return;
    const filters = isSql
      ? [{ name: "SQL", extensions: ["sql"] }]
      : [
          {
            name: "Data Files",
            extensions: ["csv", "tsv", "json", "ndjson", "jsonl", "xlsx", "xls"],
          },
        ];
    const selected = await openFileDialog({ multiple: false, directory: false, filters });
    if (typeof selected !== "string") return;
    setFilePath(selected);
    if (!isSql) {
      const fmt = guessFormat(selected);
      setFormat(fmt);
      const delim = selected.toLowerCase().endsWith(".tsv") ? "\\t" : csvDelimiter;
      if (selected.toLowerCase().endsWith(".tsv")) setCsvDelimiter("\\t");
      await loadPreview(selected, fmt, delim, hasHeader);
    }
  };

  const handleStart = async () => {
    if (!filePath.trim()) {
      await pickFile();
      return;
    }

    const taskId = `imp-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    setActiveTaskId(taskId);
    setBusy(true);
    setResultMsg(null);
    setErrors([]);
    setProgress(null);

    try {
      if (target.kind === "sql_file") {
        const res = await importSqlFile({
          connectionId: target.connectionId,
          database: target.database ?? null,
          schema: target.schema ?? null,
          filePath: filePath.trim(),
          continueOnError,
          taskId,
        });
        setErrors(res.errors);
        setResultMsg({
          ok: !res.cancelled && res.failed_statements === 0,
          text: res.cancelled
            ? t("import.cancelled")
            : t("import.doneSql", {
                executed: res.executed_statements,
                failed: res.failed_statements,
                ms: res.duration_ms,
              }),
        });
        if (target.database) {
          void loadDatabaseObjects(target.connectionId, target.database, target.schema);
        }
      } else {
        const column_mappings = (preview?.columns ?? [])
          .map((src, idx) => ({
            source_index: idx,
            source_name: src,
            target_column: mappings[idx] ?? "",
          }))
          .filter((m) => m.target_column.length > 0);

        if (column_mappings.length === 0) {
          setResultMsg({ ok: false, text: t("import.noMappings") });
          setBusy(false);
          return;
        }

        const res = await importTableData({
          connectionId: target.connectionId,
          database: target.database,
          schema: target.schema ?? null,
          table: target.table,
          taskId,
          input: {
            file_path: filePath.trim(),
            format,
            csv_delimiter: csvDelimiter,
            has_header: hasHeader,
            sheet_name: sheetName || null,
            column_mappings,
            mode,
            batch_size: Math.max(1, Math.min(2000, Number.parseInt(batchSize, 10) || 500)),
            empty_as_null: emptyAsNull,
            truncate_before_import: truncateFirst,
            continue_on_error: continueOnError,
          },
        });
        setErrors(res.errors);
        setResultMsg({
          ok: !res.cancelled && res.failed_rows === 0,
          text: res.cancelled
            ? t("import.cancelled")
            : t("import.doneTable", {
                inserted: res.inserted_rows,
                failed: res.failed_rows,
                ms: res.duration_ms,
              }),
        });
        addLogKey("info", "logs.importDone", {
          inserted: res.inserted_rows,
          failed: res.failed_rows,
        });
        const openTab = tabs.find(
          (tab) =>
            tab.type === "table" &&
            tab.connectionId === target.connectionId &&
            tab.database === target.database &&
            (tab.schema ?? "") === (target.schema ?? "") &&
            tab.table === target.table,
        );
        if (openTab) {
          void loadTablePage(openTab.id, 1);
        }
      }
    } catch (err) {
      setResultMsg({ ok: false, text: formatIpcError(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleCancel = async () => {
    if (activeTaskId) {
      try {
        await cancelTransfer(activeTaskId);
      } catch {
        // ignore
      }
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Upload className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="truncate text-[15px] font-semibold">{title}</h2>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={close}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100 disabled:opacity-30"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs select-text">
          <div>
            <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
              {t("import.sourceFile")}
            </span>
            <div className="flex gap-2">
              <input
                type="text"
                value={filePath}
                onChange={(e) => setFilePath(e.target.value)}
                className="min-w-0 flex-1 rounded border px-2.5 py-1.5 font-mono outline-none"
                style={inputStyle}
              />
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  void pickFile();
                }}
                className="cursor-pointer rounded border px-3 py-1.5"
                style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
              >
                {t("import.browse")}
              </button>
            </div>
          </div>

          {!isSql && (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("import.format")}
                </span>
                <select
                  value={format}
                  disabled={busy}
                  onChange={(e) => {
                    const next = e.target.value as ImportFormat;
                    setFormat(next);
                    if (filePath) void loadPreview(filePath, next, csvDelimiter, hasHeader);
                  }}
                  className="w-full rounded border px-2.5 py-1.5 uppercase outline-none"
                  style={inputStyle}
                >
                  <option value="csv">CSV</option>
                  <option value="json">JSON / NDJSON</option>
                  <option value="xlsx">Excel (.xlsx)</option>
                </select>
              </label>

              {format === "csv" && (
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("import.csvDelimiter")}
                  </span>
                  <select
                    value={csvDelimiter}
                    disabled={busy}
                    onChange={(e) => {
                      setCsvDelimiter(e.target.value);
                      if (filePath) void loadPreview(filePath, format, e.target.value, hasHeader);
                    }}
                    className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                    style={inputStyle}
                  >
                    <option value=",">, (Comma)</option>
                    <option value=";">; (Semicolon)</option>
                    <option value="\t">\t (Tab)</option>
                    <option value="|">| (Pipe)</option>
                  </select>
                </label>
              )}

              {format === "xlsx" && preview && preview.sheet_names.length > 0 && (
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("import.sheet")}
                  </span>
                  <select
                    value={sheetName}
                    disabled={busy}
                    onChange={(e) => {
                      setSheetName(e.target.value);
                      if (filePath) {
                        void loadPreview(filePath, format, csvDelimiter, hasHeader, e.target.value);
                      }
                    }}
                    className="w-full rounded border px-2.5 py-1.5 outline-none"
                    style={inputStyle}
                  >
                    {preview.sheet_names.map((s) => (
                      <option key={s} value={s}>
                        {s}
                      </option>
                    ))}
                  </select>
                </label>
              )}

              {format !== "json" && (
                <label className="flex items-end pb-1.5">
                  <span className="flex cursor-pointer items-center gap-2">
                    <input
                      type="checkbox"
                      checked={hasHeader}
                      onChange={(e) => {
                        setHasHeader(e.target.checked);
                        if (filePath) {
                          void loadPreview(filePath, format, csvDelimiter, e.target.checked, sheetName);
                        }
                      }}
                    />
                    <span>{t("import.hasHeader")}</span>
                  </span>
                </label>
              )}
            </div>
          )}

          {previewLoading && (
            <div className="flex items-center gap-2 py-2" style={{ color: "var(--text-secondary)" }}>
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>Loading preview...</span>
            </div>
          )}

          {!isSql && preview && (
            <>
              <div>
                <div className="mb-1.5 font-medium" style={{ color: "var(--text-secondary)" }}>
                  {t("import.mappingTitle")}
                </div>
                <div
                  className="max-h-44 overflow-y-auto rounded border"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  <table className="w-full text-left text-xs">
                    <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                      <tr>
                        <th className="px-3 py-1.5 font-medium">{t("import.sourceCol")}</th>
                        <th className="px-3 py-1.5 font-medium">{t("import.targetCol")}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {preview.columns.map((col, idx) => (
                        <tr
                          key={`${col}-${idx}`}
                          className="border-t"
                          style={{ borderColor: "var(--border-subtle)" }}
                        >
                          <td className="px-3 py-1 font-mono">{col}</td>
                          <td className="px-3 py-1">
                            <select
                              value={mappings[idx] ?? ""}
                              onChange={(e) =>
                                setMappings((prev) => ({ ...prev, [idx]: e.target.value }))
                              }
                              className="w-full rounded border px-2 py-1 font-mono outline-none"
                              style={inputStyle}
                            >
                              <option value="">{t("import.skipCol")}</option>
                              {targetColumns.map((tc) => (
                                <option key={tc.name} value={tc.name}>
                                  {tc.name} ({tc.data_type})
                                </option>
                              ))}
                            </select>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>

              {preview.sample_rows.length > 0 && (
                <div>
                  <div className="mb-1.5 font-medium" style={{ color: "var(--text-secondary)" }}>
                    {t("import.previewTitle", { count: preview.sample_rows.length })}
                  </div>
                  <div
                    className="max-h-36 overflow-auto rounded border font-mono text-[11px]"
                    style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
                  >
                    <table className="w-full text-left">
                      <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                        <tr>
                          {preview.columns.map((c, i) => (
                            <th key={i} className="px-2 py-1 whitespace-nowrap">
                              {c}
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {preview.sample_rows.slice(0, 8).map((row, rIdx) => (
                          <tr
                            key={rIdx}
                            className="border-t"
                            style={{ borderColor: "var(--border-subtle)" }}
                          >
                            {preview.columns.map((_, cIdx) => (
                              <td key={cIdx} className="max-w-44 truncate px-2 py-0.5">
                                {row[cIdx] ?? ""}
                              </td>
                            ))}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </div>
              )}

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("import.mode")}
                  </span>
                  <select
                    value={mode}
                    onChange={(e) => setMode(e.target.value as ImportMode)}
                    className="w-full rounded border px-2.5 py-1.5 outline-none"
                    style={inputStyle}
                  >
                    <option value="insert">{t("import.modeInsert")}</option>
                    <option value="insert_ignore">{t("import.modeIgnore")}</option>
                    {!isPostgres && <option value="replace">{t("import.modeReplace")}</option>}
                  </select>
                </label>
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("import.batchSize")}
                  </span>
                  <input
                    type="number"
                    min={1}
                    max={2000}
                    value={batchSize}
                    onChange={(e) => setBatchSize(e.target.value)}
                    className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                    style={inputStyle}
                  />
                </label>
              </div>

              <div className="flex flex-wrap gap-4">
                <label className="flex cursor-pointer items-center gap-2">
                  <input
                    type="checkbox"
                    checked={emptyAsNull}
                    onChange={(e) => setEmptyAsNull(e.target.checked)}
                  />
                  <span>{t("import.emptyAsNull")}</span>
                </label>
                <label className="flex cursor-pointer items-center gap-2">
                  <input
                    type="checkbox"
                    checked={continueOnError}
                    onChange={(e) => setContinueOnError(e.target.checked)}
                  />
                  <span>{t("import.continueOnError")}</span>
                </label>
                <label className="flex cursor-pointer items-center gap-2" style={{ color: "var(--danger)" }}>
                  <input
                    type="checkbox"
                    checked={truncateFirst}
                    onChange={(e) => setTruncateFirst(e.target.checked)}
                  />
                  <span>{t("import.truncateFirst")}</span>
                </label>
              </div>
              {truncateFirst && (
                <div
                  className="rounded border px-3 py-2 text-[11px]"
                  style={{
                    borderColor: "var(--danger)",
                    backgroundColor: "rgba(239,68,68,0.1)",
                    color: "var(--danger)",
                  }}
                >
                  {t("import.truncateWarning")}
                </div>
              )}
            </>
          )}

          {isSql && (
            <label className="flex cursor-pointer items-center gap-2">
              <input
                type="checkbox"
                checked={continueOnError}
                onChange={(e) => setContinueOnError(e.target.checked)}
              />
              <span>{t("import.continueOnError")}</span>
            </label>
          )}

          {progress && busy && (
            <div
              className="space-y-1 rounded border px-3 py-2 font-mono text-[11px]"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <div>
                {isSql
                  ? t("import.sqlProgress", {
                      stmts: progress.processed_rows,
                      bytes: formatBytes(progress.bytes_processed),
                    })
                  : t("import.progress", {
                      done: progress.processed_rows,
                      total: progress.total_rows ?? "?",
                    })}
              </div>
              <div className="h-1.5 overflow-hidden rounded bg-black/25">
                <div
                  className="h-full transition-all"
                  style={{
                    width:
                      progress.total_rows && progress.total_rows > 0
                        ? `${Math.min(
                            100,
                            Math.round(
                              ((isSql ? progress.bytes_processed : progress.processed_rows) /
                                progress.total_rows) *
                                100,
                            ),
                          )}%`
                        : "45%",
                    backgroundColor: "var(--accent)",
                  }}
                />
              </div>
            </div>
          )}

          {resultMsg && (
            <div
              className="flex items-start gap-2 rounded border px-3 py-2 break-all"
              style={{
                borderColor: resultMsg.ok ? "var(--success)" : "var(--danger)",
                backgroundColor: resultMsg.ok
                  ? "rgba(34,197,94,0.1)"
                  : "rgba(239,68,68,0.1)",
                color: resultMsg.ok ? "var(--success)" : "var(--danger)",
              }}
            >
              {resultMsg.ok && <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />}
              <span>{resultMsg.text}</span>
            </div>
          )}

          {errors.length > 0 && (
            <ul
              className="max-h-28 space-y-1 overflow-y-auto rounded border p-2 font-mono text-[11px]"
              style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
            >
              {errors.map((err, i) => (
                <li key={i} className="break-all">
                  {err}
                </li>
              ))}
            </ul>
          )}
        </div>

        <div
          className="flex items-center justify-end gap-2 border-t px-5 py-3"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          {busy ? (
            <button
              type="button"
              onClick={() => {
                void handleCancel();
              }}
              className="cursor-pointer rounded px-3.5 py-1.5 text-xs font-medium text-white"
              style={{ backgroundColor: "var(--danger)" }}
            >
              {t("import.cancel")}
            </button>
          ) : (
            <button
              type="button"
              onClick={close}
              className="cursor-pointer rounded border px-3 py-1.5 text-xs"
              style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
            >
              {t("dialog.cancel")}
            </button>
          )}
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              void handleStart();
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium disabled:opacity-50"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {busy ? t("import.importing") : t("import.start")}
          </button>
        </div>
      </div>
    </div>
  );
}
