import { useMemo, useState } from "react";
import { ChevronLeft, ChevronRight, Copy, Search, Trash2, X } from "lucide-react";
import { useI18n } from "@/i18n";
import type { CellValue, ColumnMeta } from "@/lib/ipc";

export interface RecordCellDraft {
  value: string;
  isNull: boolean;
}

interface RecordFormViewProps {
  columns: ColumnMeta[];
  rows: CellValue[][];
  visibleRowIndices: number[];
  pendingInserts: Record<number, RecordCellDraft>[];
  dirtyEdits: Record<number, Record<number, RecordCellDraft>>;
  pendingDeletes: Record<number, boolean>;
  primaryKeyColumns: string[];
  canEdit: boolean;
  activePos: number;
  onChangePos: (nextPos: number) => void;
  onEditCell: (isNew: boolean, rowIdx: number, colIdx: number, draft: RecordCellDraft) => void;
  onToggleDelete: (rowIdx: number) => void;
  onCopyValue: (text: string) => void;
  onClose: () => void;
}

function formatCellText(cell: CellValue): string {
  switch (cell.type) {
    case "null":
      return "NULL";
    case "bool":
      return cell.value ? "true" : "false";
    case "float":
      return String(cell.value);
    case "int":
    case "decimal":
    case "text":
    case "json":
    case "datetime":
    case "bytes":
      return cell.value;
  }
}

function formatCellPretty(cell: CellValue): string {
  if (cell.type === "json") {
    try {
      return JSON.stringify(JSON.parse(cell.value), null, 2);
    } catch {
      return cell.value;
    }
  }
  return formatCellText(cell);
}

export function RecordFormView({
  columns,
  rows,
  visibleRowIndices,
  pendingInserts,
  dirtyEdits,
  pendingDeletes,
  primaryKeyColumns,
  canEdit,
  activePos,
  onChangePos,
  onEditCell,
  onToggleDelete,
  onCopyValue,
  onClose,
}: RecordFormViewProps) {
  const { t } = useI18n();
  const [fieldFilter, setFieldFilter] = useState("");
  const pkSet = useMemo(() => new Set(primaryKeyColumns), [primaryKeyColumns]);

  const totalVisible = visibleRowIndices.length;
  const clampedPos = totalVisible === 0 ? 0 : Math.max(0, Math.min(totalVisible - 1, activePos));
  const actualRowIdx = totalVisible === 0 ? -1 : visibleRowIndices[clampedPos];
  const isNewRow = actualRowIdx >= rows.length;
  const newRowIdx = actualRowIdx - rows.length;
  const isDeleted = !isNewRow && actualRowIdx >= 0 && Boolean(pendingDeletes[actualRowIdx]);

  const filteredCols = useMemo(() => {
    const q = fieldFilter.trim().toLowerCase();
    return columns
      .map((col, colIdx) => ({ col, colIdx }))
      .filter(
        ({ col }) =>
          !q || col.name.toLowerCase().includes(q) || col.data_type.toLowerCase().includes(q),
      );
  }, [columns, fieldFilter]);

  if (totalVisible === 0) {
    return (
      <div
        className="flex h-full flex-col items-center justify-center gap-2 p-6 text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        <span>{t("grid.noRows")}</span>
        <button
          type="button"
          onClick={onClose}
          className="cursor-pointer rounded border px-2.5 py-1 text-xs"
          style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
        >
          {t("grid.viewGrid")}
        </button>
      </div>
    );
  }

  return (
    <div
      className="flex h-full min-h-0 flex-col"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      {/* Record navigation header */}
      <div
        className="flex min-h-9 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1 text-xs"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={clampedPos <= 0}
            onClick={() => onChangePos(clampedPos - 1)}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded border disabled:opacity-40"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
            title={t("grid.formPrev")}
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
          <span className="font-mono text-[11px]" style={{ color: "var(--text-primary)" }}>
            {t("grid.formRecordOf", { current: clampedPos + 1, total: totalVisible })}
          </span>
          <button
            type="button"
            disabled={clampedPos >= totalVisible - 1}
            onClick={() => onChangePos(clampedPos + 1)}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded border disabled:opacity-40"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-primary)" }}
            title={t("grid.formNext")}
          >
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
          {isNewRow && (
            <span
              className="rounded px-1.5 py-0.5 text-[10px] font-medium"
              style={{ backgroundColor: "rgba(34, 197, 94, 0.16)", color: "var(--success)" }}
            >
              {t("grid.formNewRow")}
            </span>
          )}
          {isDeleted && (
            <span
              className="rounded px-1.5 py-0.5 text-[10px] font-medium"
              style={{ backgroundColor: "rgba(239, 68, 68, 0.16)", color: "var(--danger)" }}
            >
              {t("grid.formDeleted")}
            </span>
          )}
        </div>

        <div className="flex items-center gap-2">
          <div
            className="flex items-center gap-1.5 rounded border px-2 py-0.5"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
            }}
          >
            <Search className="h-3 w-3 shrink-0" style={{ color: "var(--text-muted)" }} />
            <input
              type="text"
              value={fieldFilter}
              onChange={(e) => setFieldFilter(e.target.value)}
              placeholder={t("grid.formFilterFields")}
              className="w-36 bg-transparent text-[11px] outline-none"
              style={{ color: "var(--text-primary)" }}
            />
            {fieldFilter && (
              <button
                type="button"
                onClick={() => setFieldFilter("")}
                className="cursor-pointer opacity-70 hover:opacity-100"
              >
                <X className="h-3 w-3" />
              </button>
            )}
          </div>
          {canEdit && !isNewRow && (
            <button
              type="button"
              onClick={() => onToggleDelete(actualRowIdx)}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-surface)",
                color: isDeleted ? "var(--text-primary)" : "var(--danger)",
              }}
            >
              <Trash2 className="h-3 w-3" />
              {isDeleted ? t("grid.ctxUndoDeleteRow") : t("grid.ctxDeleteRow")}
            </button>
          )}
          <button
            type="button"
            onClick={onClose}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded"
            style={{ color: "var(--text-secondary)" }}
            title={t("grid.viewGrid")}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Vertical field rows */}
      <div className="min-h-0 flex-1 overflow-auto p-3">
        <div
          className="mx-auto max-w-4xl divide-y rounded-lg border"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
          }}
        >
          {filteredCols.map(({ col, colIdx }) => {
            const origCell: CellValue = isNewRow
              ? { type: "null" }
              : (rows[actualRowIdx]?.[colIdx] ?? { type: "null" });
            const draft = isNewRow
              ? pendingInserts[newRowIdx]?.[colIdx]
              : dirtyEdits[actualRowIdx]?.[colIdx];
            const isDirty = !isNewRow && Boolean(draft);
            const isDefaultPlaceholder = isNewRow && !draft;
            const isNull = draft ? draft.isNull : origCell.type === "null";
            const rawText = draft
              ? draft.isNull
                ? ""
                : draft.value
              : origCell.type === "null"
                ? ""
                : formatCellText(origCell);
            const useMultiline =
              origCell.type === "json" || rawText.includes("\n") || rawText.length > 120;
            const editableField = canEdit && !isDeleted;

            return (
              <div
                key={`${col.name}-${colIdx}`}
                className="grid grid-cols-[minmax(160px,240px)_1fr_auto] items-start gap-3 px-3.5 py-2.5 text-xs"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: isDirty ? "rgba(245, 158, 11, 0.08)" : undefined,
                }}
              >
                <div className="flex min-w-0 flex-col gap-0.5 pt-1">
                  <div className="flex items-center gap-1.5">
                    {isDirty && (
                      <span
                        className="h-1.5 w-1.5 shrink-0 rounded-full"
                        style={{ backgroundColor: "var(--warning)" }}
                      />
                    )}
                    <span
                      className="truncate font-mono font-semibold"
                      style={{ color: "var(--text-primary)" }}
                      title={col.name}
                    >
                      {col.name}
                    </span>
                    {pkSet.has(col.name) && (
                      <span
                        className="rounded px-1 py-0.2 text-[9px] font-bold"
                        style={{
                          backgroundColor: "var(--accent-soft)",
                          color: "var(--accent)",
                        }}
                      >
                        PK
                      </span>
                    )}
                  </div>
                  <span
                    className="truncate font-mono text-[10px]"
                    style={{ color: "var(--text-muted)" }}
                  >
                    {col.data_type}
                  </span>
                </div>

                <div className="min-w-0">
                  {editableField ? (
                    <div className="flex items-start gap-1.5">
                      {useMultiline ? (
                        <textarea
                          rows={Math.min(8, Math.max(3, rawText.split("\n").length))}
                          disabled={isNull}
                          value={rawText}
                          placeholder={isDefaultPlaceholder ? t("grid.defaultPlaceholder") : "NULL"}
                          onChange={(e) =>
                            onEditCell(isNewRow, isNewRow ? newRowIdx : actualRowIdx, colIdx, {
                              value: e.target.value,
                              isNull: false,
                            })
                          }
                          className="min-w-0 flex-1 resize-y rounded border px-2 py-1 font-mono text-xs outline-none disabled:opacity-45"
                          style={{
                            backgroundColor: "var(--bg-canvas)",
                            borderColor: "var(--border-subtle)",
                            color: "var(--text-primary)",
                          }}
                        />
                      ) : (
                        <input
                          type="text"
                          disabled={isNull}
                          value={rawText}
                          placeholder={isDefaultPlaceholder ? t("grid.defaultPlaceholder") : "NULL"}
                          onChange={(e) =>
                            onEditCell(isNewRow, isNewRow ? newRowIdx : actualRowIdx, colIdx, {
                              value: e.target.value,
                              isNull: false,
                            })
                          }
                          className="min-w-0 flex-1 rounded border px-2 py-1 font-mono text-xs outline-none disabled:opacity-45"
                          style={{
                            backgroundColor: "var(--bg-canvas)",
                            borderColor: "var(--border-subtle)",
                            color: "var(--text-primary)",
                          }}
                        />
                      )}
                      <button
                        type="button"
                        onClick={() =>
                          onEditCell(isNewRow, isNewRow ? newRowIdx : actualRowIdx, colIdx, {
                            value: rawText,
                            isNull: !isNull,
                          })
                        }
                        className="mt-0.5 shrink-0 cursor-pointer rounded px-1.5 py-1 font-mono text-[10px] font-medium"
                        style={{
                          backgroundColor: isNull ? "var(--accent)" : "var(--bg-elevated)",
                          color: isNull ? "var(--accent-fg)" : "var(--text-muted)",
                        }}
                      >
                        {t("grid.setNull")}
                      </button>
                    </div>
                  ) : (
                    <pre
                      className={`max-h-48 overflow-auto rounded border px-2.5 py-1.5 font-mono text-xs break-all whitespace-pre-wrap select-text ${
                        isNull || isDefaultPlaceholder ? "italic" : ""
                      }`}
                      style={{
                        backgroundColor: "var(--bg-canvas)",
                        borderColor: "var(--border-subtle)",
                        color:
                          isNull || isDefaultPlaceholder
                            ? "var(--text-muted)"
                            : "var(--text-primary)",
                      }}
                    >
                      {isDefaultPlaceholder
                        ? t("grid.defaultPlaceholder")
                        : isNull
                          ? "NULL"
                          : draft
                            ? draft.value
                            : formatCellPretty(origCell)}
                    </pre>
                  )}
                </div>

                <button
                  type="button"
                  onClick={() =>
                    onCopyValue(
                      isDefaultPlaceholder
                        ? ""
                        : isNull
                          ? "NULL"
                          : draft
                            ? draft.value
                            : formatCellPretty(origCell),
                    )
                  }
                  className="dbcat-icon-btn mt-0.5 flex h-6 w-6 cursor-pointer items-center justify-center rounded"
                  style={{ color: "var(--text-secondary)" }}
                  title={t("grid.copyCell")}
                >
                  <Copy className="h-3.5 w-3.5" />
                </button>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
