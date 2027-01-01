import { useEffect, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Clock,
  FolderOpen,
  ListChecks,
  Loader2,
  Play,
  Plus,
  Save,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type TaskProfile,
  type TaskProfileKind,
  type TaskRun,
  clearTaskRuns,
  deleteTaskProfile,
  formatIpcError,
  listTaskProfiles,
  listTaskRuns,
  runTaskProfile,
  saveTaskProfile,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

const TASK_KINDS: TaskProfileKind[] = [
  "export_table",
  "export_query",
  "export_sql_dump",
  "schema_diff",
  "data_diff",
];

function defaultConfigForKind(kind: TaskProfileKind, connectionId?: string): Record<string, unknown> {
  const cid = connectionId ?? "";
  switch (kind) {
    case "export_table":
      return { connection_id: cid, database: "", schema: "", table: "", format: "csv", output_path: "" };
    case "export_query":
      return { connection_id: cid, database: "", schema: "", sql: "SELECT * FROM ", format: "csv", output_path: "" };
    case "export_sql_dump":
      return { connection_id: cid, database: "", schema: "", tables: [], include_ddl: true, include_data: true, output_path: "" };
    case "schema_diff":
      return { source_connection_id: cid, source_database: "", source_schema: "", target_connection_id: cid, target_database: "", target_schema: "" };
    case "data_diff":
      return { source_connection_id: cid, source_database: "", source_schema: "", source_table: "", target_connection_id: cid, target_database: "", target_schema: "", target_table: "" };
  }
}

export function TaskProfilesModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.taskProfilesModalOpen);
  const draft = useWorkbenchStore((s) => s.taskProfileDraft);
  const close = useWorkbenchStore((s) => s.closeTaskProfilesModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [profiles, setProfiles] = useState<TaskProfile[]>([]);
  const [runs, setRuns] = useState<TaskRun[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [checkedIds, setCheckedIds] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Editable form state
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<TaskProfileKind>("export_table");
  const [description, setDescription] = useState("");
  const [cfg, setCfg] = useState<Record<string, unknown>>(defaultConfigForKind("export_table"));

  const reload = async (focusProfileId?: string | null) => {
    setLoading(true);
    try {
      const list = await listTaskProfiles();
      setProfiles(list);
      const pid = focusProfileId ?? selectedId;
      const runList = await listTaskRuns(pid ?? null, 40);
      setRuns(runList);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (!open) return;
    setError(null);
    setCheckedIds([]);
    if (draft) {
      setEditingId(null);
      setSelectedId(null);
      setName(draft.name ?? "");
      setKind(draft.kind);
      setDescription("");
      setCfg(draft.config ?? defaultConfigForKind(draft.kind, connections[0]?.id));
    } else {
      setEditingId(null);
      setSelectedId(null);
      setName("");
      setKind("export_table");
      setDescription("");
      setCfg(defaultConfigForKind("export_table", connections[0]?.id));
    }
    void reload(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, draft]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  if (!open) return null;

  const selectProfile = (p: TaskProfile) => {
    setSelectedId(p.id);
    setEditingId(p.id);
    setName(p.name);
    setKind(p.kind);
    setDescription(p.description);
    setError(null);
    try {
      const parsed = JSON.parse(p.config_json) as Record<string, unknown>;
      setCfg(parsed && typeof parsed === "object" ? parsed : {});
    } catch {
      setCfg({});
    }
    void listTaskRuns(p.id, 40).then(setRuns).catch(() => {});
  };

  const handleNew = () => {
    setSelectedId(null);
    setEditingId(null);
    setName("");
    setKind("export_table");
    setDescription("");
    setCfg(defaultConfigForKind("export_table", connections[0]?.id));
    setError(null);
    void listTaskRuns(null, 40).then(setRuns).catch(() => {});
  };

  const setField = (key: string, value: unknown) => {
    setCfg((prev) => ({ ...prev, [key]: value }));
  };

  const strField = (key: string): string => {
    const v = cfg[key];
    return typeof v === "string" ? v : "";
  };

  const pickOutputFile = async () => {
    const ext = kind === "export_sql_dump" ? "sql" : strField("format") || "csv";
    const path = await save({
      defaultPath: `dbcat-task.${ext}`,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (path) setField("output_path", path);
  };

  const handleSave = async () => {
    if (!name.trim()) {
      setError(t("tasks.nameRequired"));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const saved = await saveTaskProfile({
        id: editingId,
        name: name.trim(),
        kind,
        description: description.trim(),
        config_json: JSON.stringify(cfg),
      });
      pushToast("success", t("tasks.savedToast"));
      setSelectedId(saved.id);
      setEditingId(saved.id);
      await reload(saved.id);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async (id: string) => {
    setError(null);
    try {
      await deleteTaskProfile(id);
      setCheckedIds((prev) => prev.filter((x) => x !== id));
      if (selectedId === id) handleNew();
      await reload(null);
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleRunOne = async (id: string) => {
    setRunning(true);
    setError(null);
    try {
      const run = await runTaskProfile(id);
      if (run.status === "success") {
        pushToast("success", `${t("tasks.runDone")}: ${run.summary || `${run.duration_ms}ms`}`);
      } else {
        pushToast("error", `${t("tasks.runFailed")}: ${run.error_message ?? run.status}`);
      }
      await reload(id);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setRunning(false);
    }
  };

  const handleRunBatch = async () => {
    if (checkedIds.length === 0) return;
    setRunning(true);
    setError(null);
    let ok = 0;
    let fail = 0;
    for (const id of checkedIds) {
      try {
        const run = await runTaskProfile(id);
        if (run.status === "success") ok += 1;
        else fail += 1;
      } catch {
        fail += 1;
      }
    }
    pushToast(
      fail > 0 ? "warn" : "success",
      t("tasks.batchSummary", { ok, fail }),
    );
    await reload(selectedId);
    setRunning(false);
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  const isDiff = kind === "schema_diff" || kind === "data_diff";

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex h-[82vh] w-full max-w-5xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        {/* Header */}
        <div
          className="flex shrink-0 items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <ListChecks className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("tasks.title")}</h2>
          </div>
          <div className="flex items-center gap-2">
            {checkedIds.length > 0 && (
              <button
                type="button"
                disabled={running}
                onClick={() => void handleRunBatch()}
                className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1 text-xs font-medium disabled:opacity-50"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                {t("tasks.runBatch", { count: checkedIds.length })}
              </button>
            )}
            <button
              type="button"
              onClick={close}
              className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded"
              style={{ color: "var(--text-secondary)" }}
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* Body */}
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left saved list */}
          <aside
            className="flex w-72 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
          >
            <div className="flex items-center justify-between border-b px-3 py-2" style={{ borderColor: "var(--border-subtle)" }}>
              <span className="text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-muted)" }}>
                {t("tasks.savedList")} ({profiles.length})
              </span>
              <button
                type="button"
                onClick={handleNew}
                className="flex cursor-pointer items-center gap-1 rounded px-2 py-0.5 text-[11px] font-medium"
                style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
              >
                <Plus className="h-3 w-3" />
                {t("tasks.newBtn")}
              </button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-2 space-y-1">
              {loading && profiles.length === 0 ? (
                <div className="flex items-center justify-center py-8 text-xs" style={{ color: "var(--text-muted)" }}>
                  <Loader2 className="h-4 w-4 animate-spin" />
                </div>
              ) : profiles.length === 0 ? (
                <div className="px-2 py-6 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                  {t("tasks.empty")}
                </div>
              ) : (
                profiles.map((p) => {
                  const active = selectedId === p.id;
                  const checked = checkedIds.includes(p.id);
                  return (
                    <div
                      key={p.id}
                      onClick={() => selectProfile(p)}
                      className="dbcat-row-hover flex cursor-pointer items-start gap-2 rounded-md border px-2.5 py-2 text-xs"
                      style={{
                        borderColor: active ? "var(--accent)" : "transparent",
                        backgroundColor: active ? "var(--accent-soft)" : "transparent",
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => {
                          setCheckedIds((prev) =>
                            e.target.checked ? [...prev, p.id] : prev.filter((x) => x !== p.id),
                          );
                        }}
                        className="mt-0.5"
                      />
                      <div className="min-w-0 flex-1">
                        <div className="truncate font-medium" style={{ color: "var(--text-primary)" }}>
                          {p.name}
                        </div>
                        <div className="mt-0.5 flex items-center gap-1.5 text-[10px]" style={{ color: "var(--text-muted)" }}>
                          <span className="rounded px-1 py-0.2 font-mono" style={{ backgroundColor: "var(--bg-canvas)" }}>
                            {p.kind}
                          </span>
                          {p.last_status === "success" && <CheckCircle2 className="h-3 w-3" style={{ color: "var(--success)" }} />}
                          {p.last_status === "error" && <XCircle className="h-3 w-3" style={{ color: "var(--danger)" }} />}
                        </div>
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          </aside>

          {/* Right editor + history */}
          <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4 space-y-4 text-xs">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label className="block">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("tasks.name")}
                </span>
                <input
                  type="text"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  className="w-full rounded border px-2.5 py-1.5 outline-none"
                  style={inputStyle}
                />
              </label>
              <label className="block">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("tasks.kind")}
                </span>
                <select
                  value={kind}
                  onChange={(e) => {
                    const next = e.target.value as TaskProfileKind;
                    setKind(next);
                    setCfg(defaultConfigForKind(next, connections[0]?.id));
                  }}
                  className="w-full rounded border px-2.5 py-1.5 outline-none"
                  style={inputStyle}
                >
                  {TASK_KINDS.map((k) => (
                    <option key={k} value={k}>
                      {t(`tasks.kind.${k}` as const)}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            <label className="block">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("tasks.description")}
              </span>
              <input
                type="text"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 outline-none"
                style={inputStyle}
              />
            </label>

            {/* Kind-specific config fields */}
            {!isDiff ? (
              <div className="space-y-3 rounded-lg border p-3" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.connection")}</span>
                    <select
                      value={strField("connection_id")}
                      onChange={(e) => setField("connection_id", e.target.value)}
                      className="w-full rounded border px-2 py-1.5 outline-none"
                      style={inputStyle}
                    >
                      <option value="">—</option>
                      {connections.map((c) => (
                        <option key={c.id} value={c.id}>{c.name} ({c.db_type})</option>
                      ))}
                    </select>
                  </label>
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.database")}</span>
                    <input
                      type="text"
                      value={strField("database")}
                      onChange={(e) => setField("database", e.target.value)}
                      className="w-full rounded border px-2 py-1.5 font-mono outline-none"
                      style={inputStyle}
                    />
                  </label>
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.schema")}</span>
                    <input
                      type="text"
                      value={strField("schema")}
                      onChange={(e) => setField("schema", e.target.value)}
                      placeholder="optional"
                      className="w-full rounded border px-2 py-1.5 font-mono outline-none"
                      style={inputStyle}
                    />
                  </label>
                </div>

                {kind === "export_table" && (
                  <div className="grid grid-cols-2 gap-3">
                    <label className="block">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.table")}</span>
                      <input type="text" value={strField("table")} onChange={(e) => setField("table", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                    </label>
                    <label className="block">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.format")}</span>
                      <select value={strField("format") || "csv"} onChange={(e) => setField("format", e.target.value)} className="w-full rounded border px-2 py-1.5 outline-none" style={inputStyle}>
                        {["csv", "json", "ndjson", "xlsx", "sql"].map((f) => <option key={f} value={f}>{f.toUpperCase()}</option>)}
                      </select>
                    </label>
                  </div>
                )}

                {kind === "export_query" && (
                  <>
                    <label className="block">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>SQL</span>
                      <textarea rows={3} value={strField("sql")} onChange={(e) => setField("sql", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                    </label>
                    <label className="block max-w-44">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.format")}</span>
                      <select value={strField("format") || "csv"} onChange={(e) => setField("format", e.target.value)} className="w-full rounded border px-2 py-1.5 outline-none" style={inputStyle}>
                        {["csv", "json", "ndjson", "xlsx", "sql"].map((f) => <option key={f} value={f}>{f.toUpperCase()}</option>)}
                      </select>
                    </label>
                  </>
                )}

                {kind === "export_sql_dump" && (
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.tablesCsv")}</span>
                    <input
                      type="text"
                      value={Array.isArray(cfg.tables) ? (cfg.tables as string[]).join(", ") : ""}
                      onChange={(e) =>
                        setField(
                          "tables",
                          e.target.value
                            .split(",")
                            .map((s) => s.trim())
                            .filter(Boolean),
                        )
                      }
                      className="w-full rounded border px-2 py-1.5 font-mono outline-none"
                      style={inputStyle}
                    />
                  </label>
                )}

                <div className="flex items-end gap-2">
                  <label className="min-w-0 flex-1">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("tasks.outputPath")}</span>
                    <input type="text" value={strField("output_path")} onChange={(e) => setField("output_path", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  </label>
                  <button
                    type="button"
                    onClick={() => void pickOutputFile()}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5"
                    style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    {t("export.chooseFile")}
                  </button>
                </div>
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-3 rounded-lg border p-3 sm:grid-cols-2" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                <div className="space-y-2">
                  <div className="font-semibold" style={{ color: "var(--text-primary)" }}>{t("tasks.source")}</div>
                  <select value={strField("source_connection_id")} onChange={(e) => setField("source_connection_id", e.target.value)} className="w-full rounded border px-2 py-1.5 outline-none" style={inputStyle}>
                    <option value="">—</option>
                    {connections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
                  </select>
                  <input type="text" placeholder={t("tasks.database")} value={strField("source_database")} onChange={(e) => setField("source_database", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  <input type="text" placeholder={`${t("tasks.schema")} (optional)`} value={strField("source_schema")} onChange={(e) => setField("source_schema", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  {kind === "data_diff" && (
                    <input type="text" placeholder={t("tasks.table")} value={strField("source_table")} onChange={(e) => setField("source_table", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  )}
                </div>
                <div className="space-y-2">
                  <div className="font-semibold" style={{ color: "var(--text-primary)" }}>{t("tasks.target")}</div>
                  <select value={strField("target_connection_id")} onChange={(e) => setField("target_connection_id", e.target.value)} className="w-full rounded border px-2 py-1.5 outline-none" style={inputStyle}>
                    <option value="">—</option>
                    {connections.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
                  </select>
                  <input type="text" placeholder={t("tasks.database")} value={strField("target_database")} onChange={(e) => setField("target_database", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  <input type="text" placeholder={`${t("tasks.schema")} (optional)`} value={strField("target_schema")} onChange={(e) => setField("target_schema", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  {kind === "data_diff" && (
                    <input type="text" placeholder={t("tasks.table")} value={strField("target_table")} onChange={(e) => setField("target_table", e.target.value)} className="w-full rounded border px-2 py-1.5 font-mono outline-none" style={inputStyle} />
                  )}
                </div>
              </div>
            )}

            {error && (
              <div className="rounded border px-3 py-2 break-all" style={{ borderColor: "var(--danger)", backgroundColor: "rgba(239,68,68,0.1)", color: "var(--danger)" }}>
                {error}
              </div>
            )}

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSave()}
                className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 font-medium disabled:opacity-50"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
                {t("tasks.saveBtn")}
              </button>
              {editingId && (
                <>
                  <button
                    type="button"
                    disabled={running}
                    onClick={() => void handleRunOne(editingId)}
                    className="flex cursor-pointer items-center gap-1.5 rounded border px-3 py-1.5 font-medium disabled:opacity-50"
                    style={{ borderColor: "var(--accent)", color: "var(--accent)" }}
                  >
                    {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                    {t("tasks.runNow")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleDelete(editingId)}
                    className="ml-auto flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5"
                    style={{ borderColor: "var(--border-subtle)", color: "var(--danger)" }}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    {t("tasks.deleteBtn")}
                  </button>
                </>
              )}
            </div>

            {/* Run history */}
            <div className="space-y-2 border-t pt-3" style={{ borderColor: "var(--border-subtle)" }}>
              <div className="flex items-center justify-between">
                <span className="flex items-center gap-1.5 font-semibold" style={{ color: "var(--text-secondary)" }}>
                  <Clock className="h-3.5 w-3.5" />
                  {t("tasks.history")} ({runs.length})
                </span>
                {runs.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      void clearTaskRuns(selectedId).then(() => reload(selectedId));
                    }}
                    className="cursor-pointer text-[11px] opacity-80 hover:opacity-100"
                    style={{ color: "var(--text-muted)" }}
                  >
                    {t("tasks.clearHistory")}
                  </button>
                )}
              </div>
              {runs.length === 0 ? (
                <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("tasks.noHistory")}
                </p>
              ) : (
                <div className="max-h-48 overflow-auto rounded border divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                  {runs.map((r) => (
                    <div key={r.id} className="flex items-start justify-between gap-2 px-3 py-1.5 text-[11px]" style={{ borderColor: "var(--border-subtle)" }}>
                      <div className="min-w-0 flex-1">
                        <span
                          className="mr-2 rounded px-1.5 py-0.2 font-mono text-[10px]"
                          style={{
                            backgroundColor: r.status === "success" ? "rgba(34,197,94,0.15)" : "rgba(239,68,68,0.15)",
                            color: r.status === "success" ? "var(--success)" : "var(--danger)",
                          }}
                        >
                          {r.status}
                        </span>
                        <span className="font-mono" style={{ color: "var(--text-primary)" }}>
                          {r.summary || r.error_message || "—"}
                        </span>
                      </div>
                      <span className="shrink-0 font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                        {r.duration_ms}ms
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
