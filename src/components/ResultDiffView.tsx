import { useMemo, useState } from "react";
import { ArrowLeftRight } from "lucide-react";
import { useI18n } from "@/i18n";
import { formatCellText } from "@/lib/format";
import type { QueryResultSet } from "@/lib/ipc";
import { compareResultSets } from "@/lib/resultDiff";

export interface ComparableResultOption {
  id: string;
  label: string;
  result: QueryResultSet;
}

interface ResultDiffViewProps {
  options: ComparableResultOption[];
  defaultLeftId?: string;
  defaultRightId?: string;
}

export function ResultDiffView({ options, defaultLeftId, defaultRightId }: ResultDiffViewProps) {
  const { t } = useI18n();
  const [leftId, setLeftId] = useState(
    () => defaultLeftId ?? options[0]?.id ?? "",
  );
  const [rightId, setRightId] = useState(
    () => defaultRightId ?? options[1]?.id ?? options[0]?.id ?? "",
  );
  const [keyColumn, setKeyColumn] = useState<string>("");
  const [onlyDiffs, setOnlyDiffs] = useState(false);

  const leftOpt = options.find((o) => o.id === leftId) ?? options[0];
  const rightOpt = options.find((o) => o.id === rightId) ?? options[1] ?? options[0];

  const commonColumns = useMemo(() => {
    if (!leftOpt || !rightOpt) return [];
    const rightSet = new Set(rightOpt.result.columns.map((c) => c.name));
    return leftOpt.result.columns
      .map((c) => c.name)
      .filter((name) => rightSet.has(name));
  }, [leftOpt, rightOpt]);

  const diff = useMemo(() => {
    if (!leftOpt || !rightOpt) return null;
    return compareResultSets(leftOpt.result, rightOpt.result, keyColumn || null);
  }, [leftOpt, rightOpt, keyColumn]);

  if (!diff || options.length < 2) {
    return (
      <div
        className="flex h-full items-center justify-center text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        {t("resultDiff.needTwoSets")}
      </div>
    );
  }

  const visibleRows = onlyDiffs ? diff.rows.filter((r) => r.status !== "same") : diff.rows;

  return (
    <div className="flex h-full flex-col overflow-hidden">
      <div
        className="flex flex-wrap items-center gap-2 border-b px-3 py-1.5 text-[11px]"
        style={{
          borderColor: "var(--border-subtle)",
          backgroundColor: "var(--bg-surface)",
        }}
      >
        <label className="flex items-center gap-1">
          <span style={{ color: "var(--text-muted)" }}>{t("resultDiff.leftLabel")}</span>
          <select
            value={leftOpt.id}
            onChange={(e) => setLeftId(e.target.value)}
            className="rounded border px-1.5 py-0.5 text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            {options.map((o) => (
              <option key={o.id} value={o.id}>
                {o.label}
              </option>
            ))}
          </select>
        </label>

        <button
          type="button"
          onClick={() => {
            const l = leftOpt.id;
            const r = rightOpt.id;
            setLeftId(r);
            setRightId(l);
          }}
          title={t("resultDiff.swap")}
          className="dbcat-icon-btn rounded border p-1"
          style={{
            borderColor: "var(--border-subtle)",
            color: "var(--text-secondary)",
          }}
        >
          <ArrowLeftRight className="h-3 w-3" />
        </button>

        <label className="flex items-center gap-1">
          <span style={{ color: "var(--text-muted)" }}>{t("resultDiff.rightLabel")}</span>
          <select
            value={rightOpt.id}
            onChange={(e) => setRightId(e.target.value)}
            className="rounded border px-1.5 py-0.5 text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            {options.map((o) => (
              <option key={o.id} value={o.id}>
                {o.label}
              </option>
            ))}
          </select>
        </label>

        <label className="flex items-center gap-1">
          <span style={{ color: "var(--text-muted)" }}>{t("resultDiff.keyColumn")}</span>
          <select
            value={keyColumn}
            onChange={(e) => setKeyColumn(e.target.value)}
            className="rounded border px-1.5 py-0.5 text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            <option value="">{t("resultDiff.byRowIndex")}</option>
            {commonColumns.map((col) => (
              <option key={col} value={col}>
                {col}
              </option>
            ))}
          </select>
        </label>

        <label className="flex cursor-pointer items-center gap-1" style={{ color: "var(--text-secondary)" }}>
          <input
            type="checkbox"
            checked={onlyDiffs}
            onChange={(e) => setOnlyDiffs(e.target.checked)}
          />
          <span>{t("resultDiff.onlyDiffs")}</span>
        </label>

        <div className="ml-auto flex items-center gap-1.5 text-[10px]">
          <span className="rounded px-1.5 py-0.5" style={{ backgroundColor: "var(--bg-elevated)", color: "var(--text-secondary)" }}>
            {t("resultDiff.total")}: {diff.total}
          </span>
          <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-emerald-400">
            {t("resultDiff.added")}: {diff.added}
          </span>
          <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-amber-400">
            {t("resultDiff.changed")}: {diff.changed}
          </span>
          <span className="rounded bg-rose-500/15 px-1.5 py-0.5 text-rose-400">
            {t("resultDiff.removed")}: {diff.removed}
          </span>
          <span className="rounded px-1.5 py-0.5" style={{ backgroundColor: "var(--bg-canvas)", color: "var(--text-muted)" }}>
            {t("resultDiff.same")}: {diff.same}
          </span>
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-auto">
        {visibleRows.length === 0 ? (
          <div className="flex h-full items-center justify-center text-xs" style={{ color: "var(--text-muted)" }}>
            {t("resultDiff.noDiffs")}
          </div>
        ) : (
          <table className="w-full border-collapse text-left font-mono text-[11px]">
            <thead className="sticky top-0 z-10" style={{ backgroundColor: "var(--bg-surface)" }}>
              <tr>
                <th
                  className="border-r border-b px-2 py-1 font-sans text-[10px] font-semibold"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
                >
                  {t("resultDiff.columnKey")}
                </th>
                <th
                  className="border-r border-b px-2 py-1 font-sans text-[10px] font-semibold"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
                >
                  {t("resultDiff.status")}
                </th>
                {diff.columns.map((col) => (
                  <th
                    key={col}
                    className="border-r border-b px-2 py-1 font-sans text-[10px] font-semibold whitespace-nowrap"
                    style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                  >
                    {col}
                    {diff.leftOnlyColumns.includes(col) && (
                      <span className="ml-1 text-rose-400">(-R)</span>
                    )}
                    {diff.rightOnlyColumns.includes(col) && (
                      <span className="ml-1 text-emerald-400">(-L)</span>
                    )}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {visibleRows.map((row, idx) => {
                const rowBg =
                  row.status === "added"
                    ? "rgba(16,185,129,0.09)"
                    : row.status === "removed"
                      ? "rgba(244,63,94,0.09)"
                      : row.status === "changed"
                        ? "rgba(245,158,11,0.06)"
                        : "transparent";
                const statusColor =
                  row.status === "added"
                    ? "#34d399"
                    : row.status === "removed"
                      ? "#fb7185"
                      : row.status === "changed"
                        ? "#fbbf24"
                        : "var(--text-muted)";

                return (
                  <tr key={`${row.keyLabel}-${idx}`} style={{ backgroundColor: rowBg }}>
                    <td
                      className="border-r border-b px-2 py-1 whitespace-nowrap"
                      style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                    >
                      {row.keyLabel}
                    </td>
                    <td
                      className="border-r border-b px-2 py-1 font-sans text-[10px] font-medium whitespace-nowrap"
                      style={{ borderColor: "var(--border-subtle)", color: statusColor }}
                    >
                      {row.status}
                    </td>
                    {diff.columns.map((col) => {
                      const cell = row.cells[col];
                      const cellBg = cell.changed ? "rgba(245,158,11,0.18)" : undefined;
                      const displayVal = () => {
                        if (row.status === "added") {
                          return cell.right ? formatCellText(cell.right) : "—";
                        }
                        if (row.status === "removed") {
                          return cell.left ? formatCellText(cell.left) : "—";
                        }
                        if (cell.changed) {
                          const l = cell.left ? formatCellText(cell.left) : "—";
                          const r = cell.right ? formatCellText(cell.right) : "—";
                          return `${l} → ${r}`;
                        }
                        const v = cell.right ?? cell.left;
                        return v ? formatCellText(v) : "—";
                      };
                      return (
                        <td
                          key={col}
                          className="max-w-[260px] truncate border-r border-b px-2 py-1"
                          style={{
                            borderColor: "var(--border-subtle)",
                            backgroundColor: cellBg,
                            color: cell.changed ? "#fbbf24" : "var(--text-primary)",
                          }}
                          title={displayVal()}
                        >
                          {displayVal()}
                        </td>
                      );
                    })}
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
