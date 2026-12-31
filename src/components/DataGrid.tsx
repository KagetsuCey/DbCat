import { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Check, ChevronLeft, ChevronRight, Copy, X } from "lucide-react";
import { useI18n } from "@/i18n";
import type { CellValue, ColumnMeta, QueryResultSet } from "@/lib/ipc";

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

export function DataGrid({ result, pagination }: DataGridProps) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  const [colWidths, setColWidths] = useState<number[]>([]);
  const [selectedCell, setSelectedCell] = useState<{
    rowIdx: number;
    colIdx: number;
  } | null>(null);
  const [copiedFormat, setCopiedFormat] = useState<string | null>(null);

  useEffect(() => {
    setColWidths(result.columns.map((c) => Math.max(120, Math.min(280, c.name.length * 10 + 70))));
    setSelectedCell(null);
  }, [result.columns]);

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

  const rowVirtualizer = useVirtualizer({
    count: result.rows.length,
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

  const flashCopied = (label: string) => {
    setCopiedFormat(label);
    setTimeout(() => {
      setCopiedFormat((prev) => (prev === label ? null : prev));
    }, 1500);
  };

  const copyAs = async (format: "tsv" | "csv" | "json") => {
    let text = "";
    if (format === "tsv") {
      const header = result.columns.map((c) => c.name).join("\t");
      const body = result.rows.map((row) =>
        row.map((cell) => (cell.type === "null" ? "" : formatCellText(cell).replaceAll("\t", " "))).join("\t"),
      );
      text = [header, ...body].join("\n");
    } else if (format === "csv") {
      const header = result.columns
        .map((c) => (c.name.includes(",") ? `"${c.name.replaceAll('"', '""')}"` : c.name))
        .join(",");
      const body = result.rows.map((row) => row.map(formatCellCsv).join(","));
      text = [header, ...body].join("\n");
    } else {
      const objects = result.rows.map((row) => {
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
      // ignore clipboard errors in restricted environments
    }
  };

  const inspectedColumn: ColumnMeta | undefined =
    selectedCell ? result.columns[selectedCell.colIdx] : undefined;
  const inspectedCell: CellValue | undefined =
    selectedCell ? result.rows[selectedCell.rowIdx]?.[selectedCell.colIdx] : undefined;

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
        className="flex h-9 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
          color: "var(--text-secondary)",
        }}
      >
        <div className="flex items-center gap-3 font-mono">
          <span>{t("grid.rows", { count: result.rows.length })}</span>
          <span style={{ color: "var(--text-muted)" }}>
            {t("grid.duration", { ms: result.duration_ms })}
          </span>
          {result.truncated && (
            <span
              className="rounded px-1.5 py-0.5 text-[11px] font-medium"
              style={{
                backgroundColor: "rgba(245, 158, 11, 0.16)",
                color: "var(--warning)",
              }}
            >
              {t("grid.truncated")}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5">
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

      {/* Main grid + optional Cell Inspector */}
      <div className="flex min-h-0 flex-1 overflow-hidden">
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
                return (
                  <div
                    key={`${col.name}-${idx}`}
                    className="relative flex shrink-0 flex-col justify-center border-r px-2.5 py-1.5"
                    style={{
                      width,
                      borderColor: "var(--border-subtle)",
                    }}
                  >
                    <span
                      className="truncate font-semibold"
                      style={{ color: "var(--text-primary)" }}
                      title={col.name}
                    >
                      {col.name}
                    </span>
                    <span
                      className="truncate text-[10px] font-normal"
                      style={{ color: "var(--text-muted)" }}
                    >
                      {col.data_type}
                    </span>
                    <div
                      onMouseDown={(e) => startColumnResize(idx, e)}
                      className="absolute top-0 right-0 h-full w-1.5 cursor-col-resize hover:bg-sky-400/50"
                    />
                  </div>
                );
              })}
            </div>

            {/* Virtual rows */}
            {result.rows.length === 0 ? (
              <div className="p-6 text-center font-sans text-xs" style={{ color: "var(--text-muted)" }}>
                {t("grid.noRows")}
              </div>
            ) : (
              <div
                className="relative"
                style={{ height: rowVirtualizer.getTotalSize(), width: "100%" }}
              >
                {rowVirtualizer.getVirtualItems().map((vRow) => {
                  const row = result.rows[vRow.index];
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
                        backgroundColor: isEven ? "transparent" : "rgba(128, 128, 148, 0.04)",
                      }}
                    >
                      <div
                        className="flex shrink-0 items-center justify-end border-r px-2 text-[11px]"
                        style={{
                          width: ROW_NUM_WIDTH,
                          borderColor: "var(--border-subtle)",
                          color: "var(--text-muted)",
                        }}
                      >
                        {(pagination ? (pagination.page - 1) * pagination.pageSize : 0) +
                          vRow.index +
                          1}
                      </div>
                      {result.columns.map((_, colIdx) => {
                        const cell = row[colIdx] ?? { type: "null" as const };
                        const isSelected =
                          selectedCell?.rowIdx === vRow.index && selectedCell?.colIdx === colIdx;
                        const width = colWidths[colIdx] ?? DEFAULT_COL_WIDTH;
                        return (
                          <div
                            key={colIdx}
                            onClick={() => setSelectedCell({ rowIdx: vRow.index, colIdx })}
                            className={`flex shrink-0 cursor-pointer items-center truncate border-r px-2.5 ${
                              isNumericCell(cell) ? "justify-end" : "justify-start"
                            }`}
                            style={{
                              width,
                              borderColor: "var(--border-subtle)",
                              backgroundColor: isSelected ? "var(--accent-soft)" : undefined,
                              color:
                                cell.type === "null"
                                  ? "var(--text-muted)"
                                  : isNumericCell(cell)
                                    ? "var(--accent)"
                                    : "var(--text-primary)",
                              fontStyle: cell.type === "null" ? "italic" : "normal",
                            }}
                          >
                            <span className="truncate">{formatCellText(cell)}</span>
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
    </div>
  );
}
