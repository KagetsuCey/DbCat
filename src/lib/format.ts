import type { CellValue } from "@/lib/ipc";

/** Formats a CellValue as a compact single-line text representation. */
export function formatCellText(cell: CellValue | undefined): string {
  if (!cell || cell.type === "null") return "NULL";
  if (cell.type === "bool") return cell.value ? "true" : "false";
  if (cell.type === "float") return Number.isFinite(cell.value) ? String(cell.value) : "NaN";
  return cell.value;
}

/** Formats a CellValue with pretty-printed JSON when applicable. */
export function formatCellPretty(cell: CellValue | undefined): string {
  if (!cell || cell.type === "null") return "NULL";
  if (cell.type === "json") {
    try {
      return JSON.stringify(JSON.parse(cell.value), null, 2);
    } catch {
      return cell.value;
    }
  }
  return formatCellText(cell);
}

/** Formats a byte count into a human-readable unit string. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

/** Copies text to the clipboard without throwing unhandled promise rejections. */
export async function copyTextSafe(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to legacy hidden textarea fallback.
  }
  try {
    const el = document.createElement("textarea");
    el.value = text;
    el.setAttribute("readonly", "");
    el.style.position = "fixed";
    el.style.opacity = "0";
    el.style.pointerEvents = "none";
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}
