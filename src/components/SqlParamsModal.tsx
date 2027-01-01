import { useEffect, useState } from "react";
import { Braces, Play, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type SqlDialect,
  type SqlParamDescriptor,
  type SqlParamType,
  type SqlParamValue,
  substituteSqlParams,
} from "@/lib/sqlParams";

interface SqlParamsModalProps {
  open: boolean;
  mode: "run" | "explain";
  sql: string;
  dialect: SqlDialect;
  params: SqlParamDescriptor[];
  initialValues?: Record<string, SqlParamValue>;
  onCancel: () => void;
  onSubmit: (substitutedSql: string, savedValues: Record<string, SqlParamValue>) => void;
}

export function SqlParamsModal({
  open,
  mode,
  sql,
  dialect,
  params,
  initialValues,
  onCancel,
  onSubmit,
}: SqlParamsModalProps) {
  const { t } = useI18n();
  const [entries, setEntries] = useState<Record<string, SqlParamValue>>({});
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    const next: Record<string, SqlParamValue> = {};
    for (const p of params) {
      const prev = initialValues?.[p.key];
      next[p.key] = prev
        ? { ...prev }
        : { value: "", type: "string", isNull: false };
    }
    setEntries(next);
    setError(null);
  }, [open, params, initialValues]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onCancel]);

  if (!open) return null;

  const updateEntry = (key: string, patch: Partial<SqlParamValue>) => {
    setError(null);
    setEntries((prev) => {
      const cur = prev[key] ?? { value: "", type: "string" as SqlParamType, isNull: false };
      return { ...prev, [key]: { ...cur, ...patch } };
    });
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const substituted = substituteSqlParams(sql, entries, dialect);
      onSubmit(substituted, entries);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onCancel();
      }}
    >
      <form
        onSubmit={handleSubmit}
        className="dbcat-modal flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Braces className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("params.title")}</h2>
          </div>
          <button
            type="button"
            onClick={onCancel}
            className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded-md"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 space-y-3 overflow-y-auto px-5 py-4 text-xs select-text">
          <p className="leading-relaxed" style={{ color: "var(--text-secondary)" }}>
            {t("params.desc")}
          </p>

          <div className="space-y-2.5">
            {params.map((p, idx) => {
              const entry = entries[p.key] ?? { value: "", type: "string", isNull: false };
              const disabledVal = entry.isNull || entry.type === "null";
              return (
                <div
                  key={p.key}
                  className="rounded-lg border p-2.5"
                  style={{
                    backgroundColor: "var(--bg-canvas)",
                    borderColor: "var(--border-subtle)",
                  }}
                >
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <span
                        className="truncate font-mono text-xs font-semibold"
                        style={{ color: "var(--accent)" }}
                      >
                        {p.key}
                      </span>
                      {p.count > 1 && (
                        <span
                          className="rounded px-1 text-[10px] font-mono"
                          style={{
                            backgroundColor: "var(--bg-elevated)",
                            color: "var(--text-muted)",
                          }}
                        >
                          ×{p.count}
                        </span>
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                      <select
                        value={entry.type}
                        onChange={(e) => {
                          const nextType = e.target.value as SqlParamType;
                          const lower = entry.value.trim().toLowerCase();
                          const nextValue =
                            nextType === "boolean" && lower !== "true" && lower !== "false"
                              ? "true"
                              : entry.value;
                          updateEntry(p.key, {
                            type: nextType,
                            isNull: nextType === "null",
                            value: nextValue,
                          });
                        }}
                        aria-label={t("params.typeLabel")}
                        className="rounded border px-2 py-0.5 text-[11px] outline-none"
                        style={{
                          backgroundColor: "var(--bg-surface)",
                          borderColor: "var(--border-strong)",
                          color: "var(--text-primary)",
                        }}
                      >
                        <option value="string">{t("params.typeString")}</option>
                        <option value="number">{t("params.typeNumber")}</option>
                        <option value="boolean">{t("params.typeBoolean")}</option>
                        <option value="null">NULL</option>
                      </select>
                      <label className="flex cursor-pointer items-center gap-1 text-[11px]">
                        <input
                          type="checkbox"
                          checked={disabledVal}
                          onChange={(e) => {
                            const nextNull = e.target.checked;
                            const nextType = nextNull
                              ? "null"
                              : entry.type === "null"
                                ? "string"
                                : entry.type;
                            const lower = entry.value.trim().toLowerCase();
                            const nextValue =
                              !nextNull &&
                              nextType === "boolean" &&
                              lower !== "true" &&
                              lower !== "false"
                                ? "true"
                                : entry.value;
                            updateEntry(p.key, {
                              isNull: nextNull,
                              type: nextType,
                              value: nextValue,
                            });
                          }}
                        />
                        <span style={{ color: "var(--text-muted)" }}>NULL</span>
                      </label>
                    </div>
                  </div>

                  {entry.type === "boolean" && !disabledVal ? (
                    <select
                      autoFocus={idx === 0}
                      value={entry.value || "true"}
                      onChange={(e) => updateEntry(p.key, { value: e.target.value })}
                      className="w-full rounded border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)]"
                      style={{
                        backgroundColor: "var(--bg-surface)",
                        borderColor: "var(--border-strong)",
                        color: "var(--text-primary)",
                      }}
                    >
                      <option value="true">TRUE</option>
                      <option value="false">FALSE</option>
                    </select>
                  ) : (
                    <input
                      type="text"
                      autoFocus={idx === 0}
                      disabled={disabledVal}
                      value={disabledVal ? "" : entry.value}
                      placeholder={
                        disabledVal
                          ? "NULL"
                          : entry.type === "number"
                            ? "0"
                            : t("params.valuePlaceholder")
                      }
                      onChange={(e) => updateEntry(p.key, { value: e.target.value })}
                      className="w-full rounded border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-[var(--accent)] disabled:opacity-50"
                      style={{
                        backgroundColor: "var(--bg-surface)",
                        borderColor: "var(--border-strong)",
                        color: "var(--text-primary)",
                      }}
                    />
                  )}
                </div>
              );
            })}
          </div>

          {error && (
            <div
              className="rounded border px-3 py-2 break-all"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239, 68, 68, 0.1)",
                color: "var(--danger)",
              }}
            >
              {error}
            </div>
          )}

          <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
            {t("params.escapeHint", { dialect })}
          </p>
        </div>

        <div
          className="flex items-center justify-end gap-2 border-t px-5 py-3"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <button
            type="button"
            onClick={onCancel}
            className="dbcat-icon-btn cursor-pointer rounded border px-3 py-1.5 text-xs"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="submit"
            className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {mode === "explain" ? t("params.explainBtn") : t("params.runBtn")}
          </button>
        </div>
      </form>
    </div>
  );
}
