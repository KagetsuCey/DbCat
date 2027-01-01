import { useState } from "react";
import { AlertTriangle, Bot, Check, Copy } from "lucide-react";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import type { CellValue, ExplainPlanResponse } from "@/lib/ipc";

function cellText(cell: CellValue): string {
  switch (cell.type) {
    case "null":
      return "NULL";
    case "bool":
      return cell.value ? "true" : "false";
    case "float":
      return String(cell.value);
    default:
      return cell.value;
  }
}

function accessTypeBadgeColor(val: string): { bg: string; fg: string } {
  const upper = val.toUpperCase();
  if (["SYSTEM", "CONST", "EQ_REF", "REF"].includes(upper)) {
    return { bg: "rgba(34,197,94,0.16)", fg: "var(--success)" };
  }
  if (["RANGE", "INDEX", "REF_OR_NULL"].includes(upper)) {
    return { bg: "rgba(245,158,11,0.16)", fg: "var(--warning)" };
  }
  if (upper === "ALL") {
    return { bg: "rgba(239,68,68,0.16)", fg: "var(--danger)" };
  }
  return { bg: "var(--bg-elevated)", fg: "var(--text-primary)" };
}

export function ExplainPanel({
  plan,
  onAiAnalyze,
}: {
  plan: ExplainPlanResponse;
  onAiAnalyze?: () => void;
}) {
  const { t } = useI18n();
  const [view, setView] = useState<"tabular" | "json">("tabular");
  const [copied, setCopied] = useState(false);

  const typeColIdx = plan.tabular.columns.findIndex((c) => c.name.toLowerCase() === "type");

  const formattedJson = (() => {
    if (!plan.json_plan) return "";
    try {
      return JSON.stringify(JSON.parse(plan.json_plan), null, 2);
    } catch {
      return plan.json_plan;
    }
  })();

  const handleCopy = async () => {
    if (!formattedJson) return;
    const ok = await copyTextSafe(formattedJson);
    if (!ok) return;
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden text-xs select-text">
      {/* Header / warnings */}
      <div
        className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-2"
        style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
      >
        <div className="flex flex-wrap items-center gap-1.5">
          {plan.warnings.length === 0 ? (
            <span className="text-[11px]" style={{ color: "var(--success)" }}>
              {t("explain.noWarnings")}
            </span>
          ) : (
            plan.warnings.map((w, i) => (
              <span
                key={i}
                className="flex items-center gap-1 rounded px-2 py-0.5 text-[11px]"
                style={{ backgroundColor: "rgba(245,158,11,0.14)", color: "var(--warning)" }}
              >
                <AlertTriangle className="h-3 w-3 shrink-0" />
                {w}
              </span>
            ))
          )}
        </div>

        <div className="flex items-center gap-1">
          {onAiAnalyze && (
            <button
              type="button"
              onClick={onAiAnalyze}
              className="ml-1 flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium"
              style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
            >
              <Bot className="h-3 w-3" />
              {t("explain.aiAnalyze")}
            </button>
          )}
          <button
            type="button"
            onClick={() => setView("tabular")}
            className="cursor-pointer rounded px-2.5 py-1 text-[11px] font-medium"
            style={{
              backgroundColor: view === "tabular" ? "var(--accent-soft)" : "transparent",
              color: view === "tabular" ? "var(--accent)" : "var(--text-secondary)",
            }}
          >
            {t("explain.tabular")}
          </button>
          <button
            type="button"
            onClick={() => setView("json")}
            className="cursor-pointer rounded px-2.5 py-1 text-[11px] font-medium"
            style={{
              backgroundColor: view === "json" ? "var(--accent-soft)" : "transparent",
              color: view === "json" ? "var(--accent)" : "var(--text-secondary)",
            }}
          >
            {t("explain.json")}
          </button>
          {view === "json" && formattedJson && (
            <button
              type="button"
              onClick={() => {
                void handleCopy();
              }}
              className="ml-1 flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px]"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
              {copied ? t("explain.copied") : t("explain.copyJson")}
            </button>
          )}
        </div>
      </div>

      {/* Body */}
      <div className="min-h-0 flex-1 overflow-auto p-2">
        {view === "tabular" ? (
          <table className="w-full border-collapse font-mono text-[11px]">
            <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
              <tr>
                {plan.tabular.columns.map((c) => (
                  <th
                    key={c.name}
                    className="border px-2.5 py-1.5 text-left font-semibold whitespace-nowrap"
                    style={{ borderColor: "var(--border-subtle)" }}
                  >
                    {c.name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {plan.tabular.rows.map((row, rIdx) => (
                <tr key={rIdx} className="hover:bg-white/5">
                  {row.map((cell, cIdx) => {
                    const txt = cellText(cell);
                    if (cIdx === typeColIdx && cell.type !== "null") {
                      const badge = accessTypeBadgeColor(txt);
                      return (
                        <td
                          key={cIdx}
                          className="border px-2.5 py-1.5 whitespace-nowrap"
                          style={{ borderColor: "var(--border-subtle)" }}
                        >
                          <span
                            className="rounded px-1.5 py-0.5 font-semibold"
                            style={{ backgroundColor: badge.bg, color: badge.fg }}
                          >
                            {txt}
                          </span>
                        </td>
                      );
                    }
                    return (
                      <td
                        key={cIdx}
                        className="max-w-xs border px-2.5 py-1.5 break-all whitespace-pre-wrap"
                        style={{
                          borderColor: "var(--border-subtle)",
                          color: cell.type === "null" ? "var(--text-muted)" : "var(--text-primary)",
                        }}
                      >
                        {txt}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        ) : formattedJson ? (
          <pre
            className="rounded border p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-canvas)",
            }}
          >
            {formattedJson}
          </pre>
        ) : (
          <div className="py-8 text-center" style={{ color: "var(--text-muted)" }}>
            {t("explain.noJson")}
          </div>
        )}
      </div>
    </div>
  );
}
