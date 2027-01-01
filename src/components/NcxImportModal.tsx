import { useEffect, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { FolderInput, Loader2, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type NcxConnectionPreview,
  formatIpcError,
  importNcxConnections,
  isTauriRuntime,
  previewNcxFile,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function NcxImportModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.ncxModalOpen);
  const close = useWorkbenchStore((s) => s.closeNcxModal);
  const refreshConnections = useWorkbenchStore((s) => s.refreshConnections);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);

  const [filePath, setFilePath] = useState("");
  const [items, setItems] = useState<NcxConnectionPreview[]>([]);
  const [selected, setSelected] = useState<Record<number, boolean>>({});
  const [loading, setLoading] = useState(false);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setFilePath("");
    setItems([]);
    setSelected({});
    setError(null);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !importing) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, importing, close]);

  if (!open) return null;

  const pickNcx = async () => {
    if (!isTauriRuntime()) return;
    const picked = await openFileDialog({
      multiple: false,
      directory: false,
      filters: [{ name: "Navicat Connections", extensions: ["ncx", "xml"] }],
    });
    if (typeof picked !== "string") return;
    setFilePath(picked);
    setLoading(true);
    setError(null);
    try {
      const list = await previewNcxFile(picked);
      setItems(list);
      const init: Record<number, boolean> = {};
      for (const c of list) {
        if (c.supported) init[c.index] = true;
      }
      setSelected(init);
    } catch (err) {
      setItems([]);
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  };

  const selectedIndices = items
    .filter((i) => i.supported && selected[i.index])
    .map((i) => i.index);

  const handleImport = async () => {
    if (!filePath || selectedIndices.length === 0) return;
    setImporting(true);
    setError(null);
    try {
      const saved = await importNcxConnections(filePath, selectedIndices);
      await refreshConnections();
      addLogKey("info", "logs.ncxImported", { count: saved.length });
      close();
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setImporting(false);
    }
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !importing) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <FolderInput className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("ncx.title")}</h2>
          </div>
          <button
            type="button"
            disabled={importing}
            onClick={close}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 space-y-3 overflow-y-auto px-5 py-4 text-xs select-text">
          <div className="flex gap-2">
            <input
              type="text"
              readOnly
              value={filePath}
              placeholder={t("ncx.empty")}
              className="min-w-0 flex-1 rounded border px-3 py-1.5 font-mono outline-none"
              style={{
                backgroundColor: "var(--bg-canvas)",
                borderColor: "var(--border-strong)",
                color: "var(--text-primary)",
              }}
            />
            <button
              type="button"
              disabled={loading || importing}
              onClick={() => {
                void pickNcx();
              }}
              className="cursor-pointer rounded border px-3 py-1.5"
              style={{
                borderColor: "var(--border-strong)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              {t("ncx.browse")}
            </button>
          </div>

          {loading ? (
            <div className="flex items-center justify-center gap-2 py-8" style={{ color: "var(--text-secondary)" }}>
              <Loader2 className="h-4 w-4 animate-spin" />
            </div>
          ) : items.length > 0 ? (
            <div
              className="max-h-72 overflow-auto rounded border"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <table className="w-full text-left text-xs">
                <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                  <tr>
                    <th className="w-8 px-2 py-2" />
                    <th className="px-2 py-2 font-medium">{t("ncx.colName")}</th>
                    <th className="px-2 py-2 font-medium">{t("ncx.colGroup")}</th>
                    <th className="px-2 py-2 font-medium">{t("ncx.colType")}</th>
                    <th className="px-2 py-2 font-medium">{t("ncx.colHost")}</th>
                    <th className="px-2 py-2 font-medium">{t("ncx.colUser")}</th>
                    <th className="px-2 py-2 font-medium">{t("ncx.colStatus")}</th>
                  </tr>
                </thead>
                <tbody>
                  {items.map((c) => (
                    <tr
                      key={c.index}
                      className="border-t"
                      style={{
                        borderColor: "var(--border-subtle)",
                        opacity: c.supported ? 1 : 0.55,
                      }}
                    >
                      <td className="px-2 py-1.5">
                        <input
                          type="checkbox"
                          disabled={!c.supported}
                          checked={Boolean(c.supported && selected[c.index])}
                          onChange={(e) =>
                            setSelected((prev) => ({ ...prev, [c.index]: e.target.checked }))
                          }
                        />
                      </td>
                      <td className="px-2 py-1.5 font-medium">{c.name}</td>
                      <td className="px-2 py-1.5" style={{ color: "var(--text-secondary)" }}>
                        {c.group_name ?? "—"}
                      </td>
                      <td className="px-2 py-1.5 font-mono uppercase">{c.original_type}</td>
                      <td className="px-2 py-1.5 font-mono">
                        {c.host}:{c.port}
                      </td>
                      <td className="px-2 py-1.5 font-mono">{c.username}</td>
                      <td className="px-2 py-1.5">
                        <div className="flex flex-wrap gap-1">
                          {!c.supported ? (
                            <span
                              className="rounded px-1.5 py-0.5 text-[10px]"
                              style={{ backgroundColor: "rgba(245,158,11,0.15)", color: "var(--warning)" }}
                            >
                              {t("ncx.unsupported")}
                            </span>
                          ) : (
                            <>
                              {c.tls_enabled && (
                                <span
                                  className="rounded px-1.5 py-0.5 text-[10px]"
                                  style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                                >
                                  TLS
                                </span>
                              )}
                              {c.ssh_enabled && (
                                <span
                                  className="rounded px-1.5 py-0.5 text-[10px]"
                                  style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
                                >
                                  SSH
                                </span>
                              )}
                              {c.has_password && (
                                <span
                                  className="rounded px-1.5 py-0.5 text-[10px]"
                                  style={{
                                    backgroundColor: c.password_decrypted
                                      ? "rgba(34,197,94,0.15)"
                                      : "rgba(239,68,68,0.15)",
                                    color: c.password_decrypted ? "var(--success)" : "var(--danger)",
                                  }}
                                >
                                  {c.password_decrypted ? t("ncx.pwOk") : t("ncx.pwFail")}
                                </span>
                              )}
                            </>
                          )}
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <div className="py-8 text-center" style={{ color: "var(--text-muted)" }}>
              {t("ncx.empty")}
            </div>
          )}

          {error && (
            <div
              className="rounded border px-3 py-2 break-all"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239,68,68,0.1)",
                color: "var(--danger)",
              }}
            >
              {error}
            </div>
          )}

          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            {t("ncx.note")}
          </p>
        </div>

        <div
          className="flex items-center justify-end gap-2 border-t px-5 py-3"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <button
            type="button"
            disabled={importing}
            onClick={close}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="button"
            disabled={importing || selectedIndices.length === 0}
            onClick={() => {
              void handleImport();
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium disabled:opacity-50"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            {importing && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {importing
              ? t("ncx.importing")
              : t("ncx.importSelected", { count: selectedIndices.length })}
          </button>
        </div>
      </div>
    </div>
  );
}
