import { useEffect, useState } from "react";
import { CheckCircle2, Eye, Loader2, Sparkles, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type MockColumnConfig,
  type MockPreviewResponse,
  type MockRuleKind,
  type TransferProgress,
  cancelTransfer,
  formatIpcError,
  generateMockData,
  inferMockRules,
  onTransferProgress,
  previewMockData,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

type RuleType = MockRuleKind["kind"];

const RULE_OPTIONS: RuleType[] = [
  "skip",
  "sequence",
  "uuid",
  "int_range",
  "float_range",
  "bool",
  "name",
  "email",
  "phone",
  "word",
  "sentence",
  "text_template",
  "date_range",
  "date_time_range",
  "enum_values",
  "foreign_key_sample",
  "static",
];

function defaultRuleForKind(kind: RuleType): MockRuleKind {
  switch (kind) {
    case "skip":
      return { kind: "skip" };
    case "sequence":
      return { kind: "sequence", start: 1, step: 1 };
    case "uuid":
      return { kind: "uuid" };
    case "int_range":
      return { kind: "int_range", min: 1, max: 1000 };
    case "float_range":
      return { kind: "float_range", min: 1, max: 1000, decimals: 2 };
    case "bool":
      return { kind: "bool" };
    case "name":
      return { kind: "name" };
    case "email":
      return { kind: "email" };
    case "phone":
      return { kind: "phone" };
    case "word":
      return { kind: "word" };
    case "sentence":
      return { kind: "sentence" };
    case "text_template":
      return { kind: "text_template", template: "item_{seq}" };
    case "date_range":
      return { kind: "date_range", start: "2024-01-01", end: "2026-12-31" };
    case "date_time_range":
      return {
        kind: "date_time_range",
        start: "2024-01-01 00:00:00",
        end: "2026-12-31 23:59:59",
      };
    case "enum_values":
      return { kind: "enum_values", values: ["a", "b", "c"] };
    case "foreign_key_sample":
      return { kind: "foreign_key_sample", ref_table: "", ref_column: "" };
    case "static":
      return { kind: "static", value: "sample" };
  }
}

export function MockDataModal() {
  const { t } = useI18n();
  const target = useWorkbenchStore((s) => s.mockDataModal);
  const close = useWorkbenchStore((s) => s.closeMockDataModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const loadTablePage = useWorkbenchStore((s) => s.loadTablePage);

  const [columns, setColumns] = useState<MockColumnConfig[]>([]);
  const [rowCount, setRowCount] = useState("100");
  const [batchSize, setBatchSize] = useState("200");
  const [seedText, setSeedText] = useState("");
  const [loading, setLoading] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState<string | null>(null);
  const [progress, setProgress] = useState<TransferProgress | null>(null);
  const [preview, setPreview] = useState<MockPreviewResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [doneMsg, setDoneMsg] = useState<string | null>(null);

  const conn = target ? connections.find((c) => c.id === target.connectionId) : undefined;
  const readOnly = Boolean(conn?.read_only);

  useEffect(() => {
    if (!target) return;
    setLoading(true);
    setError(null);
    setDoneMsg(null);
    setPreview(null);
    setProgress(null);
    void inferMockRules(target.connectionId, target.database, target.table, target.schema ?? null)
      .then((cols) => setColumns(cols))
      .catch((err) => setError(formatIpcError(err)))
      .finally(() => setLoading(false));
  }, [target]);

  useEffect(() => {
    if (!activeTaskId) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void onTransferProgress((p) => {
      if (p.task_id === activeTaskId) {
        setProgress(p);
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, [activeTaskId]);

  useEffect(() => {
    if (!target) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !generating) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [target, generating, close]);

  if (!target) return null;

  const parseSeed = (): number | null => {
    const trimmed = seedText.trim();
    if (!trimmed) return null;
    const n = Number.parseInt(trimmed, 10);
    return Number.isFinite(n) && n >= 0 ? n : null;
  };

  const updateCol = (idx: number, patch: Partial<MockColumnConfig>) => {
    setColumns((prev) => prev.map((c, i) => (i === idx ? { ...c, ...patch } : c)));
  };

  const handlePreview = async () => {
    setPreviewing(true);
    setError(null);
    try {
      const res = await previewMockData(
        target.connectionId,
        target.database,
        target.table,
        {
          columns,
          row_count: 5,
          seed: parseSeed(),
        },
        target.schema ?? null,
      );
      setPreview(res);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setPreviewing(false);
    }
  };

  const handleGenerate = async () => {
    if (readOnly) return;
    const count = Math.max(1, Math.min(100_000, Number.parseInt(rowCount, 10) || 100));
    const batch = Number.parseInt(batchSize, 10) || 200;
    const taskId = `mock-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    setActiveTaskId(taskId);
    setGenerating(true);
    setError(null);
    setDoneMsg(null);
    setProgress(null);
    try {
      const res = await generateMockData({
        connectionId: target.connectionId,
        database: target.database,
        schema: target.schema ?? null,
        table: target.table,
        input: {
          columns,
          row_count: count,
          batch_size: batch,
          seed: parseSeed(),
        },
        taskId,
      });
      if (res.cancelled) {
        setDoneMsg(t("mock.cancelledNotice", { count: res.inserted_rows }));
      } else {
        setDoneMsg(t("mock.doneNotice", { count: res.inserted_rows, ms: res.duration_ms }));
        const matchTab = useWorkbenchStore.getState().tabs.find(
          (tb) =>
            tb.type === "table" &&
            tb.connectionId === target.connectionId &&
            tb.database === target.database &&
            (tb.schema ?? "") === (target.schema ?? "") &&
            tb.table === target.table,
        );
        if (matchTab) {
          void loadTablePage(matchTab.id);
        }
      }
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setGenerating(false);
      setActiveTaskId(null);
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  const pct =
    progress && progress.total_rows
      ? Math.min(100, Math.round((progress.processed_rows / progress.total_rows) * 100))
      : 0;

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !generating) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[88vh] w-full max-w-5xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("mock.title")}</h2>
            <span className="font-mono text-xs" style={{ color: "var(--text-muted)" }}>
              {target.schema ? `${target.database}.${target.schema}.${target.table}` : `${target.database}.${target.table}`}
            </span>
          </div>
          <button
            type="button"
            disabled={generating}
            onClick={close}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100 disabled:opacity-30"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex-1 space-y-3 overflow-y-auto p-4 text-xs">
          {readOnly && (
            <div
              className="rounded border px-3 py-1.5"
              style={{
                borderColor: "var(--warning)",
                backgroundColor: "rgba(245,158,11,0.12)",
                color: "var(--warning)",
              }}
            >
              {t("mock.readOnlyHint")}
            </div>
          )}

          {/* Global generation options */}
          <div className="flex flex-wrap items-end gap-3">
            <label className="w-32">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("mock.rowCount")}
              </span>
              <input
                type="number"
                min={1}
                max={100000}
                value={rowCount}
                onChange={(e) => setRowCount(e.target.value)}
                className="w-full rounded border px-2 py-1 font-mono outline-none"
                style={inputStyle}
              />
            </label>
            <label className="w-28">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("mock.batchSize")}
              </span>
              <input
                type="number"
                min={1}
                max={5000}
                value={batchSize}
                onChange={(e) => setBatchSize(e.target.value)}
                className="w-full rounded border px-2 py-1 font-mono outline-none"
                style={inputStyle}
              />
            </label>
            <label className="w-36">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("mock.seedOptional")}
              </span>
              <input
                type="number"
                min={0}
                placeholder="auto"
                value={seedText}
                onChange={(e) => setSeedText(e.target.value)}
                className="w-full rounded border px-2 py-1 font-mono outline-none"
                style={inputStyle}
              />
            </label>
            <button
              type="button"
              disabled={previewing || loading || columns.length === 0}
              onClick={() => {
                void handlePreview();
              }}
              className="flex h-[28px] cursor-pointer items-center gap-1.5 rounded border px-3 hover:bg-white/5 disabled:opacity-40"
              style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
            >
              {previewing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Eye className="h-3.5 w-3.5" />}
              {t("mock.previewBtn")}
            </button>
          </div>

          {error && (
            <div
              className="rounded border px-3 py-1.5 break-all"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239,68,68,0.1)",
                color: "var(--danger)",
              }}
            >
              {error}
            </div>
          )}

          {doneMsg && (
            <div
              className="flex items-center gap-1.5 rounded border px-3 py-1.5"
              style={{
                borderColor: "var(--success)",
                backgroundColor: "rgba(34,197,94,0.1)",
                color: "var(--success)",
              }}
            >
              <CheckCircle2 className="h-3.5 w-3.5" />
              <span>{doneMsg}</span>
            </div>
          )}

          {/* Column rules table */}
          {loading ? (
            <div className="flex items-center justify-center py-8" style={{ color: "var(--text-muted)" }}>
              <Loader2 className="mr-2 h-4 w-4 animate-spin" />
              {t("mock.loadingRules")}
            </div>
          ) : (
            <div className="overflow-x-auto rounded-lg border" style={{ borderColor: "var(--border-subtle)" }}>
              <table className="w-full text-left text-xs">
                <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                  <tr>
                    <th className="px-2.5 py-2">{t("mock.colName")}</th>
                    <th className="px-2.5 py-2">{t("mock.colType")}</th>
                    <th className="px-2.5 py-2">{t("mock.colRule")}</th>
                    <th className="px-2.5 py-2">{t("mock.colParams")}</th>
                    <th className="w-24 px-2.5 py-2">{t("mock.colNullPct")}</th>
                  </tr>
                </thead>
                <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                  {columns.map((col, idx) => (
                    <tr key={col.column}>
                      <td className="px-2.5 py-1.5 font-mono font-medium">{col.column}</td>
                      <td className="px-2.5 py-1.5 font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                        {col.column_type}
                      </td>
                      <td className="px-2.5 py-1.5">
                        <select
                          value={col.rule.kind}
                          onChange={(e) =>
                            updateCol(idx, { rule: defaultRuleForKind(e.target.value as RuleType) })
                          }
                          className="rounded border px-1.5 py-1 outline-none"
                          style={inputStyle}
                        >
                          {RULE_OPTIONS.map((rk) => (
                            <option key={rk} value={rk}>
                              {rk}
                            </option>
                          ))}
                        </select>
                      </td>
                      <td className="px-2.5 py-1.5">
                        {col.rule.kind === "sequence" && (
                          <div className="flex gap-1">
                            <input
                              type="number"
                              value={col.rule.start}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: { ...col.rule, kind: "sequence", start: Number(e.target.value) || 0, step: (col.rule as { step: number }).step },
                                })
                              }
                              className="w-20 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                              placeholder="start"
                            />
                            <input
                              type="number"
                              value={col.rule.step}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: { ...col.rule, kind: "sequence", start: (col.rule as { start: number }).start, step: Number(e.target.value) || 1 },
                                })
                              }
                              className="w-16 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                              placeholder="step"
                            />
                          </div>
                        )}
                        {col.rule.kind === "int_range" && (
                          <div className="flex gap-1">
                            <input
                              type="number"
                              value={col.rule.min}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: { kind: "int_range", min: Number(e.target.value) || 0, max: (col.rule as { max: number }).max },
                                })
                              }
                              className="w-20 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                            <span className="self-center opacity-50">~</span>
                            <input
                              type="number"
                              value={col.rule.max}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: { kind: "int_range", min: (col.rule as { min: number }).min, max: Number(e.target.value) || 0 },
                                })
                              }
                              className="w-20 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                          </div>
                        )}
                        {col.rule.kind === "float_range" && (
                          <div className="flex gap-1">
                            <input
                              type="number"
                              step="any"
                              value={col.rule.min}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    kind: "float_range",
                                    min: Number(e.target.value) || 0,
                                    max: (col.rule as { max: number }).max,
                                    decimals: (col.rule as { decimals: number }).decimals,
                                  },
                                })
                              }
                              className="w-20 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                            <input
                              type="number"
                              step="any"
                              value={col.rule.max}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    kind: "float_range",
                                    min: (col.rule as { min: number }).min,
                                    max: Number(e.target.value) || 0,
                                    decimals: (col.rule as { decimals: number }).decimals,
                                  },
                                })
                              }
                              className="w-20 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                            <input
                              type="number"
                              min={0}
                              max={8}
                              value={col.rule.decimals}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    kind: "float_range",
                                    min: (col.rule as { min: number }).min,
                                    max: (col.rule as { max: number }).max,
                                    decimals: Math.max(0, Math.min(8, Number(e.target.value) || 0)),
                                  },
                                })
                              }
                              className="w-12 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                          </div>
                        )}
                        {col.rule.kind === "text_template" && (
                          <input
                            value={col.rule.template}
                            onChange={(e) =>
                              updateCol(idx, {
                                rule: { kind: "text_template", template: e.target.value },
                              })
                            }
                            className="w-48 rounded border px-1.5 py-0.5 font-mono outline-none"
                            style={inputStyle}
                            placeholder="user_{seq}"
                          />
                        )}
                        {col.rule.kind === "static" && (
                          <input
                            value={col.rule.value}
                            onChange={(e) =>
                              updateCol(idx, { rule: { kind: "static", value: e.target.value } })
                            }
                            className="w-48 rounded border px-1.5 py-0.5 font-mono outline-none"
                            style={inputStyle}
                          />
                        )}
                        {col.rule.kind === "enum_values" && (
                          <input
                            value={col.rule.values.join(",")}
                            onChange={(e) =>
                              updateCol(idx, {
                                rule: {
                                  kind: "enum_values",
                                  values: e.target.value
                                    .split(",")
                                    .map((s) => s.trim())
                                    .filter(Boolean),
                                },
                              })
                            }
                            className="w-48 rounded border px-1.5 py-0.5 font-mono outline-none"
                            style={inputStyle}
                          />
                        )}
                        {(col.rule.kind === "date_range" || col.rule.kind === "date_time_range") && (
                          <div className="flex gap-1">
                            <input
                              value={col.rule.start}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    ...col.rule,
                                    start: e.target.value,
                                  } as MockRuleKind,
                                })
                              }
                              className="w-32 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                            <input
                              value={col.rule.end}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    ...col.rule,
                                    end: e.target.value,
                                  } as MockRuleKind,
                                })
                              }
                              className="w-32 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                            />
                          </div>
                        )}
                        {col.rule.kind === "foreign_key_sample" && (
                          <div className="flex gap-1">
                            <input
                              value={col.rule.ref_table}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    kind: "foreign_key_sample",
                                    ref_table: e.target.value,
                                    ref_column: (col.rule as { ref_column: string }).ref_column,
                                  },
                                })
                              }
                              className="w-28 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                              placeholder="ref_table"
                            />
                            <span className="self-center opacity-50">.</span>
                            <input
                              value={col.rule.ref_column}
                              onChange={(e) =>
                                updateCol(idx, {
                                  rule: {
                                    kind: "foreign_key_sample",
                                    ref_table: (col.rule as { ref_table: string }).ref_table,
                                    ref_column: e.target.value,
                                  },
                                })
                              }
                              className="w-24 rounded border px-1.5 py-0.5 font-mono outline-none"
                              style={inputStyle}
                              placeholder="ref_column"
                            />
                          </div>
                        )}
                      </td>
                      <td className="px-2.5 py-1.5">
                        {col.nullable ? (
                          <input
                            type="number"
                            min={0}
                            max={100}
                            value={Math.round(col.null_ratio * 100)}
                            onChange={(e) =>
                              updateCol(idx, {
                                null_ratio: Math.max(0, Math.min(100, Number(e.target.value) || 0)) / 100,
                              })
                            }
                            className="w-16 rounded border px-1.5 py-0.5 font-mono outline-none"
                            style={inputStyle}
                          />
                        ) : (
                          <span style={{ color: "var(--text-muted)" }}>—</span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          {/* Live 5-row preview */}
          {preview && (
            <div className="space-y-1.5">
              <div className="text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
                {t("mock.previewTitle")}
              </div>
              <div className="overflow-x-auto rounded-lg border" style={{ borderColor: "var(--border-subtle)" }}>
                <table className="w-full text-left font-mono text-[11px]">
                  <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                    <tr>
                      {preview.columns.map((c) => (
                        <th key={c} className="whitespace-nowrap px-2.5 py-1.5">
                          {c}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                    {preview.rows.map((r, ri) => (
                      <tr key={ri}>
                        {r.map((val, ci) => (
                          <td key={ci} className="max-w-48 truncate px-2.5 py-1">
                            {val === null ? (
                              <span className="italic opacity-50">NULL</span>
                            ) : (
                              val
                            )}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {generating && progress && (
            <div className="space-y-1">
              <div className="flex justify-between font-mono text-[11px]" style={{ color: "var(--text-secondary)" }}>
                <span>
                  {progress.processed_rows} / {progress.total_rows ?? "?"}
                </span>
                <span>{pct}%</span>
              </div>
              <div className="h-2 overflow-hidden rounded-full" style={{ backgroundColor: "var(--bg-elevated)" }}>
                <div
                  className="h-full transition-all"
                  style={{ width: `${pct}%`, backgroundColor: "var(--accent)" }}
                />
              </div>
            </div>
          )}
        </div>

        <div
          className="flex items-center justify-end gap-2 border-t px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          {generating && activeTaskId && (
            <button
              type="button"
              onClick={() => {
                void cancelTransfer(activeTaskId);
              }}
              className="cursor-pointer rounded border px-3 py-1.5 text-xs"
              style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
            >
              {t("mock.cancelBtn")}
            </button>
          )}
          <button
            type="button"
            disabled={generating}
            onClick={close}
            className="cursor-pointer rounded border px-3 py-1.5 text-xs disabled:opacity-40"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            {t("dialog.cancel")}
          </button>
          <button
            type="button"
            disabled={generating || readOnly || loading || columns.length === 0}
            onClick={() => {
              void handleGenerate();
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium disabled:opacity-40"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            {generating ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Sparkles className="h-3.5 w-3.5" />}
            {t("mock.generateBtn")}
          </button>
        </div>
      </div>
    </div>
  );
}
