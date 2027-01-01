import { useEffect, useMemo, useRef, useState } from "react";
import { BookMarked, Check, FilePlus2, Loader2, Plus, Search, Trash2, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type SqlSnippet,
  deleteSnippet,
  formatIpcError,
  saveSnippet,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function SnippetsModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.snippetsModalOpen);
  const initialSql = useWorkbenchStore((s) => s.snippetsInitialSql);
  const close = useWorkbenchStore((s) => s.closeSnippetsModal);
  const snippets = useWorkbenchStore((s) => s.snippets);
  const refreshSnippets = useWorkbenchStore((s) => s.refreshSnippets);
  const insertSqlIntoActiveQuery = useWorkbenchStore((s) => s.insertSqlIntoActiveQuery);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);

  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [tags, setTags] = useState("");
  const [description, setDescription] = useState("");
  const [sqlText, setSqlText] = useState("");
  const [saving, setSaving] = useState(false);
  const [savedFlag, setSavedFlag] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const confirmTimerRef = useRef<number | null>(null);

  const clearConfirmTimer = () => {
    if (confirmTimerRef.current !== null) {
      window.clearTimeout(confirmTimerRef.current);
      confirmTimerRef.current = null;
    }
  };

  useEffect(() => {
    return () => clearConfirmTimer();
  }, []);

  const selectSnippet = (s: SqlSnippet) => {
    clearConfirmTimer();
    setConfirmDelete(false);
    setSelectedId(s.id);
    setTitle(s.title);
    setTags(s.tags);
    setDescription(s.description);
    setSqlText(s.sql_text);
    setError(null);
    setSavedFlag(false);
  };

  const startNew = (prefillSql = "") => {
    clearConfirmTimer();
    setConfirmDelete(false);
    setSelectedId(null);
    setTitle("");
    setTags("");
    setDescription("");
    setSqlText(prefillSql);
    setError(null);
    setSavedFlag(false);
  };

  useEffect(() => {
    if (!open) return;
    setQuery("");
    if (initialSql !== null) {
      startNew(initialSql);
    } else if (snippets.length > 0) {
      selectSnippet(snippets[0]);
    } else {
      startNew("");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialSql]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return snippets;
    return snippets.filter(
      (s) =>
        s.title.toLowerCase().includes(q) ||
        s.tags.toLowerCase().includes(q) ||
        s.sql_text.toLowerCase().includes(q) ||
        s.description.toLowerCase().includes(q),
    );
  }, [snippets, query]);

  if (!open) return null;

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setError(null);
    setSavedFlag(false);
    try {
      const saved = await saveSnippet({
        id: selectedId,
        title: title.trim(),
        tags: tags.trim(),
        description: description.trim(),
        sql_text: sqlText,
      });
      await refreshSnippets();
      setSelectedId(saved.id);
      setSavedFlag(true);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (!selectedId) return;
    if (!confirmDelete) {
      setConfirmDelete(true);
      clearConfirmTimer();
      confirmTimerRef.current = window.setTimeout(() => {
        setConfirmDelete(false);
        confirmTimerRef.current = null;
      }, 3000);
      return;
    }
    clearConfirmTimer();
    setConfirmDelete(false);
    try {
      await deleteSnippet(selectedId);
      await refreshSnippets();
      startNew("");
    } catch (err) {
      setError(formatIpcError(err));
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
        className="dbcat-modal flex h-[78vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <BookMarked className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("snippets.title")}</h2>
          </div>
          <button
            type="button"
            onClick={close}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left list */}
          <div
            className="flex w-72 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
          >
            <div className="flex gap-1.5 p-2.5">
              <div
                className="flex min-w-0 flex-1 items-center gap-1.5 rounded border px-2 py-1"
                style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
              >
                <Search className="h-3.5 w-3.5 shrink-0 opacity-60" />
                <input
                  type="text"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("snippets.searchPlaceholder")}
                  className="w-full bg-transparent text-xs outline-none"
                />
              </div>
              <button
                type="button"
                title={t("snippets.new")}
                onClick={() => startNew("")}
                className="flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                <Plus className="h-4 w-4" />
              </button>
            </div>

            <div className="flex-1 overflow-y-auto px-2 pb-2">
              {filtered.length === 0 ? (
                <div className="px-2 py-6 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                  {t("snippets.empty")}
                </div>
              ) : (
                <ul className="space-y-1">
                  {filtered.map((s) => (
                    <li key={s.id}>
                      <button
                        type="button"
                        onClick={() => selectSnippet(s)}
                        className="w-full cursor-pointer rounded px-2.5 py-2 text-left text-xs transition-colors hover:bg-white/5"
                        style={{
                          backgroundColor:
                            selectedId === s.id ? "var(--accent-soft)" : "transparent",
                        }}
                      >
                        <div className="truncate font-medium">{s.title}</div>
                        {s.tags && (
                          <div
                            className="mt-0.5 truncate text-[10px]"
                            style={{ color: "var(--accent)" }}
                          >
                            {s.tags}
                          </div>
                        )}
                        <div
                          className="mt-0.5 truncate font-mono text-[10px]"
                          style={{ color: "var(--text-muted)" }}
                        >
                          {s.sql_text.replaceAll(/\s+/g, " ")}
                        </div>
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          {/* Right editor */}
          <form
            onSubmit={(e) => {
              void handleSave(e);
            }}
            className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs select-text"
          >
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("snippets.fieldTitle")}
                </span>
                <input
                  type="text"
                  required
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  className="w-full rounded border px-2.5 py-1.5 outline-none focus:border-sky-400"
                  style={inputStyle}
                />
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("snippets.fieldTags")}
                </span>
                <input
                  type="text"
                  value={tags}
                  onChange={(e) => setTags(e.target.value)}
                  className="w-full rounded border px-2.5 py-1.5 outline-none focus:border-sky-400"
                  style={inputStyle}
                />
              </label>
            </div>

            <label>
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("snippets.fieldDesc")}
              </span>
              <input
                type="text"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

            <label className="flex min-h-40 flex-1 flex-col">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("snippets.fieldSql")}
              </span>
              <textarea
                required
                value={sqlText}
                onChange={(e) => setSqlText(e.target.value)}
                className="min-h-40 flex-1 resize-none rounded border p-3 font-mono text-xs leading-relaxed outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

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

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <div className="flex items-center gap-2">
                {selectedId && (
                  <button
                    type="button"
                    onClick={() => {
                      void handleDelete();
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5"
                    style={{
                      borderColor: "var(--danger)",
                      color: confirmDelete ? "#ffffff" : "var(--danger)",
                      backgroundColor: confirmDelete ? "var(--danger)" : "transparent",
                    }}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    {confirmDelete ? t("snippets.confirmDelete") : t("snippets.delete")}
                  </button>
                )}
                {sqlText.trim() && (
                  <>
                    <button
                      type="button"
                      onClick={() => {
                        insertSqlIntoActiveQuery(sqlText);
                        close();
                      }}
                      className="cursor-pointer rounded border px-2.5 py-1.5"
                      style={{
                        borderColor: "var(--border-strong)",
                        backgroundColor: "var(--bg-elevated)",
                      }}
                    >
                      {t("snippets.insertActive")}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        openQueryTab({ initialSql: sqlText, titleOverride: title || undefined });
                        close();
                      }}
                      className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5"
                      style={{
                        borderColor: "var(--border-strong)",
                        backgroundColor: "var(--bg-elevated)",
                      }}
                    >
                      <FilePlus2 className="h-3.5 w-3.5" />
                      {t("snippets.openNewTab")}
                    </button>
                  </>
                )}
              </div>

              <button
                type="submit"
                disabled={saving}
                className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 font-medium disabled:opacity-50"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {saving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : savedFlag ? (
                  <Check className="h-3.5 w-3.5" />
                ) : null}
                {savedFlag ? t("snippets.saved") : t("snippets.save")}
              </button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
