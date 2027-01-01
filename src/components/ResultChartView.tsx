import { useEffect, useMemo, useState } from "react";
import { BarChart3, LineChart, PieChart } from "lucide-react";
import { useI18n } from "@/i18n";
import type { CellValue, QueryResultSet } from "@/lib/ipc";

type ChartKind = "bar" | "line" | "pie";

interface ChartPoint {
  label: string;
  value: number;
}

const PIE_PALETTE = [
  "#38bdf8",
  "#818cf8",
  "#34d399",
  "#fbbf24",
  "#fb7185",
  "#22d3ee",
  "#a78bfa",
  "#fb923c",
  "#4ade80",
  "#f472b6",
  "#60a5fa",
  "#94a3b8",
];

const NUM_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

function cellToNumber(cell: CellValue | undefined): number | null {
  if (!cell || cell.type === "null" || cell.type === "bytes" || cell.type === "bool") return null;
  if (cell.type === "float") return Number.isFinite(cell.value) ? cell.value : null;
  if (cell.type === "int" || cell.type === "decimal") {
    const n = Number(cell.value);
    return Number.isFinite(n) ? n : null;
  }
  if (cell.type === "text") {
    const t = cell.value.trim();
    if (NUM_RE.test(t)) {
      const n = Number(t);
      return Number.isFinite(n) ? n : null;
    }
  }
  return null;
}

function cellToLabel(cell: CellValue | undefined): string {
  if (!cell || cell.type === "null") return "NULL";
  if (cell.type === "bool") return cell.value ? "true" : "false";
  if (cell.type === "float") return String(cell.value);
  return cell.value;
}

function formatCompact(n: number): string {
  const abs = Math.abs(n);
  if (abs >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(1)}B`;
  if (abs >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (abs >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  if (Number.isInteger(n)) return String(n);
  return n.toFixed(Math.abs(n) < 10 ? 2 : 1);
}

function truncateLabel(label: string, maxLen = 14): string {
  return label.length > maxLen ? `${label.slice(0, maxLen - 1)}…` : label;
}

export function ResultChartView({ result }: { result: QueryResultSet }) {
  const { t } = useI18n();

  const numericColIndices = useMemo(() => {
    const sampleLen = Math.min(200, result.rows.length);
    const out: number[] = [];
    for (let ci = 0; ci < result.columns.length; ci += 1) {
      let seen = 0;
      let numeric = 0;
      for (let ri = 0; ri < sampleLen; ri += 1) {
        const cell = result.rows[ri][ci];
        if (!cell || cell.type === "null") continue;
        seen += 1;
        if (cellToNumber(cell) !== null) numeric += 1;
      }
      if (seen > 0 && numeric / seen >= 0.8) {
        out.push(ci);
      } else if (
        seen === 0 &&
        /(int|decimal|numeric|float|double|real|number|money|bigint)/i.test(
          result.columns[ci].data_type,
        )
      ) {
        out.push(ci);
      }
    }
    return out;
  }, [result]);

  const defaultLabelIdx = useMemo(() => {
    const numSet = new Set(numericColIndices);
    const firstText = result.columns.findIndex((_, i) => !numSet.has(i));
    return firstText >= 0 ? firstText : 0;
  }, [result.columns, numericColIndices]);

  const defaultValueIdx = numericColIndices[0] ?? -1;

  const [chartKind, setChartKind] = useState<ChartKind>("bar");
  const [labelCol, setLabelCol] = useState(defaultLabelIdx);
  const [valueCol, setValueCol] = useState(defaultValueIdx);
  const [topN, setTopN] = useState(50);
  const [aggregateSum, setAggregateSum] = useState(false);
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  useEffect(() => {
    setLabelCol(defaultLabelIdx);
    setValueCol(defaultValueIdx);
    setHoverIdx(null);
    // Auto-enable sum aggregation if duplicate X labels exist in first 200 rows.
    const seen = new Set<string>();
    let hasDup = false;
    for (let i = 0; i < Math.min(200, result.rows.length); i += 1) {
      const lbl = cellToLabel(result.rows[i][defaultLabelIdx]);
      if (seen.has(lbl)) {
        hasDup = true;
        break;
      }
      seen.add(lbl);
    }
    setAggregateSum(hasDup);
  }, [result, defaultLabelIdx, defaultValueIdx]);

  const effectiveLabelCol = labelCol < result.columns.length ? labelCol : defaultLabelIdx;
  const effectiveValueCol = numericColIndices.includes(valueCol) ? valueCol : defaultValueIdx;

  const points: ChartPoint[] = useMemo(() => {
    if (effectiveValueCol < 0 || result.rows.length === 0) return [];
    const list: ChartPoint[] = [];
    if (aggregateSum) {
      const acc = new Map<string, number>();
      for (const row of result.rows) {
        const num = cellToNumber(row[effectiveValueCol]);
        if (num === null) continue;
        const lbl = cellToLabel(row[effectiveLabelCol]);
        acc.set(lbl, (acc.get(lbl) ?? 0) + num);
      }
      for (const [label, value] of acc.entries()) {
        list.push({ label, value });
        if (list.length >= topN) break;
      }
    } else {
      for (const row of result.rows) {
        const num = cellToNumber(row[effectiveValueCol]);
        if (num === null) continue;
        list.push({ label: cellToLabel(row[effectiveLabelCol]), value: num });
        if (list.length >= topN) break;
      }
    }
    return list;
  }, [result.rows, effectiveLabelCol, effectiveValueCol, topN, aggregateSum]);

  if (result.rows.length === 0) {
    return (
      <div
        className="flex h-full items-center justify-center text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        {t("chart.noData")}
      </div>
    );
  }

  if (numericColIndices.length === 0) {
    return (
      <div
        className="flex h-full items-center justify-center text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        {t("chart.noNumericColumn")}
      </div>
    );
  }

  const activePoint = hoverIdx !== null ? points[hoverIdx] : undefined;

  // Cartesian chart layout constants
  const W = 820;
  const H = 360;
  const padL = 62;
  const padR = 24;
  const padT = 24;
  const padB = 64;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const rawMin = points.length ? Math.min(0, ...points.map((p) => p.value)) : 0;
  const rawMax = points.length ? Math.max(0, ...points.map((p) => p.value)) : 1;
  const span = rawMax - rawMin || 1;
  const yToSvg = (v: number) => padT + plotH - ((v - rawMin) / span) * plotH;
  const zeroY = yToSvg(0);
  const yTicks = [0, 0.25, 0.5, 0.75, 1].map((r) => rawMin + span * r);
  const maxXLabels = Math.min(14, points.length);
  const xLabelStep = maxXLabels > 0 ? Math.max(1, Math.ceil(points.length / maxXLabels)) : 1;

  // Pie / Donut layout
  const positivePoints = points.filter((p) => p.value > 0);
  const excludedCount = points.length - positivePoints.length;
  const pieSlices = (() => {
    const sorted = [...positivePoints].sort((a, b) => b.value - a.value);
    const grouped =
      sorted.length > 12
        ? [
            ...sorted.slice(0, 11),
            {
              label: t("chart.other"),
              value: sorted.slice(11).reduce((s, p) => s + p.value, 0),
            },
          ]
        : sorted;
    const total = grouped.reduce((s, p) => s + p.value, 0) || 1;
    let angle = -Math.PI / 2;
    return grouped.map((p, idx) => {
      const frac = p.value / total;
      const start = angle;
      const end = angle + frac * Math.PI * 2;
      angle = end;
      return {
        ...p,
        pct: frac * 100,
        start,
        end,
        color: PIE_PALETTE[idx % PIE_PALETTE.length],
      };
    });
  })();

  const pieArcPath = (cx: number, cy: number, rOuter: number, rInner: number, s: number, e: number) => {
    const sweep = e - s;
    if (sweep >= Math.PI * 2 - 1e-6) {
      return [
        `M ${cx} ${cy - rOuter}`,
        `A ${rOuter} ${rOuter} 0 1 1 ${cx} ${cy + rOuter}`,
        `A ${rOuter} ${rOuter} 0 1 1 ${cx} ${cy - rOuter}`,
        `M ${cx} ${cy - rInner}`,
        `A ${rInner} ${rInner} 0 1 0 ${cx} ${cy + rInner}`,
        `A ${rInner} ${rInner} 0 1 0 ${cx} ${cy - rInner}`,
        "Z",
      ].join(" ");
    }
    const large = sweep > Math.PI ? 1 : 0;
    const x1 = cx + rOuter * Math.cos(s);
    const y1 = cy + rOuter * Math.sin(s);
    const x2 = cx + rOuter * Math.cos(e);
    const y2 = cy + rOuter * Math.sin(e);
    const x3 = cx + rInner * Math.cos(e);
    const y3 = cy + rInner * Math.sin(e);
    const x4 = cx + rInner * Math.cos(s);
    const y4 = cy + rInner * Math.sin(s);
    return `M ${x1} ${y1} A ${rOuter} ${rOuter} 0 ${large} 1 ${x2} ${y2} L ${x3} ${y3} A ${rInner} ${rInner} 0 ${large} 0 ${x4} ${y4} Z`;
  };

  return (
    <div
      className="flex h-full min-h-0 flex-col"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      {/* Chart controls bar */}
      <div
        className="flex min-h-9 shrink-0 flex-wrap items-center gap-2 border-b px-3 py-1 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
          color: "var(--text-secondary)",
        }}
      >
        <div
          className="inline-flex overflow-hidden rounded border"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          {(
            [
              { id: "bar" as const, Icon: BarChart3, label: t("chart.bar") },
              { id: "line" as const, Icon: LineChart, label: t("chart.line") },
              { id: "pie" as const, Icon: PieChart, label: t("chart.pie") },
            ]
          ).map(({ id, Icon, label }) => {
            const active = chartKind === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => {
                  setChartKind(id);
                  setHoverIdx(null);
                }}
                className="flex cursor-pointer items-center gap-1 px-2 py-0.5 text-[11px] font-medium"
                style={{
                  backgroundColor: active ? "var(--accent)" : "var(--bg-elevated)",
                  color: active ? "var(--accent-fg)" : "var(--text-secondary)",
                }}
              >
                <Icon className="h-3 w-3" />
                {label}
              </button>
            );
          })}
        </div>

        <label className="flex items-center gap-1 text-[11px]">
          <span>{t("chart.xAxis")}</span>
          <select
            value={effectiveLabelCol}
            onChange={(e) => setLabelCol(Number(e.target.value))}
            className="max-w-36 rounded border px-1.5 py-0.5 font-mono text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {result.columns.map((c, idx) => (
              <option key={`${c.name}-${idx}`} value={idx}>
                {c.name}
              </option>
            ))}
          </select>
        </label>

        <label className="flex items-center gap-1 text-[11px]">
          <span>{t("chart.yAxis")}</span>
          <select
            value={effectiveValueCol}
            onChange={(e) => setValueCol(Number(e.target.value))}
            className="max-w-36 rounded border px-1.5 py-0.5 font-mono text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {numericColIndices.map((idx) => (
              <option key={`${result.columns[idx].name}-${idx}`} value={idx}>
                {result.columns[idx].name}
              </option>
            ))}
          </select>
        </label>

        <label className="flex cursor-pointer items-center gap-1 text-[11px]">
          <input
            type="checkbox"
            checked={aggregateSum}
            onChange={(e) => setAggregateSum(e.target.checked)}
          />
          {t("chart.aggregateSum")}
        </label>

        <label className="flex items-center gap-1 text-[11px]">
          <span>{t("chart.limit")}</span>
          <select
            value={topN}
            onChange={(e) => setTopN(Number(e.target.value))}
            className="rounded border px-1.5 py-0.5 font-mono text-[11px] outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {[20, 50, 100, 200].map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>

        {activePoint && chartKind !== "pie" && (
          <div
            className="ml-auto rounded px-2 py-0.5 font-mono text-[11px]"
            style={{
              backgroundColor: "var(--bg-elevated)",
              color: "var(--text-primary)",
            }}
          >
            {activePoint.label}: <span style={{ color: "var(--accent)" }}>{activePoint.value}</span>
          </div>
        )}
      </div>

      {/* Chart body */}
      <div className="flex min-h-0 flex-1 items-center justify-center overflow-auto p-3">
        {points.length === 0 ? (
          <span className="text-xs" style={{ color: "var(--text-muted)" }}>
            {t("chart.noData")}
          </span>
        ) : chartKind === "pie" ? (
          pieSlices.length === 0 ? (
            <span className="text-xs" style={{ color: "var(--text-muted)" }}>
              {t("chart.pieNoPositive")}
            </span>
          ) : (
            <div className="flex w-full max-w-4xl flex-wrap items-center justify-center gap-6">
              <div className="relative">
                <svg viewBox="0 0 300 300" className="h-72 w-72">
                  {pieSlices.map((sl, idx) => {
                    const isHover = hoverIdx === idx;
                    return (
                      <path
                        key={idx}
                        d={pieArcPath(150, 150, isHover ? 128 : 118, 62, sl.start, sl.end)}
                        fill={sl.color}
                        opacity={hoverIdx === null || isHover ? 0.95 : 0.45}
                        onMouseEnter={() => setHoverIdx(idx)}
                        onMouseLeave={() => setHoverIdx(null)}
                        className="cursor-pointer transition-all"
                      />
                    );
                  })}
                  <text
                    x={150}
                    y={146}
                    textAnchor="middle"
                    fontSize={12}
                    fill="var(--text-muted)"
                  >
                    {hoverIdx !== null && pieSlices[hoverIdx]
                      ? truncateLabel(pieSlices[hoverIdx].label, 14)
                      : t("chart.total")}
                  </text>
                  <text
                    x={150}
                    y={166}
                    textAnchor="middle"
                    fontSize={15}
                    fontWeight="600"
                    fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                    fill="var(--text-primary)"
                  >
                    {hoverIdx !== null && pieSlices[hoverIdx]
                      ? `${pieSlices[hoverIdx].pct.toFixed(1)}%`
                      : formatCompact(pieSlices.reduce((s, p) => s + p.value, 0))}
                  </text>
                </svg>
              </div>

              <div className="flex max-h-72 w-64 flex-col gap-1 overflow-auto pr-1 text-xs">
                {pieSlices.map((sl, idx) => {
                  const isHover = hoverIdx === idx;
                  return (
                    <div
                      key={idx}
                      onMouseEnter={() => setHoverIdx(idx)}
                      onMouseLeave={() => setHoverIdx(null)}
                      className="flex cursor-pointer items-center gap-2 rounded px-2 py-1"
                      style={{
                        backgroundColor: isHover ? "var(--bg-elevated)" : "transparent",
                      }}
                    >
                      <span
                        className="h-2.5 w-2.5 shrink-0 rounded-sm"
                        style={{ backgroundColor: sl.color }}
                      />
                      <span
                        className="min-w-0 flex-1 truncate"
                        style={{ color: "var(--text-primary)" }}
                        title={sl.label}
                      >
                        {sl.label}
                      </span>
                      <span
                        className="shrink-0 font-mono text-[11px]"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        {formatCompact(sl.value)} ({sl.pct.toFixed(1)}%)
                      </span>
                    </div>
                  );
                })}
                {excludedCount > 0 && (
                  <p className="mt-1 px-2 text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {t("chart.pieExcluded", { count: excludedCount })}
                  </p>
                )}
              </div>
            </div>
          )
        ) : (
          <svg
            viewBox={`0 0 ${W} ${H}`}
            className="h-full max-h-[420px] w-full max-w-[960px]"
            onMouseLeave={() => setHoverIdx(null)}
          >
            {/* Horizontal grid lines & Y axis labels */}
            {yTicks.map((tick, idx) => {
              const y = yToSvg(tick);
              return (
                <g key={idx}>
                  <line
                    x1={padL}
                    y1={y}
                    x2={W - padR}
                    y2={y}
                    stroke={tick === 0 ? "var(--border-strong)" : "var(--border-subtle)"}
                    strokeDasharray={tick === 0 ? undefined : "3 3"}
                  />
                  <text
                    x={padL - 8}
                    y={y + 4}
                    textAnchor="end"
                    fontSize={10}
                    fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                    fill="var(--text-muted)"
                  >
                    {formatCompact(tick)}
                  </text>
                </g>
              );
            })}

            {chartKind === "bar" ? (
              points.map((pt, idx) => {
                const slotW = plotW / points.length;
                const barW = Math.max(2, Math.min(48, slotW * 0.72));
                const x = padL + idx * slotW + (slotW - barW) / 2;
                const yVal = yToSvg(pt.value);
                const top = Math.min(yVal, zeroY);
                const h = Math.max(1, Math.abs(zeroY - yVal));
                const isHover = hoverIdx === idx;
                return (
                  <g
                    key={idx}
                    onMouseEnter={() => setHoverIdx(idx)}
                    className="cursor-pointer"
                  >
                    <rect
                      x={padL + idx * slotW}
                      y={padT}
                      width={slotW}
                      height={plotH}
                      fill={isHover ? "var(--accent-soft)" : "transparent"}
                    />
                    <rect
                      x={x}
                      y={top}
                      width={barW}
                      height={h}
                      rx={Math.min(3, barW / 3)}
                      fill="var(--accent)"
                      opacity={hoverIdx === null || isHover ? 0.92 : 0.45}
                    />
                    {idx % xLabelStep === 0 && (
                      <text
                        x={x + barW / 2}
                        y={padT + plotH + 16}
                        textAnchor="end"
                        transform={`rotate(-30 ${x + barW / 2} ${padT + plotH + 16})`}
                        fontSize={10}
                        fill="var(--text-secondary)"
                      >
                        {truncateLabel(pt.label)}
                      </text>
                    )}
                  </g>
                );
              })
            ) : (
              (() => {
                const coords = points.map((pt, idx) => {
                  const x =
                    points.length === 1
                      ? padL + plotW / 2
                      : padL + (idx / (points.length - 1)) * plotW;
                  const y = yToSvg(pt.value);
                  return { x, y, pt, idx };
                });
                const lineD = coords
                  .map((c, i) => `${i === 0 ? "M" : "L"} ${c.x} ${c.y}`)
                  .join(" ");
                const areaD = `${lineD} L ${coords[coords.length - 1].x} ${zeroY} L ${coords[0].x} ${zeroY} Z`;
                return (
                  <g>
                    <path d={areaD} fill="var(--accent)" opacity={0.14} />
                    <path
                      d={lineD}
                      fill="none"
                      stroke="var(--accent)"
                      strokeWidth={2}
                      strokeLinejoin="round"
                    />
                    {coords.map(({ x, y, pt, idx }) => {
                      const isHover = hoverIdx === idx;
                      const hitW = Math.max(8, plotW / Math.max(1, points.length));
                      return (
                        <g
                          key={idx}
                          onMouseEnter={() => setHoverIdx(idx)}
                          className="cursor-pointer"
                        >
                          <rect
                            x={x - hitW / 2}
                            y={padT}
                            width={hitW}
                            height={plotH}
                            fill="transparent"
                          />
                          {isHover && (
                            <line
                              x1={x}
                              y1={padT}
                              x2={x}
                              y2={padT + plotH}
                              stroke="var(--border-strong)"
                              strokeDasharray="3 3"
                            />
                          )}
                          <circle
                            cx={x}
                            cy={y}
                            r={isHover ? 5 : points.length <= 60 ? 3 : 1.5}
                            fill="var(--accent)"
                            stroke="var(--bg-canvas)"
                            strokeWidth={isHover ? 2 : 1}
                          />
                          {idx % xLabelStep === 0 && (
                            <text
                              x={x}
                              y={padT + plotH + 16}
                              textAnchor="end"
                              transform={`rotate(-30 ${x} ${padT + plotH + 16})`}
                              fontSize={10}
                              fill="var(--text-secondary)"
                            >
                              {truncateLabel(pt.label)}
                            </text>
                          )}
                        </g>
                      );
                    })}
                  </g>
                );
              })()
            )}
          </svg>
        )}
      </div>
    </div>
  );
}
