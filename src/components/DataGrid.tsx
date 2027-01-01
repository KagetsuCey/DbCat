import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Eye,
  LayoutList,
  Loader2,
  Plus,
  RotateCcw,
  Search,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { RecordFormView } from "@/components/RecordFormView";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type CopySqlDialect,
  buildInClauseSql,
  buildInsertSql,
  buildUpdateSql,
} from "@/lib/copyAsSql";
import {
  type CellValue,
  type ColumnMeta,
  type ColumnValueInput,
  type QueryResultSet,
  type TableMutation,
  type TableSort,
  formatIpcError,
} from "@/lib/ipc";

interface PaginationProps {
  page: number;
  pageSize: number;
  hasMore: boolean;
  totalRows: string | null;
  onPageChange: (page: number) => void;
  onPageSizeChange: (size: number) => void;
}

interface DataGridProps {
  result: QueryResultSet;
  pagination?: PaginationProps;
  sort?: TableSort | null;
  onSort?: (column: string) => void;
  editable?: boolean;
  readOnlyConnection?: boolean;
  primaryKeyColumns?: string[];
  dialect?: CopySqlDialect;
  tableName?: string;
  schemaName?: string;
  onPreviewMutations?: (mutations: TableMutation[]) => Promise<string[]>;
  onCommitMutations?: (mutations: TableMutation[]) => Promise<void>;
}

interface CellDraft {
  value: string;
  isNull: boolean;
}

const DEFAULT_COL_WIDTH = 160;
const ROW_NUM_WIDTH = 56;
const ROW_HEIGHT = 29;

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

function cellToDraft(cell: CellValue): CellDraft {
  if (cell.type === "null") return { value: "", isNull: true };
  return { value: formatCellText(cell), isNull: false };
}

function formatCellCsv(cell: CellValue): string {
  if (cell.type === "null") return "";
  const raw = formatCellText(cell);
  if (raw.includes('"') || raw.includes(",") || raw.includes("\n") || raw.includes("\r")) {
    return `"${raw.replaceAll('"', '""')}"`;
  }
  return raw;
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

function isNumericCell(cell: CellValue): boolean {
  return cell.type === "int" || cell.type === "decimal" || cell.type === "float";
}

export function DataGrid({
  result,
  pagination,
  sort,
  onSort,
  editable = false,
  readOnlyConnection = false,
  primaryKeyColumns = [],
  dialect = "mysql",
  tableName,
  schemaName,
  onPreviewMutations,
  onCommitMutations,
}: DataGridProps) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  const [colWidths, setColWidths] = useState<number[]>([]);
  const [selectedCell, setSelectedCell] = useState<{ rowIdx: number; colIdx: number } | null>(null);
  const [copiedFormat, setCopiedFormat] = useState<string | null>(null);
  const [localSearch, setLocalSearch] = useState("");
  const [viewMode, setViewMode] = useState<"grid" | "form">("grid");
  const [formPos, setFormPos] = useState(0);

  // Editing state (existing rows indexed by rowIdx, inserted rows appended after)
  const [editingCell, setEditingCell] = useState<{
    isNew: boolean;
    rowIdx: number;
    colIdx: number;
    draft: CellDraft;
  } | null>(null);
  const [dirtyEdits, setDirtyEdits] = useState<Record<number, Record<number, CellDraft>>>({});
  const [pendingDeletes, setPendingDeletes] = useState<Record<number, boolean>>({});
  const [pendingInserts, setPendingInserts] = useState<Record<number, CellDraft>[]>([]);
  const [isCommitting, setIsCommitting] = useState(false);
  const [commitError, setCommitError] = useState<string | null>(null);
  const [previewSqls, setPreviewSqls] = useState<string[] | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );

  const canEdit =
    editable && !readOnlyConnection && primaryKeyColumns.length > 0 && Boolean(onCommitMutations);

  useEffect(() => {
    setColWidths(result.columns.map((c) => Math.max(120, Math.min(280, c.name.length * 10 + 70))));
    setSelectedCell(null);
    setEditingCell(null);
    setDirtyEdits({});
    setPendingDeletes({});
    setPendingInserts([]);
    setCommitError(null);
    setPreviewSqls(null);
    setCtxMenu(null);
    setLocalSearch("");
    setViewMode("grid");
    setFormPos(0);
  }, [result]);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
    };
  }, []);

  const totalWidth = useMemo(() => {
    const sum = colWidths.reduce((acc, w) => acc + (w || DEFAULT_COL_WIDTH), 0);
    return ROW_NUM_WIDTH + sum;
  }, [colWidths]);

  const totalRowCount = result.rows.length + pendingInserts.length;
  const visibleRowIndices = useMemo(() => {
    const q = localSearch.trim().toLowerCase();
    if (!q) {
      return Array.from({ length: totalRowCount }, (_, i) => i);
    }
    const matched: number[] = [];
    for (let actualIdx = 0; actualIdx < totalRowCount; actualIdx += 1) {
      const isNew = actualIdx >= result.rows.length;
      const newIdx = actualIdx - result.rows.length;
      if (isNew && Object.keys(pendingInserts[newIdx] ?? {}).length === 0) {
        matched.push(actualIdx);
        continue;
      }
      let hit = false;
      for (let ci = 0; ci < result.columns.length; ci += 1) {
        if (isNew) {
          const d = pendingInserts[newIdx]?.[ci];
          if (!d) continue;
          const txt = d.isNull ? "null" : d.value.toLowerCase();
          if (txt.includes(q)) {
            hit = true;
            break;
          }
        } else {
          const d = dirtyEdits[actualIdx]?.[ci];
          const txt = d
            ? d.isNull
              ? "null"
              : d.value.toLowerCase()
            : formatCellText(result.rows[actualIdx]?.[ci] ?? { type: "null" }).toLowerCase();
          if (txt.includes(q)) {
            hit = true;
            break;
          }
        }
      }
      if (hit) matched.push(actualIdx);
    }
    return matched;
  }, [localSearch, totalRowCount, result.rows, result.columns, dirtyEdits, pendingInserts]);

  const rowVirtualizer = useVirtualizer({
    count: visibleRowIndices.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
  });

  const startColumnResize = (colIdx: number, event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    cleanupResizeRef.current?.();
    const startX = event.clientX;
    const startW = colWidths[colIdx] ?? DEFAULT_COL_WIDTH;

    const onMove = (e: MouseEvent) => {
      const nextW = Math.max(70, Math.min(600, startW + (e.clientX - startX)));
      setColWidths((prev) => {
        const copy = [...prev];
        copy[colIdx] = nextW;
        return copy;
      });
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      cleanupResizeRef.current = null;
    };
    cleanupResizeRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
  };

  const buildMutations = (): TableMutation[] => {
    const mutations: TableMutation[] = [];
    const pkIndices = primaryKeyColumns
      .map((name) => result.columns.findIndex((c) => c.name === name))
      .filter((i) => i >= 0);

    const buildPkValues = (rowIdx: number): ColumnValueInput[] =>
      pkIndices.map((ci) => {
        const cell = result.rows[rowIdx][ci];
        return {
          column: result.columns[ci].name,
          value: cell.type === "null" ? null : formatCellText(cell),
          is_null: cell.type === "null",
        };
      });

    for (const rowIdxStr of Object.keys(pendingDeletes)) {
      const rowIdx = Number(rowIdxStr);
      if (pendingDeletes[rowIdx]) {
        mutations.push({ kind: "delete", pk: buildPkValues(rowIdx) });
      }
    }

    for (const [rowIdxStr, colsMap] of Object.entries(dirtyEdits)) {
      const rowIdx = Number(rowIdxStr);
      if (pendingDeletes[rowIdx]) continue;
      const changes: ColumnValueInput[] = Object.entries(colsMap).map(([ciStr, d]) => ({
        column: result.columns[Number(ciStr)].name,
        value: d.isNull ? null : d.value,
        is_null: d.isNull,
      }));
      if (changes.length > 0) {
        mutations.push({ kind: "update", pk: buildPkValues(rowIdx), changes });
      }
    }

    for (const draftRow of pendingInserts) {
      const values: ColumnValueInput[] = Object.entries(draftRow).map(([ciStr, d]) => ({
        column: result.columns[Number(ciStr)].name,
        value: d.isNull ? null : d.value,
        is_null: d.isNull,
      }));
      if (values.length > 0) {
        mutations.push({ kind: "insert", values });
      }
    }

    return mutations;
  };

  const insertCount = pendingInserts.length;
  const deleteCount = Object.values(pendingDeletes).filter(Boolean).length;
  const updateCount = Object.keys(dirtyEdits).filter((k) => !pendingDeletes[Number(k)]).length;
  const hasPending = insertCount + updateCount + deleteCount > 0;

  const applyCellDraft = (isNew: boolean, rowIdx: number, colIdx: number, draft: CellDraft) => {
    if (isNew) {
      setPendingInserts((prev) =>
        prev.map((row, idx) => (idx === rowIdx ? { ...row, [colIdx]: draft } : row)),
      );
    } else {
      const orig = cellToDraft(result.rows[rowIdx][colIdx]);
      const same = orig.isNull === draft.isNull && (orig.isNull || orig.value === draft.value);
      setDirtyEdits((prev) => {
        const next = { ...prev };
        const rowMap = { ...(next[rowIdx] ?? {}) };
        if (same) {
          delete rowMap[colIdx];
        } else {
          rowMap[colIdx] = draft;
        }
        if (Object.keys(rowMap).length === 0) {
          delete next[rowIdx];
        } else {
          next[rowIdx] = rowMap;
        }
        return next;
      });
    }
  };

  const commitInlineEdit = () => {
    if (!editingCell) return;
    const { isNew, rowIdx, colIdx, draft } = editingCell;
    applyCellDraft(isNew, rowIdx, colIdx, draft);
    setEditingCell(null);
  };

  const handleAddRow = () => {
    // Keep untouched columns omitted so AUTO_INCREMENT / DEFAULT expressions apply server-side.
    const nextIdx = result.rows.length + pendingInserts.length;
    setPendingInserts((prev) => [...prev, {}]);
    if (viewMode === "form") {
      setFormPos(visibleRowIndices.length);
    } else {
      setTimeout(() => {
        const visPos = visibleRowIndices.indexOf(nextIdx);
        rowVirtualizer.scrollToIndex(visPos >= 0 ? visPos : visibleRowIndices.length);
      }, 20);
    }
  };

  const handleDeleteSelectedRow = () => {
    if (!selectedCell) return;
    if (selectedCell.rowIdx >= result.rows.length) {
      const newIdx = selectedCell.rowIdx - result.rows.length;
      setPendingInserts((prev) => prev.filter((_, i) => i !== newIdx));
      setSelectedCell(null);
    } else {
      const idx = selectedCell.rowIdx;
      setPendingDeletes((prev) => ({ ...prev, [idx]: !prev[idx] }));
    }
  };

  const handleDiscard = () => {
    setDirtyEdits({});
    setPendingDeletes({});
    setPendingInserts([]);
    setEditingCell(null);
    setCommitError(null);
  };

  const handlePreview = async () => {
    if (!onPreviewMutations) return;
    setCommitError(null);
    try {
      const sqls = await onPreviewMutations(buildMutations());
      setPreviewSqls(sqls);
    } catch (err) {
      setCommitError(formatIpcError(err));
    }
  };

  const handleCommit = async () => {
    if (!onCommitMutations) return;
    setCommitError(null);
    setIsCommitting(true);
    try {
      await onCommitMutations(buildMutations());
      handleDiscard();
    } catch (err) {
      setCommitError(formatIpcError(err));
    } finally {
      setIsCommitting(false);
    }
  };

  const flashCopied = (label: string) => {
    setCopiedFormat(label);
    setTimeout(() => {
      setCopiedFormat((prev) => (prev === label ? null : prev));
    }, 1500);
  };

  const copyAs = async (format: "tsv" | "csv" | "json") => {
    const existingVisibleRows = visibleRowIndices
      .filter((idx) => idx < result.rows.length)
      .map((idx) => result.rows[idx]);
    let text = "";
    if (format === "tsv") {
      const header = result.columns.map((c) => c.name).join("\t");
      const body = existingVisibleRows.map((row) =>
        row
          .map((cell) => (cell.type === "null" ? "" : formatCellText(cell).replaceAll("\t", " ")))
          .join("\t"),
      );
      text = [header, ...body].join("\n");
    } else if (format === "csv") {
      const header = result.columns
        .map((c) => (c.name.includes(",") ? `"${c.name.replaceAll('"', '""')}"` : c.name))
        .join(",");
      const body = existingVisibleRows.map((row) => row.map(formatCellCsv).join(","));
      text = [header, ...body].join("\n");
    } else {
      const objects = existingVisibleRows.map((row) => {
        const obj: Record<string, string | number | boolean | null> = {};
        result.columns.forEach((col, i) => {
          const cell = row[i];
          if (!cell || cell.type === "null") obj[col.name] = null;
          else if (cell.type === "bool" || cell.type === "float") obj[col.name] = cell.value;
          else obj[col.name] = cell.value;
        });
        return obj;
      });
      text = JSON.stringify(objects, null, 2);
    }
    try {
      await navigator.clipboard.writeText(text);
      flashCopied(format);
    } catch {
      // ignore clipboard errors
    }
  };

  const openFormAtRow = (actualRowIdx?: number) => {
    if (actualRowIdx !== undefined) {
      const pos = visibleRowIndices.indexOf(actualRowIdx);
      setFormPos(pos >= 0 ? pos : 0);
    } else if (selectedCell) {
      const pos = visibleRowIndices.indexOf(selectedCell.rowIdx);
      setFormPos(pos >= 0 ? pos : 0);
    } else {
      setFormPos(0);
    }
    setViewMode("form");
  };

  const sqlTarget = {
    table: tableName?.trim() || "query_result",
    schema: schemaName?.trim() || undefined,
  };

  const inspectedColumn: ColumnMeta | undefined =
    selectedCell && selectedCell.rowIdx < result.rows.length
      ? result.columns[selectedCell.colIdx]
      : undefined;
  const inspectedCell: CellValue | undefined =
    selectedCell && selectedCell.rowIdx < result.rows.length
      ? result.rows[selectedCell.rowIdx]?.[selectedCell.colIdx]
      : undefined;

  if (result.columns.length === 0) {
    return (
      <div
        className="flex h-full flex-col items-center justify-center p-6 text-xs"
        style={{ color: "var(--text-secondary)" }}
      >
        <p className="font-medium">{t("grid.noColumns")}</p>
        <p className="mt-1 font-mono" style={{ color: "var(--text-muted)" }}>
          {t("query.affectedRows", { rows: result.affected_rows })} ·{" "}
          {t("grid.duration", { ms: result.duration_ms })}
        </p>
        {result.last_insert_id && (
          <p className="mt-1 font-mono" style={{ color: "var(--text-muted)" }}>
            {t("query.lastInsertId", { id: result.last_insert_id })}
          </p>
        )}
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Grid toolbar */}
      <div
        className="flex min-h-9 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
          color: "var(--text-secondary)",
        }}
      >
        <div className="flex items-center gap-2.5 font-mono">
          <span>{t("grid.rows", { count: result.rows.length })}</span>
          <span style={{ color: "var(--text-muted)" }}>
            {t("grid.duration", { ms: result.duration_ms })}
          </span>
          {result.truncated && (
            <span
              className="rounded px-1.5 py-0.5 font-sans text-[11px] font-medium"
              style={{
                backgroundColor: "rgba(245, 158, 11, 0.16)",
                color: "var(--warning)",
              }}
            >
              {t("grid.truncated")}
            </span>
          )}
          {editable && !canEdit && (
            <span
              className="rounded px-1.5 py-0.5 font-sans text-[11px]"
              style={{
                backgroundColor: "var(--bg-elevated)",
                color: "var(--text-muted)",
              }}
            >
              {readOnlyConnection ? t("grid.readOnlyHint") : t("grid.noPkHint")}
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {/* Local result filter */}
          <div
            className="flex items-center gap-1 rounded border px-1.5 py-0.5"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: localSearch.trim() ? "var(--accent)" : "var(--border-subtle)",
            }}
          >
            <Search className="h-3 w-3 shrink-0" style={{ color: "var(--text-muted)" }} />
            <input
              type="text"
              value={localSearch}
              onChange={(e) => {
                setLocalSearch(e.target.value);
                setFormPos(0);
              }}
              placeholder={t("grid.searchPlaceholder")}
              className="w-32 bg-transparent text-[11px] outline-none"
              style={{ color: "var(--text-primary)" }}
            />
            {localSearch && (
              <>
                <span className="font-mono text-[10px]" style={{ color: "var(--accent)" }}>
                  {visibleRowIndices.length}/{totalRowCount}
                </span>
                <button
                  type="button"
                  onClick={() => {
                    setLocalSearch("");
                    setFormPos(0);
                  }}
                  className="cursor-pointer opacity-70 hover:opacity-100"
                  title={t("grid.clearSearch")}
                >
                  <X className="h-3 w-3" />
                </button>
              </>
            )}
          </div>

          {/* Grid / Form view switcher */}
          <div
            className="inline-flex overflow-hidden rounded border"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <button
              type="button"
              onClick={() => setViewMode("grid")}
              title={t("grid.viewGrid")}
              className="flex cursor-pointer items-center gap-1 px-2 py-0.5 text-[11px]"
              style={{
                backgroundColor: viewMode === "grid" ? "var(--accent)" : "var(--bg-elevated)",
                color: viewMode === "grid" ? "var(--accent-fg)" : "var(--text-secondary)",
              }}
            >
              <Table2 className="h-3 w-3" />
              {t("grid.viewGrid")}
            </button>
            <button
              type="button"
              onClick={() => openFormAtRow()}
              title={t("grid.viewForm")}
              className="flex cursor-pointer items-center gap-1 px-2 py-0.5 text-[11px]"
              style={{
                backgroundColor: viewMode === "form" ? "var(--accent)" : "var(--bg-elevated)",
                color: viewMode === "form" ? "var(--accent-fg)" : "var(--text-secondary)",
              }}
            >
              <LayoutList className="h-3 w-3" />
              {t("grid.viewForm")}
            </button>
          </div>

          <span className="h-4 w-px" style={{ backgroundColor: "var(--border-strong)" }} />

          {canEdit && (
            <>
              <button
                type="button"
                onClick={handleAddRow}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                  color: "var(--text-primary)",
                }}
              >
                <Plus className="h-3 w-3" />
                {t("grid.addRow")}
              </button>
              <button
                type="button"
                disabled={!selectedCell}
                onClick={handleDeleteSelectedRow}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] disabled:opacity-40"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                  color: "var(--danger)",
                }}
              >
                <Trash2 className="h-3 w-3" />
                {t("grid.deleteRow")}
              </button>
              <span className="h-4 w-px" style={{ backgroundColor: "var(--border-strong)" }} />
            </>
          )}

          {(["tsv", "csv", "json"] as const).map((fmt) => (
            <button
              key={fmt}
              type="button"
              onClick={() => {
                void copyAs(fmt);
              }}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] transition-colors"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
                color: copiedFormat === fmt ? "var(--success)" : "var(--text-secondary)",
              }}
            >
              {copiedFormat === fmt ? (
                <Check className="h-3 w-3" />
              ) : (
                <Copy className="h-3 w-3" />
              )}
              {copiedFormat === fmt
                ? t("grid.copied")
                : fmt === "tsv"
                  ? t("grid.copyTsv")
                  : fmt === "csv"
                    ? t("grid.copyCsv")
                    : t("grid.copyJson")}
            </button>
          ))}
        </div>
      </div>

      {/* Pending changes bar */}
      {hasPending && (
        <div
          className="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-1.5 text-xs"
          style={{
            backgroundColor: "rgba(245, 158, 11, 0.1)",
            borderColor: "var(--warning)",
          }}
        >
          <span className="font-medium" style={{ color: "var(--warning)" }}>
            {t("grid.pendingChanges", {
              inserts: insertCount,
              updates: updateCount,
              deletes: deleteCount,
            })}
          </span>
          <div className="flex items-center gap-1.5">
            {onPreviewMutations && (
              <button
                type="button"
                onClick={() => {
                  void handlePreview();
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
                style={{
                  borderColor: "var(--border-strong)",
                  backgroundColor: "var(--bg-surface)",
                  color: "var(--text-primary)",
                }}
              >
                <Eye className="h-3 w-3" />
                {t("grid.previewSql")}
              </button>
            )}
            <button
              type="button"
              onClick={handleDiscard}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px]"
              style={{
                borderColor: "var(--border-strong)",
                backgroundColor: "var(--bg-surface)",
                color: "var(--text-secondary)",
              }}
            >
              <RotateCcw className="h-3 w-3" />
              {t("grid.discard")}
            </button>
            <button
              type="button"
              disabled={isCommitting}
              onClick={() => {
                void handleCommit();
              }}
              className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-0.5 text-[11px] font-medium disabled:opacity-50"
              style={{
                backgroundColor: "var(--success)",
                color: "#052e16",
              }}
            >
              {isCommitting && <Loader2 className="h-3 w-3 animate-spin" />}
              {isCommitting ? t("grid.committing") : t("grid.commit")}
            </button>
          </div>
        </div>
      )}

      {commitError && (
        <div
          className="border-b px-3 py-1.5 font-mono text-xs break-all"
          style={{
            borderColor: "var(--danger)",
            backgroundColor: "rgba(239, 68, 68, 0.1)",
            color: "var(--danger)",
          }}
        >
          {commitError}
        </div>
      )}

      {/* Main grid + optional Cell Inspector (or Record Form View) */}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        {viewMode === "form" ? (
          <div className="min-h-0 flex-1 overflow-hidden">
            <RecordFormView
              columns={result.columns}
              rows={result.rows}
              visibleRowIndices={visibleRowIndices}
              pendingInserts={pendingInserts}
              dirtyEdits={dirtyEdits}
              pendingDeletes={pendingDeletes}
              primaryKeyColumns={primaryKeyColumns}
              canEdit={canEdit}
              activePos={formPos}
              onChangePos={setFormPos}
              onEditCell={applyCellDraft}
              onToggleDelete={(rowIdx) =>
                setPendingDeletes((prev) => {
                  const next = { ...prev };
                  if (next[rowIdx]) delete next[rowIdx];
                  else next[rowIdx] = true;
                  return next;
                })
              }
              onCopyValue={(txt) => {
                void copyTextSafe(txt).then((ok) => {
                  if (ok) flashCopied("cell");
                });
              }}
              onClose={() => setViewMode("grid")}
            />
          </div>
        ) : (
        <>
        <div
          ref={scrollRef}
          className="relative min-h-0 flex-1 overflow-auto font-mono text-xs select-text"
          style={{ backgroundColor: "var(--bg-canvas)" }}
        >
          <div style={{ width: totalWidth, minWidth: "100%" }}>
            {/* Sticky header */}
            <div
              className="sticky top-0 z-10 flex border-b"
              style={{
                backgroundColor: "var(--bg-elevated)",
                borderColor: "var(--border-strong)",
              }}
            >
              <div
                className="flex shrink-0 items-center justify-center border-r px-2 py-1.5 text-[11px]"
                style={{
                  width: ROW_NUM_WIDTH,
                  borderColor: "var(--border-subtle)",
                  color: "var(--text-muted)",
                }}
              >
                #
              </div>
              {result.columns.map((col, idx) => {
                const width = colWidths[idx] ?? DEFAULT_COL_WIDTH;
                const isSorted = sort?.column === col.name;
                return (
                  <div
                    key={`${col.name}-${idx}`}
                    onClick={() => onSort?.(col.name)}
                    className={`relative flex shrink-0 flex-col justify-center border-r px-2.5 py-1.5 ${
                      onSort ? "cursor-pointer hover:bg-white/5" : ""
                    }`}
                    style={{
                      width,
                      borderColor: "var(--border-subtle)",
                    }}
                  >
                    <div className="flex items-center gap-1">
                      <span
                        className="truncate font-semibold"
                        style={{ color: "var(--text-primary)" }}
                        title={col.name}
                      >
                        {col.name}
                      </span>
                      {isSorted &&
                        (sort.direction === "asc" ? (
                          <ArrowUp className="h-3 w-3 shrink-0" style={{ color: "var(--accent)" }} />
                        ) : (
                          <ArrowDown
                            className="h-3 w-3 shrink-0"
                            style={{ color: "var(--accent)" }}
                          />
                        ))}
                    </div>
                    <span
                      className="truncate text-[10px] font-normal"
                      style={{ color: "var(--text-muted)" }}
                    >
                      {col.data_type}
                    </span>
                    <div
                      onMouseDown={(e) => startColumnResize(idx, e)}
                      onClick={(e) => e.stopPropagation()}
                      className="absolute top-0 right-0 h-full w-1.5 cursor-col-resize hover:bg-sky-400/50"
                    />
                  </div>
                );
              })}
            </div>

            {/* Virtual rows */}
            {visibleRowIndices.length === 0 ? (
              <div
                className="p-6 text-center font-sans text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                {localSearch.trim() ? t("grid.noSearchMatches") : t("grid.noRows")}
              </div>
            ) : (
              <div
                className="relative"
                style={{ height: rowVirtualizer.getTotalSize(), width: "100%" }}
              >
                {rowVirtualizer.getVirtualItems().map((vRow) => {
                  const actualRowIdx = visibleRowIndices[vRow.index];
                  const isNewRow = actualRowIdx >= result.rows.length;
                  const newRowIdx = actualRowIdx - result.rows.length;
                  const isDeleted = !isNewRow && Boolean(pendingDeletes[actualRowIdx]);
                  const isEven = vRow.index % 2 === 0;
                  return (
                    <div
                      key={vRow.key}
                      className="absolute left-0 flex w-full border-b"
                      style={{
                        top: 0,
                        height: ROW_HEIGHT,
                        transform: `translateY(${vRow.start}px)`,
                        borderColor: "var(--border-subtle)",
                        backgroundColor: isDeleted
                          ? "rgba(239, 68, 68, 0.14)"
                          : isNewRow
                            ? "rgba(34, 197, 94, 0.1)"
                            : isEven
                              ? "transparent"
                              : "rgba(128, 128, 148, 0.04)",
                        textDecoration: isDeleted ? "line-through" : "none",
                      }}
                    >
                      <div
                        className="flex shrink-0 items-center justify-end border-r px-2 text-[11px]"
                        style={{
                          width: ROW_NUM_WIDTH,
                          borderColor: "var(--border-subtle)",
                          color: isNewRow ? "var(--success)" : "var(--text-muted)",
                        }}
                      >
                        {isNewRow
                          ? "+"
                          : (pagination ? (pagination.page - 1) * pagination.pageSize : 0) +
                            actualRowIdx +
                            1}
                      </div>
                      {result.columns.map((_, colIdx) => {
                        const width = colWidths[colIdx] ?? DEFAULT_COL_WIDTH;
                        const isSelected =
                          selectedCell?.rowIdx === actualRowIdx && selectedCell?.colIdx === colIdx;
                        const isEditing =
                          editingCell !== null &&
                          editingCell.isNew === isNewRow &&
                          editingCell.rowIdx === (isNewRow ? newRowIdx : actualRowIdx) &&
                          editingCell.colIdx === colIdx;

                        let displayText = "";
                        let isNull = false;
                        let isDefaultPlaceholder = false;
                        let isDirty = false;
                        let alignRight = false;

                        if (isNewRow) {
                          const d = pendingInserts[newRowIdx]?.[colIdx];
                          if (!d) {
                            isDefaultPlaceholder = true;
                            displayText = t("grid.defaultPlaceholder");
                          } else {
                            isNull = d.isNull;
                            displayText = isNull ? "NULL" : d.value;
                          }
                        } else {
                          const dirty = dirtyEdits[actualRowIdx]?.[colIdx];
                          const origCell = result.rows[actualRowIdx][colIdx] ?? {
                            type: "null" as const,
                          };
                          if (dirty) {
                            isDirty = true;
                            isNull = dirty.isNull;
                            displayText = isNull ? "NULL" : dirty.value;
                          } else {
                            isNull = origCell.type === "null";
                            displayText = formatCellText(origCell);
                            alignRight = isNumericCell(origCell);
                          }
                        }

                        if (isEditing && editingCell) {
                          return (
                            <div
                              key={colIdx}
                              className="flex shrink-0 items-center gap-1 border-r px-1"
                              style={{
                                width,
                                borderColor: "var(--accent)",
                                backgroundColor: "var(--bg-surface)",
                              }}
                            >
                              <input
                                type="text"
                                autoFocus
                                disabled={editingCell.draft.isNull}
                                value={editingCell.draft.value}
                                onChange={(e) =>
                                  setEditingCell({
                                    ...editingCell,
                                    draft: { value: e.target.value, isNull: false },
                                  })
                                }
                                onKeyDown={(e) => {
                                  if (e.key === "Enter") {
                                    e.preventDefault();
                                    commitInlineEdit();
                                  } else if (e.key === "Escape") {
                                    e.preventDefault();
                                    setEditingCell(null);
                                  }
                                }}
                                onBlur={commitInlineEdit}
                                className="min-w-0 flex-1 bg-transparent text-xs outline-none disabled:opacity-40"
                                style={{ color: "var(--text-primary)" }}
                              />
                              <button
                                type="button"
                                onMouseDown={(e) => {
                                  e.preventDefault();
                                  setEditingCell({
                                    ...editingCell,
                                    draft: {
                                      value: editingCell.draft.value,
                                      isNull: !editingCell.draft.isNull,
                                    },
                                  });
                                }}
                                className="shrink-0 cursor-pointer rounded px-1 text-[10px]"
                                style={{
                                  backgroundColor: editingCell.draft.isNull
                                    ? "var(--accent)"
                                    : "var(--bg-elevated)",
                                  color: editingCell.draft.isNull ? "var(--accent-fg)" : "var(--text-muted)",
                                }}
                              >
                                {t("grid.setNull")}
                              </button>
                            </div>
                          );
                        }

                        return (
                          <div
                            key={colIdx}
                            onClick={() => setSelectedCell({ rowIdx: actualRowIdx, colIdx })}
                            onContextMenu={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              setSelectedCell({ rowIdx: actualRowIdx, colIdx });

                              const effectiveRowCells: CellValue[] = result.columns.map((_, cIdx) => {
                                if (isNewRow) {
                                  const d = pendingInserts[newRowIdx]?.[cIdx];
                                  if (!d || d.isNull) return { type: "null" as const };
                                  return { type: "text" as const, value: d.value };
                                }
                                const dirty = dirtyEdits[actualRowIdx]?.[cIdx];
                                if (dirty) {
                                  return dirty.isNull
                                    ? { type: "null" as const }
                                    : { type: "text" as const, value: dirty.value };
                                }
                                return result.rows[actualRowIdx][cIdx] ?? { type: "null" as const };
                              });

                              const cellVal = effectiveRowCells[colIdx] ?? { type: "null" as const };
                              const colMeta = result.columns[colIdx];
                              const items: ContextMenuItem[] = [
                                {
                                  label: t("grid.ctxCopyCell"),
                                  onClick: () => {
                                    void navigator.clipboard
                                      .writeText(formatCellPretty(cellVal))
                                      .then(() => flashCopied("cell"));
                                  },
                                },
                                {
                                  label: t("grid.ctxOpenFormView"),
                                  icon: <LayoutList className="h-3.5 w-3.5" />,
                                  onClick: () => openFormAtRow(actualRowIdx),
                                },
                                {
                                  label: t("grid.ctxCopyRowTsv"),
                                  dividerBefore: true,
                                  onClick: () => {
                                    const tsv = effectiveRowCells
                                      .map((c) => formatCellText(c).replaceAll(/[\t\r\n]+/g, " "))
                                      .join("\t");
                                    void navigator.clipboard
                                      .writeText(tsv)
                                      .then(() => flashCopied("tsv"));
                                  },
                                },
                                {
                                  label: t("grid.ctxCopyRowCsv"),
                                  onClick: () => {
                                    const csv = effectiveRowCells.map(formatCellCsv).join(",");
                                    void navigator.clipboard
                                      .writeText(csv)
                                      .then(() => flashCopied("csv"));
                                  },
                                },
                                {
                                  label: t("grid.ctxCopyRowJson"),
                                  onClick: () => {
                                    const obj: Record<string, string | number | boolean | null> = {};
                                    result.columns.forEach((col, i) => {
                                      const c = effectiveRowCells[i];
                                      if (!c || c.type === "null") obj[col.name] = null;
                                      else if (c.type === "bool" || c.type === "float")
                                        obj[col.name] = c.value;
                                      else obj[col.name] = c.value;
                                    });
                                    void navigator.clipboard
                                      .writeText(JSON.stringify(obj, null, 2))
                                      .then(() => flashCopied("json"));
                                  },
                                },
                                {
                                  label: t("grid.ctxCopyInsert"),
                                  dividerBefore: true,
                                  onClick: () => {
                                    const sql = buildInsertSql(
                                      sqlTarget,
                                      result.columns,
                                      [effectiveRowCells],
                                      dialect,
                                    );
                                    void navigator.clipboard
                                      .writeText(sql)
                                      .then(() => flashCopied("sql"));
                                  },
                                },
                                {
                                  label: t("grid.ctxCopyUpdate"),
                                  onClick: () => {
                                    const sql = buildUpdateSql(
                                      sqlTarget,
                                      result.columns,
                                      effectiveRowCells,
                                      primaryKeyColumns,
                                      dialect,
                                    );
                                    void navigator.clipboard
                                      .writeText(sql)
                                      .then(() => flashCopied("sql"));
                                  },
                                },
                                {
                                  label: t("grid.ctxCopyInClause"),
                                  onClick: () => {
                                    const vals: CellValue[] = visibleRowIndices.map((rIdx) => {
                                      if (rIdx >= result.rows.length) {
                                        const d = pendingInserts[rIdx - result.rows.length]?.[colIdx];
                                        if (!d || d.isNull) return { type: "null" as const };
                                        return { type: "text" as const, value: d.value };
                                      }
                                      const d = dirtyEdits[rIdx]?.[colIdx];
                                      if (d) {
                                        return d.isNull
                                          ? { type: "null" as const }
                                          : { type: "text" as const, value: d.value };
                                      }
                                      return result.rows[rIdx]?.[colIdx] ?? { type: "null" as const };
                                    });
                                    const clause = buildInClauseSql(colMeta.name, vals, dialect);
                                    void navigator.clipboard
                                      .writeText(clause)
                                      .then(() => flashCopied("sql"));
                                  },
                                },
                              ];

                              if (canEdit) {
                                items.push(
                                  {
                                    label: t("grid.ctxEditCell"),
                                    dividerBefore: true,
                                    disabled: isDeleted,
                                    onClick: () => {
                                      const draft = isNewRow
                                        ? (pendingInserts[newRowIdx]?.[colIdx] ?? {
                                            value: "",
                                            isNull: false,
                                          })
                                        : (dirtyEdits[actualRowIdx]?.[colIdx] ??
                                          cellToDraft(
                                            result.rows[actualRowIdx][colIdx] ?? {
                                              type: "null" as const,
                                            },
                                          ));
                                      setEditingCell({
                                        isNew: isNewRow,
                                        rowIdx: isNewRow ? newRowIdx : actualRowIdx,
                                        colIdx,
                                        draft: { ...draft },
                                      });
                                    },
                                  },
                                  {
                                    label: t("grid.ctxSetNull"),
                                    disabled: isDeleted,
                                    onClick: () => {
                                      if (isNewRow) {
                                        setPendingInserts((prev) =>
                                          prev.map((rowObj, idx) =>
                                            idx === newRowIdx
                                              ? {
                                                  ...rowObj,
                                                  [colIdx]: { value: "", isNull: true },
                                                }
                                              : rowObj,
                                          ),
                                        );
                                      } else {
                                        setDirtyEdits((prev) => ({
                                          ...prev,
                                          [actualRowIdx]: {
                                            ...(prev[actualRowIdx] ?? {}),
                                            [colIdx]: { value: "", isNull: true },
                                          },
                                        }));
                                      }
                                    },
                                  },
                                );
                                if (!isNewRow) {
                                  items.push({
                                    label: isDeleted
                                      ? t("grid.ctxUndoDeleteRow")
                                      : t("grid.ctxDeleteRow"),
                                    danger: !isDeleted,
                                    dividerBefore: true,
                                    onClick: () => {
                                      setPendingDeletes((prev) => {
                                        const next = { ...prev };
                                        if (next[actualRowIdx]) delete next[actualRowIdx];
                                        else next[actualRowIdx] = true;
                                        return next;
                                      });
                                    },
                                  });
                                }
                              }

                              setCtxMenu({ x: e.clientX, y: e.clientY, items });
                            }}
                            onDoubleClick={() => {
                              if (!canEdit || isDeleted) return;
                              const draft = isNewRow
                                ? (pendingInserts[newRowIdx]?.[colIdx] ?? {
                                    value: "",
                                    isNull: false,
                                  })
                                : (dirtyEdits[actualRowIdx]?.[colIdx] ??
                                  cellToDraft(
                                    result.rows[actualRowIdx][colIdx] ?? { type: "null" as const },
                                  ));
                              setEditingCell({
                                isNew: isNewRow,
                                rowIdx: isNewRow ? newRowIdx : actualRowIdx,
                                colIdx,
                                draft: { ...draft },
                              });
                            }}
                            className={`flex shrink-0 cursor-pointer items-center truncate border-r px-2.5 ${
                              alignRight ? "justify-end" : "justify-start"
                            }`}
                            style={{
                              width,
                              borderColor: "var(--border-subtle)",
                              backgroundColor: isDirty
                                ? "rgba(245, 158, 11, 0.18)"
                                : isSelected
                                  ? "var(--accent-soft)"
                                  : undefined,
                              color: isNull || isDefaultPlaceholder
                                ? "var(--text-muted)"
                                : alignRight
                                  ? "var(--accent)"
                                  : "var(--text-primary)",
                              fontStyle: isNull || isDefaultPlaceholder ? "italic" : "normal",
                            }}
                          >
                            <span className="truncate">{displayText}</span>
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>

        {/* Cell Inspector side panel */}
        {inspectedCell && inspectedColumn && (
          <aside
            className="flex w-72 shrink-0 flex-col border-l"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-subtle)",
            }}
          >
            <div
              className="flex h-8 shrink-0 items-center justify-between border-b px-3 text-xs"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <span className="font-semibold" style={{ color: "var(--text-secondary)" }}>
                {t("grid.inspectorTitle")}
              </span>
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => {
                    void navigator.clipboard
                      .writeText(formatCellPretty(inspectedCell))
                      .then(() => flashCopied("cell"));
                  }}
                  title={t("grid.copyCell")}
                  className="flex h-5 cursor-pointer items-center gap-1 rounded px-1.5 text-[11px] opacity-80 hover:opacity-100"
                  style={{
                    color: copiedFormat === "cell" ? "var(--success)" : "var(--text-secondary)",
                  }}
                >
                  {copiedFormat === "cell" ? (
                    <Check className="h-3 w-3" />
                  ) : (
                    <Copy className="h-3 w-3" />
                  )}
                  {copiedFormat === "cell" ? t("grid.copied") : t("grid.copyCell")}
                </button>
                <button
                  type="button"
                  onClick={() => setSelectedCell(null)}
                  title={t("grid.closeInspector")}
                  className="flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
            <div
              className="border-b px-3 py-1.5 font-mono text-[11px]"
              style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
            >
              <span style={{ color: "var(--text-primary)" }}>{inspectedColumn.name}</span> ·{" "}
              {inspectedColumn.data_type} ({inspectedCell.type})
            </div>
            <pre className="flex-1 overflow-auto p-3 font-mono text-xs break-all whitespace-pre-wrap select-text">
              {formatCellPretty(inspectedCell)}
            </pre>
          </aside>
        )}
        </>
        )}
      </div>

      {/* Optional pagination footer */}
      {pagination && (
        <div
          className="flex h-9 shrink-0 items-center justify-between border-t px-3 text-xs"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
            color: "var(--text-secondary)",
          }}
        >
          <div className="flex items-center gap-3 font-mono">
            <span>{t("table.pageInfo", { page: pagination.page })}</span>
            {pagination.totalRows !== null && (
              <span style={{ color: "var(--text-muted)" }}>
                {t("table.rowsTotal", { total: pagination.totalRows })}
              </span>
            )}
          </div>

          <div className="flex items-center gap-2">
            <select
              value={pagination.pageSize}
              onChange={(e) => pagination.onPageSizeChange(Number(e.target.value))}
              className="rounded border px-2 py-0.5 font-mono text-xs outline-none"
              style={{
                backgroundColor: "var(--bg-canvas)",
                borderColor: "var(--border-strong)",
                color: "var(--text-primary)",
              }}
            >
              {[100, 200, 500, 1000].map((sz) => (
                <option key={sz} value={sz}>
                  {sz} / page
                </option>
              ))}
            </select>

            <button
              type="button"
              disabled={pagination.page <= 1}
              onClick={() => pagination.onPageChange(pagination.page - 1)}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 disabled:cursor-not-allowed disabled:opacity-40"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              <ChevronLeft className="h-3.5 w-3.5" />
              {t("table.prev")}
            </button>

            <button
              type="button"
              disabled={!pagination.hasMore}
              onClick={() => pagination.onPageChange(pagination.page + 1)}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 disabled:cursor-not-allowed disabled:opacity-40"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              {t("table.next")}
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Preview SQL Modal */}
      {previewSqls && (
        <div
          className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setPreviewSqls(null);
          }}
        >
          <div
            className="dbcat-modal flex max-h-[80vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border"
            style={{
              backgroundColor: "var(--bg-surface)",
              borderColor: "var(--border-strong)",
            }}
          >
            <div
              className="flex items-center justify-between border-b px-4 py-3"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <h3 className="text-sm font-semibold">{t("grid.previewTitle")}</h3>
              <button
                type="button"
                onClick={() => setPreviewSqls(null)}
                className="flex h-6 w-6 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <pre className="flex-1 overflow-auto p-4 font-mono text-xs leading-6 whitespace-pre-wrap select-text">
              {previewSqls.join("\n")}
            </pre>
            <div
              className="flex justify-end border-t px-4 py-2.5"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-elevated)",
              }}
            >
              <button
                type="button"
                onClick={() => setPreviewSqls(null)}
                className="cursor-pointer rounded border px-3 py-1 text-xs"
                style={{ borderColor: "var(--border-strong)" }}
              >
                {t("grid.closePreview")}
              </button>
            </div>
          </div>
        </div>
      )}
      {ctxMenu && (
        <ContextMenu
          x={ctxMenu.x}
          y={ctxMenu.y}
          items={ctxMenu.items}
          onClose={() => setCtxMenu(null)}
        />
      )}
    </div>
  );
}
