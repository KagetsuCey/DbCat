import { useEffect, useState } from "react";
import { save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, Download, Loader2, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type ExportFormat,
  type TransferProgress,
  cancelTransfer,
  exportDatabaseSql,
  exportQuery,
  exportTable,
  formatIpcError,
  isTauriRuntime,
  listDatabaseObjects,
  onTransferProgress,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function defaultExt(format: ExportFormat): string {
  switch (format) {
    case "csv":
      return "csv";
    case "json":
      return "json";
    case "ndjson":
      return "ndjson";
    case "xlsx":
      return "xlsx";
    case "sql":
      return "sql";
  }
}

export function ExportModal() {
  const { t } = useI18n();
  const target = useWorkbenchStore((s) => s.exportModal);
  const close = useWorkbenchStore((s) => s.closeExportModal);
  const openTaskProfilesModal = useWorkbenchStore((s) => s.openTaskProfilesModal);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);

  const [format, setFormat] = useState<ExportFormat>("csv");
  const [csvDelimiter, setCsvDelimiter] = useState(",");
  const [includeHeader, setIncludeHeader] = useState(true);
  const [csvBom, setCsvBom] = useState(true);
  const [nullString, setNullString] = useState("");
  const [jsonPretty, setJsonPretty] = useState(true);
  const [includeDdl, setIncludeDdl] = useState(true);
  const [includeData, setIncludeData] = useState(true);
  const [dropTable, setDropTable] = useState(true);
  const [disableFk, setDisableFk] = useState(true);
  const [batchSize, setBatchSize] = useState("200");
  const [selectedTables, setSelectedTables] = useState<Record<string, boolean>>({});
  const [dbTables, setDbTables] = useState<string[]>([]);
  const [outputPath, setOutputPath] = useState("");

  const [busy, setBusy] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState<string | null>(null);
  const [progress, setProgress] = useState<TransferProgress | null>(null);
  const [resultMsg, setResultMsg] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    if (!target) return;
    setFormat(target.kind === "database" ? "sql" : "csv");
    setOutputPath("");
    setBusy(false);
    setActiveTaskId(null);
    setProgress(null);
    setResultMsg(null);
    if (target.kind === "database") {
      if (target.tables.length > 0) {
        setDbTables(target.tables);
        const init: Record<string, boolean> = {};
        for (const tbl of target.tables) init[tbl] = true;
        setSelectedTables(init);
      } else {
        setDbTables([]);
        setSelectedTables({});
        void listDatabaseObjects(target.connectionId, target.database, target.schema ?? null)
          .then((objs) => {
            const names = objs.tables.map((tbl) => tbl.name);
            setDbTables(names);
            const init: Record<string, boolean> = {};
            for (const tbl of names) init[tbl] = true;
            setSelectedTables(init);
          })
          .catch(() => {
            // user can still inspect error on export
          });
      }
    } else {
      setDbTables([]);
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

  if (!target) return null;

  const isDatabase = target.kind === "database";
  const isQuery = target.kind === "query";

  const availableFormats: ExportFormat[] = isDatabase
    ? ["sql"]
    : isQuery
      ? ["csv", "json", "ndjson", "xlsx"]
      : ["csv", "json", "ndjson", "xlsx", "sql"];

  const title =
    target.kind === "table"
      ? t("export.titleTable", { table: target.table })
      : target.kind === "query"
        ? t("export.titleQuery")
        : t("export.titleDatabase", { database: target.database });

  const pickOutput = async () => {
    if (!isTauriRuntime()) return;
    const ext = defaultExt(format);
    const baseName =
      target.kind === "table"
        ? target.table
        : target.kind === "database"
          ? target.database
          : "query_result";
    const selected = await saveFileDialog({
      defaultPath: `${baseName}.${ext}`,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (selected) setOutputPath(selected);
  };

  const handleStart = async () => {
    if (!outputPath.trim()) {
      await pickOutput();
      return;
    }
    const taskId = `exp-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    setActiveTaskId(taskId);
    setBusy(true);
    setResultMsg(null);
    setProgress(null);

    const options = {
      format,
      csv_delimiter: csvDelimiter,
      include_header: includeHeader,
      csv_bom: csvBom,
      null_string: nullString,
      include_ddl: includeDdl,
      include_data: includeData,
      drop_table: dropTable,
      disable_fk_checks: disableFk,
      batch_size: Math.max(1, Math.min(2000, Number.parseInt(batchSize, 10) || 200)),
      json_pretty: jsonPretty,
    };

    try {
      let res;
      if (target.kind === "table") {
        res = await exportTable({
          connectionId: target.connectionId,
          database: target.database,
          schema: target.schema ?? null,
          table: target.table,
          filters: target.filters ?? null,
          sort: target.sort ?? null,
          options,
          outputPath: outputPath.trim(),
          taskId,
        });
      } else if (target.kind === "query") {
        res = await exportQuery({
          connectionId: target.connectionId,
          database: target.database ?? null,
          schema: target.schema ?? null,
          sql: target.sql,
          options,
          outputPath: outputPath.trim(),
          taskId,
        });
      } else {
        const chosen = dbTables.filter((tbl) => selectedTables[tbl]);
        res = await exportDatabaseSql({
          connectionId: target.connectionId,
          database: target.database,
          schema: target.schema ?? null,
          tables: chosen,
          options,
          outputPath: outputPath.trim(),
          taskId,
        });
      }

      if (res.cancelled) {
        setResultMsg({ ok: false, text: t("export.cancelled", { rows: res.processed_rows }) });
      } else {
        setResultMsg({
          ok: true,
          text: t("export.done", {
            rows: res.processed_rows,
            bytes: formatBytes(res.bytes_written),
            ms: res.duration_ms,
          }),
        });
        addLogKey("info", "logs.exportDone", {
          rows: res.processed_rows,
          bytes: res.bytes_written,
          path: res.output_path,
        });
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
        className="dbcat-modal flex max-h-[88vh] w-full max-w-lg flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Download className="h-4 w-4" style={{ color: "var(--accent)" }} />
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
          {!isDatabase && (
            <label className="block">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("export.format")}
              </span>
              <div className="flex flex-wrap gap-1.5">
                {availableFormats.map((fmt) => (
                  <button
                    key={fmt}
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setFormat(fmt);
                      if (outputPath) {
                        setOutputPath(outputPath.replace(/\.[^.\\/]+$/, `.${defaultExt(fmt)}`));
                      }
                    }}
                    className="cursor-pointer rounded border px-3 py-1 font-mono text-xs uppercase"
                    style={{
                      borderColor: format === fmt ? "var(--accent)" : "var(--border-subtle)",
                      backgroundColor: format === fmt ? "var(--accent-soft)" : "var(--bg-elevated)",
                      color: format === fmt ? "var(--accent)" : "var(--text-primary)",
                    }}
                  >
                    {fmt}
                  </button>
                ))}
              </div>
            </label>
          )}

          {isDatabase && (
            <div>
              <div className="mb-1.5 flex items-center justify-between">
                <span style={{ color: "var(--text-secondary)" }}>{t("export.tablesLabel")}</span>
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      const next: Record<string, boolean> = {};
                      for (const tbl of dbTables) next[tbl] = true;
                      setSelectedTables(next);
                    }}
                    className="cursor-pointer underline"
                    style={{ color: "var(--accent)" }}
                  >
                    {t("export.selectAll")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setSelectedTables({})}
                    className="cursor-pointer underline"
                    style={{ color: "var(--text-muted)" }}
                  >
                    {t("export.selectNone")}
                  </button>
                </div>
              </div>
              <div
                className="grid max-h-36 grid-cols-2 gap-1 overflow-y-auto rounded border p-2"
                style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
              >
                {dbTables.map((tbl) => (
                  <label key={tbl} className="flex cursor-pointer items-center gap-1.5 font-mono">
                    <input
                      type="checkbox"
                      checked={Boolean(selectedTables[tbl])}
                      onChange={(e) =>
                        setSelectedTables((prev) => ({ ...prev, [tbl]: e.target.checked }))
                      }
                    />
                    <span className="truncate">{tbl}</span>
                  </label>
                ))}
              </div>
            </div>
          )}

          {format === "csv" && (
            <div className="space-y-2.5">
              <div className="grid grid-cols-2 gap-3">
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("export.csvDelimiter")}
                  </span>
                  <select
                    value={csvDelimiter}
                    onChange={(e) => setCsvDelimiter(e.target.value)}
                    className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                    style={inputStyle}
                  >
                    <option value=",">, (Comma)</option>
                    <option value=";">; (Semicolon)</option>
                    <option value="\t">\t (Tab)</option>
                    <option value="|">| (Pipe)</option>
                  </select>
                </label>
                <label>
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("export.nullString")}
                  </span>
                  <input
                    type="text"
                    value={nullString}
                    onChange={(e) => setNullString(e.target.value)}
                    placeholder='""'
                    className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                    style={inputStyle}
                  />
                </label>
              </div>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={includeHeader}
                  onChange={(e) => setIncludeHeader(e.target.checked)}
                />
                <span>{t("export.includeHeader")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={csvBom}
                  onChange={(e) => setCsvBom(e.target.checked)}
                />
                <span>{t("export.csvBom")}</span>
              </label>
            </div>
          )}

          {format === "json" && (
            <label className="flex cursor-pointer items-center gap-2">
              <input
                type="checkbox"
                checked={jsonPretty}
                onChange={(e) => setJsonPretty(e.target.checked)}
              />
              <span>{t("export.jsonPretty")}</span>
            </label>
          )}

          {format === "xlsx" && (
            <label className="flex cursor-pointer items-center gap-2">
              <input
                type="checkbox"
                checked={includeHeader}
                onChange={(e) => setIncludeHeader(e.target.checked)}
              />
              <span>{t("export.includeHeader")}</span>
            </label>
          )}

          {format === "sql" && (
            <div className="space-y-2">
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={includeDdl}
                  onChange={(e) => setIncludeDdl(e.target.checked)}
                />
                <span>{t("export.includeDdl")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={dropTable}
                  onChange={(e) => setDropTable(e.target.checked)}
                />
                <span>{t("export.dropTable")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={includeData}
                  onChange={(e) => setIncludeData(e.target.checked)}
                />
                <span>{t("export.includeData")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  checked={disableFk}
                  onChange={(e) => setDisableFk(e.target.checked)}
                />
                <span>{t("export.disableFk")}</span>
              </label>
              <label className="block max-w-44">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("export.batchSize")}
                </span>
                <input
                  type="number"
                  min={1}
                  max={2000}
                  value={batchSize}
                  onChange={(e) => setBatchSize(e.target.value)}
                  className="w-full rounded border px-2.5 py-1 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
            </div>
          )}

          <div>
            <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
              {t("export.outputFile")}
            </span>
            <div className="flex gap-2">
              <input
                type="text"
                value={outputPath}
                onChange={(e) => setOutputPath(e.target.value)}
                className="min-w-0 flex-1 rounded border px-2.5 py-1.5 font-mono outline-none"
                style={inputStyle}
              />
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  void pickOutput();
                }}
                className="cursor-pointer rounded border px-3 py-1.5"
                style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
              >
                {t("export.chooseFile")}
              </button>
            </div>
          </div>

          {progress && (busy || !resultMsg) && (
            <div
              className="space-y-1 rounded border px-3 py-2 font-mono text-[11px]"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <div>
                {t("export.progress", {
                  rows: progress.processed_rows,
                  bytes: formatBytes(progress.bytes_processed),
                })}
                {progress.current_item ? ` · ${progress.current_item}` : ""}
              </div>
              <div className="h-1.5 overflow-hidden rounded bg-black/25">
                <div
                  className="h-full transition-all"
                  style={{
                    width: progress.done ? "100%" : "60%",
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
        </div>

        <div
          className="flex items-center justify-between gap-2 border-t px-5 py-3"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              if (!target) return;
              const kind =
                target.kind === "table"
                  ? "export_table"
                  : target.kind === "query"
                    ? "export_query"
                    : "export_sql_dump";
              const config: Record<string, unknown> =
                target.kind === "table"
                  ? {
                      connection_id: target.connectionId,
                      database: target.database,
                      schema: target.schema ?? "",
                      table: target.table,
                      format,
                      output_path: outputPath.trim(),
                    }
                  : target.kind === "query"
                    ? {
                        connection_id: target.connectionId,
                        database: target.database ?? "",
                        schema: target.schema ?? "",
                        sql: target.sql,
                        format,
                        output_path: outputPath.trim(),
                      }
                    : {
                        connection_id: target.connectionId,
                        database: target.database,
                        schema: target.schema ?? "",
                        tables: Object.entries(selectedTables)
                          .filter(([, v]) => v)
                          .map(([k]) => k),
                        include_ddl: includeDdl,
                        include_data: includeData,
                        output_path: outputPath.trim(),
                      };
              const suggestedName =
                target.kind === "table"
                  ? `Export ${target.table}`
                  : target.kind === "database"
                    ? `Dump ${target.database}`
                    : "Export Query";
              close();
              openTaskProfilesModal({ kind, name: suggestedName, config });
            }}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs disabled:opacity-50"
            style={{ borderColor: "var(--border-subtle)", color: "var(--accent)" }}
          >
            {t("tasks.saveAsProfile")}
          </button>
          <div className="flex items-center gap-2">
          {busy ? (
            <button
              type="button"
              onClick={() => {
                void handleCancel();
              }}
              className="cursor-pointer rounded px-3.5 py-1.5 text-xs font-medium text-white"
              style={{ backgroundColor: "var(--danger)" }}
            >
              {t("export.cancel")}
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
            {busy ? t("export.exporting") : t("export.start")}
          </button>
          </div>
        </div>
      </div>
    </div>
  );
}
