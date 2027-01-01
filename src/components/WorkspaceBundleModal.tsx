import { useEffect, useState } from "react";
import { open as openFileDialog, save } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Download,
  FolderOpen,
  Loader2,
  Lock,
  ShieldCheck,
  Upload,
  X,
} from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type WorkspaceBundlePreview,
  exportWorkspaceBundle,
  formatIpcError,
  importWorkspaceBundle,
  previewWorkspaceBundle,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function WorkspaceBundleModal() {
  const { t } = useI18n();
  const isOpen = useWorkbenchStore((s) => s.workspaceBundleModalOpen);
  const close = useWorkbenchStore((s) => s.closeWorkspaceBundleModal);
  const loadUnlockedData = useWorkbenchStore((s) => s.loadUnlockedData);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [tab, setTab] = useState<"export" | "import">("export");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  // Export state
  const [expMode, setExpMode] = useState<"sanitized" | "encrypted">("sanitized");
  const [expPass, setExpPass] = useState("");
  const [expPassConfirm, setExpPassConfirm] = useState("");
  const [expConns, setExpConns] = useState(true);
  const [expSnippets, setExpSnippets] = useState(true);
  const [expTasks, setExpTasks] = useState(true);
  const [expSettings, setExpSettings] = useState(true);
  const [expPath, setExpPath] = useState("");

  // Import state
  const [impPath, setImpPath] = useState("");
  const [impPass, setImpPass] = useState("");
  const [impStrategy, setImpStrategy] = useState<"skip" | "overwrite">("skip");
  const [preview, setPreview] = useState<WorkspaceBundlePreview | null>(null);

  useEffect(() => {
    if (!isOpen) return;
    setError(null);
    setStatusMsg(null);
    setPreview(null);
    setExpPass("");
    setExpPassConfirm("");
    setImpPass("");
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isOpen, close]);

  if (!isOpen) return null;

  const pickExportPath = async () => {
    const path = await save({
      defaultPath: expMode === "encrypted" ? "dbcat-backup.enc.json" : "dbcat-config.json",
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (path) setExpPath(path);
  };

  const pickImportPath = async () => {
    const path = await openFileDialog({
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (typeof path === "string") {
      setImpPath(path);
      setPreview(null);
    }
  };

  const handleExport = async () => {
    setError(null);
    setStatusMsg(null);
    if (!expPath.trim()) {
      setError(t("bundle.pathRequired"));
      return;
    }
    if (expMode === "encrypted" && expPass !== expPassConfirm) {
      setError(t("security.mismatch"));
      return;
    }
    setBusy(true);
    try {
      const res = await exportWorkspaceBundle({
        output_path: expPath.trim(),
        mode: expMode,
        passphrase: expMode === "encrypted" ? expPass : null,
        include_connections: expConns,
        include_snippets: expSnippets,
        include_task_profiles: expTasks,
        include_settings: expSettings,
      });
      setExpPass("");
      setExpPassConfirm("");
      setStatusMsg(
        t("bundle.exportSuccess", {
          conns: res.connections_count,
          snippets: res.snippets_count,
          tasks: res.task_profiles_count,
          bytes: res.bytes_written,
        }),
      );
      pushToast("success", t("bundle.exportToast"));
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePreview = async () => {
    setError(null);
    setStatusMsg(null);
    if (!impPath.trim()) {
      setError(t("bundle.pathRequired"));
      return;
    }
    setBusy(true);
    try {
      const prev = await previewWorkspaceBundle(impPath.trim(), impPass || null);
      setPreview(prev);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleImport = async () => {
    setError(null);
    setStatusMsg(null);
    setBusy(true);
    try {
      const res = await importWorkspaceBundle({
        input_path: impPath.trim(),
        passphrase: impPass || null,
        conflict_strategy: impStrategy,
      });
      setImpPass("");
      await loadUnlockedData();
      setStatusMsg(
        t("bundle.importSuccess", {
          conns: res.connections_imported,
          snippets: res.snippets_imported,
          tasks: res.task_profiles_imported,
          skipped: res.skipped,
        }),
      );
      pushToast("success", t("bundle.importToast"));
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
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
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex w-full max-w-xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div className="flex items-center justify-between border-b px-5 py-3.5" style={{ borderColor: "var(--border-subtle)" }}>
          <div className="flex items-center gap-2">
            <ShieldCheck className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("bundle.title")}</h2>
          </div>
          <button
            type="button"
            onClick={close}
            className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex gap-1 border-b px-5 py-2 text-xs" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
          {(["export", "import"] as const).map((k) => (
            <button
              key={k}
              type="button"
              onClick={() => {
                setTab(k);
                setError(null);
                setStatusMsg(null);
              }}
              className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 font-medium"
              style={{
                backgroundColor: tab === k ? "var(--bg-surface)" : "transparent",
                color: tab === k ? "var(--accent)" : "var(--text-secondary)",
              }}
            >
              {k === "export" ? <Download className="h-3.5 w-3.5" /> : <Upload className="h-3.5 w-3.5" />}
              {k === "export" ? t("bundle.tabExport") : t("bundle.tabImport")}
            </button>
          ))}
        </div>

        <div className="space-y-4 p-5 text-xs">
          {tab === "export" ? (
            <>
              <div className="grid grid-cols-2 gap-2">
                {(["sanitized", "encrypted"] as const).map((m) => (
                  <button
                    key={m}
                    type="button"
                    onClick={() => setExpMode(m)}
                    className="flex cursor-pointer flex-col items-start rounded-lg border p-3 text-left"
                    style={{
                      borderColor: expMode === m ? "var(--accent)" : "var(--border-subtle)",
                      backgroundColor: expMode === m ? "var(--accent-soft)" : "var(--bg-elevated)",
                    }}
                  >
                    <span className="flex items-center gap-1.5 font-semibold" style={{ color: "var(--text-primary)" }}>
                      {m === "encrypted" ? <Lock className="h-3.5 w-3.5" /> : <ShieldCheck className="h-3.5 w-3.5" />}
                      {m === "sanitized" ? t("bundle.modeSanitized") : t("bundle.modeEncrypted")}
                    </span>
                    <span className="mt-1 text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {m === "sanitized" ? t("bundle.modeSanitizedHint") : t("bundle.modeEncryptedHint")}
                    </span>
                  </button>
                ))}
              </div>

              <div className="grid grid-cols-2 gap-2">
                <label className="flex cursor-pointer items-center gap-2">
                  <input type="checkbox" checked={expConns} onChange={(e) => setExpConns(e.target.checked)} />
                  {t("bundle.includeConns")}
                </label>
                <label className="flex cursor-pointer items-center gap-2">
                  <input type="checkbox" checked={expSnippets} onChange={(e) => setExpSnippets(e.target.checked)} />
                  {t("bundle.includeSnippets")}
                </label>
                <label className="flex cursor-pointer items-center gap-2">
                  <input type="checkbox" checked={expTasks} onChange={(e) => setExpTasks(e.target.checked)} />
                  {t("bundle.includeTasks")}
                </label>
                <label className="flex cursor-pointer items-center gap-2">
                  <input type="checkbox" checked={expSettings} onChange={(e) => setExpSettings(e.target.checked)} />
                  {t("bundle.includeSettings")}
                </label>
              </div>

              {expMode === "encrypted" && (
                <div className="grid grid-cols-2 gap-2">
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.passphrase")}</span>
                    <input type="password" value={expPass} onChange={(e) => setExpPass(e.target.value)} className="w-full rounded border px-2.5 py-1.5 outline-none" style={inputStyle} />
                  </label>
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.confirmPassphrase")}</span>
                    <input type="password" value={expPassConfirm} onChange={(e) => setExpPassConfirm(e.target.value)} className="w-full rounded border px-2.5 py-1.5 outline-none" style={inputStyle} />
                  </label>
                </div>
              )}

              <div className="flex items-end gap-2">
                <label className="min-w-0 flex-1">
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.outputFile")}</span>
                  <input type="text" value={expPath} onChange={(e) => setExpPath(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                </label>
                <button
                  type="button"
                  onClick={() => void pickExportPath()}
                  className="flex cursor-pointer items-center gap-1 rounded border px-3 py-1.5"
                  style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  {t("export.chooseFile")}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="flex items-end gap-2">
                <label className="min-w-0 flex-1">
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.inputFile")}</span>
                  <input type="text" value={impPath} onChange={(e) => setImpPath(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                </label>
                <button
                  type="button"
                  onClick={() => void pickImportPath()}
                  className="flex cursor-pointer items-center gap-1 rounded border px-3 py-1.5"
                  style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  {t("export.chooseFile")}
                </button>
              </div>

              <div className="grid grid-cols-2 gap-2">
                <label className="block">
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.importPassphrase")}</span>
                  <input type="password" value={impPass} onChange={(e) => setImpPass(e.target.value)} className="w-full rounded border px-2.5 py-1.5 outline-none" style={inputStyle} />
                </label>
                <label className="block">
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("bundle.conflictStrategy")}</span>
                  <select value={impStrategy} onChange={(e) => setImpStrategy(e.target.value as "skip" | "overwrite")} className="w-full rounded border px-2.5 py-1.5 outline-none" style={inputStyle}>
                    <option value="skip">{t("bundle.strategySkip")}</option>
                    <option value="overwrite">{t("bundle.strategyOverwrite")}</option>
                  </select>
                </label>
              </div>

              {preview && (
                <div className="rounded-lg border p-3 text-[11px] space-y-1" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                  <div className="font-semibold" style={{ color: "var(--text-primary)" }}>
                    {t("bundle.previewSummary", { mode: preview.mode })}
                  </div>
                  <div className="font-mono" style={{ color: "var(--text-secondary)" }}>
                    {t("bundle.previewCounts", {
                      groups: preview.groups_count,
                      conns: preview.connections_count,
                      snippets: preview.snippets_count,
                      tasks: preview.task_profiles_count,
                      settings: preview.settings_count,
                    })}
                  </div>
                </div>
              )}
            </>
          )}

          {error && (
            <div className="rounded border px-3 py-2 break-all" style={{ borderColor: "var(--danger)", backgroundColor: "rgba(239,68,68,0.1)", color: "var(--danger)" }}>
              {error}
            </div>
          )}
          {statusMsg && (
            <div className="flex items-center gap-1.5 rounded border px-3 py-2" style={{ borderColor: "var(--success)", backgroundColor: "rgba(34,197,94,0.1)", color: "var(--success)" }}>
              <CheckCircle2 className="h-4 w-4 shrink-0" />
              <span>{statusMsg}</span>
            </div>
          )}
        </div>

        <div className="flex justify-end gap-2 border-t px-5 py-3" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
          <button
            type="button"
            onClick={close}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
          >
            {t("dialog.cancel")}
          </button>
          {tab === "import" && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void handlePreview()}
              className="cursor-pointer rounded border px-3 py-1.5 text-xs disabled:opacity-50"
              style={{ borderColor: "var(--border-strong)", color: "var(--text-primary)" }}
            >
              {t("bundle.previewBtn")}
            </button>
          )}
          <button
            type="button"
            disabled={busy || (tab === "import" && !impPath.trim())}
            onClick={() => void (tab === "export" ? handleExport() : handleImport())}
            className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium disabled:opacity-50"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {tab === "export" ? t("bundle.exportBtn") : t("bundle.importBtn")}
          </button>
        </div>
      </div>
    </div>
  );
}
