import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Download,
  GitFork,
  Image as ImageIcon,
  LayoutGrid,
  Loader2,
  Maximize2,
  Minus,
  PanelLeft,
  Plus,
  RefreshCw,
  Search,
} from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type ErDiagramResponse,
  type ErRelation,
  type ErTableNode,
  formatIpcError,
  getErDiagram,
  isTauriRuntime,
  saveErExportFile,
} from "@/lib/ipc";
import { type ErDiagramTab as ErDiagramTabState, useWorkbenchStore } from "@/store/workbench";

const CARD_WIDTH = 248;
const HEADER_HEIGHT = 34;
const ROW_HEIGHT = 22;
const BOTTOM_PAD = 8;
const COL_GAP = 96;
const ROW_GAP = 36;

interface NodePos {
  x: number;
  y: number;
}

function cardHeight(table: ErTableNode): number {
  return HEADER_HEIGHT + Math.max(1, table.columns.length) * ROW_HEIGHT + BOTTOM_PAD;
}

function escapeXml(str: string): string {
  return str
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function computeLayeredLayout(
  tables: ErTableNode[],
  relations: ErRelation[],
): Record<string, NodePos> {
  if (tables.length === 0) return {};
  const names = new Set(tables.map((t) => t.name));
  const depth = new Map<string, number>();
  const parents = new Map<string, string[]>();
  for (const t of tables) {
    depth.set(t.name, 0);
    parents.set(t.name, []);
  }
  for (const r of relations) {
    if (names.has(r.source_table) && names.has(r.target_table) && r.source_table !== r.target_table) {
      parents.get(r.source_table)?.push(r.target_table);
    }
  }

  // Relax depths bounded by table count to stay safe on cycles.
  for (let iter = 0; iter < tables.length; iter++) {
    let changed = false;
    for (const t of tables) {
      const ps = parents.get(t.name) ?? [];
      let best = depth.get(t.name) ?? 0;
      for (const p of ps) {
        const cand = (depth.get(p) ?? 0) + 1;
        if (cand > best && cand < 6) {
          best = cand;
        }
      }
      if (best !== (depth.get(t.name) ?? 0)) {
        depth.set(t.name, best);
        changed = true;
      }
    }
    if (!changed) break;
  }

  const layers = new Map<number, ErTableNode[]>();
  for (const t of tables) {
    const d = depth.get(t.name) ?? 0;
    const arr = layers.get(d) ?? [];
    arr.push(t);
    layers.set(d, arr);
  }

  // Fallback to a balanced grid if everything sits in one layer with many tables.
  if (layers.size === 1 && tables.length > 6) {
    const cols = Math.ceil(Math.sqrt(tables.length));
    const colHeights = new Array<number>(cols).fill(40);
    const pos: Record<string, NodePos> = {};
    tables.forEach((t, idx) => {
      const c = idx % cols;
      pos[t.name] = { x: 40 + c * (CARD_WIDTH + COL_GAP), y: colHeights[c] };
      colHeights[c] += cardHeight(t) + ROW_GAP;
    });
    return pos;
  }

  const pos: Record<string, NodePos> = {};
  const sortedLayers = Array.from(layers.keys()).sort((a, b) => a - b);
  let x = 40;
  for (const layerIdx of sortedLayers) {
    const group = (layers.get(layerIdx) ?? []).sort((a, b) => a.name.localeCompare(b.name));
    let y = 40;
    for (const t of group) {
      pos[t.name] = { x, y };
      y += cardHeight(t) + ROW_GAP;
    }
    x += CARD_WIDTH + COL_GAP;
  }
  return pos;
}

function columnAnchorY(table: ErTableNode, pos: NodePos, colName?: string): number {
  if (!colName) return pos.y + HEADER_HEIGHT + ROW_HEIGHT / 2;
  const idx = table.columns.findIndex((c) => c.name.toLowerCase() === colName.toLowerCase());
  if (idx < 0) return pos.y + HEADER_HEIGHT / 2;
  return pos.y + HEADER_HEIGHT + idx * ROW_HEIGHT + ROW_HEIGHT / 2;
}

function buildConnectorPath(
  src: ErTableNode,
  srcPos: NodePos,
  dst: ErTableNode,
  dstPos: NodePos,
  rel: ErRelation,
): { d: string; midX: number; midY: number } {
  const sy = columnAnchorY(src, srcPos, rel.source_columns[0]);
  const dy = columnAnchorY(dst, dstPos, rel.target_columns[0]);

  if (src.name === dst.name) {
    const x0 = srcPos.x + CARD_WIDTH;
    const loopX = x0 + 48;
    const d = `M ${x0} ${sy} C ${loopX} ${sy}, ${loopX} ${dy}, ${x0} ${dy}`;
    return { d, midX: loopX - 6, midY: (sy + dy) / 2 };
  }

  const srcCenter = srcPos.x + CARD_WIDTH / 2;
  const dstCenter = dstPos.x + CARD_WIDTH / 2;
  const goRight = dstCenter >= srcCenter;
  const sx = goRight ? srcPos.x + CARD_WIDTH : srcPos.x;
  const dx = goRight ? dstPos.x : dstPos.x + CARD_WIDTH;
  const dist = Math.max(48, Math.abs(dx - sx) * 0.5);
  const c1x = goRight ? sx + dist : sx - dist;
  const c2x = goRight ? dx - dist : dx + dist;
  const d = `M ${sx} ${sy} C ${c1x} ${sy}, ${c2x} ${dy}, ${dx} ${dy}`;
  return { d, midX: (sx + dx) / 2, midY: (sy + dy) / 2 - 6 };
}

export function ErDiagramTab({ tab }: { tab: ErDiagramTabState }) {
  const { t } = useI18n();
  const theme = useWorkbenchStore((s) => s.theme);
  const openTableTab = useWorkbenchStore((s) => s.openTableTab);
  const connections = useWorkbenchStore((s) => s.connections);
  const connName = connections.find((c) => c.id === tab.connectionId)?.name ?? tab.connectionId;

  const [data, setData] = useState<ErDiagramResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const [positions, setPositions] = useState<Record<string, NodePos>>({});
  const [visibleTables, setVisibleTables] = useState<Record<string, boolean>>({});
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [filterText, setFilterText] = useState("");
  const [selectedTable, setSelectedTable] = useState<string | null>(null);

  const [pan, setPan] = useState({ x: 24, y: 24 });
  const [zoom, setZoom] = useState(1);

  const svgRef = useRef<SVGSVGElement | null>(null);
  const dragRef = useRef<
    | { kind: "node"; table: string; startClientX: number; startClientY: number; origX: number; origY: number }
    | { kind: "pan"; startClientX: number; startClientY: number; origPanX: number; origPanY: number }
    | null
  >(null);

  const loadDiagram = useCallback(async () => {
    setLoading(true);
    setError(null);
    setNotice(null);
    try {
      const res = await getErDiagram(tab.connectionId, tab.database, tab.schema ?? null);
      setData(res);
      setPositions(computeLayeredLayout(res.tables, res.relations));
      const vis: Record<string, boolean> = {};
      for (const tbl of res.tables) vis[tbl.name] = true;
      setVisibleTables(vis);
      setPan({ x: 24, y: 24 });
      setZoom(1);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  }, [tab.connectionId, tab.database, tab.schema]);

  useEffect(() => {
    void loadDiagram();
  }, [loadDiagram]);

  const shownTables = useMemo(
    () => (data?.tables ?? []).filter((tbl) => visibleTables[tbl.name]),
    [data, visibleTables],
  );
  const shownNameSet = useMemo(() => new Set(shownTables.map((t) => t.name)), [shownTables]);
  const shownRelations = useMemo(
    () =>
      (data?.relations ?? []).filter(
        (r) => shownNameSet.has(r.source_table) && shownNameSet.has(r.target_table),
      ),
    [data, shownNameSet],
  );
  const tableByName = useMemo(() => {
    const m = new Map<string, ErTableNode>();
    for (const tbl of shownTables) m.set(tbl.name, tbl);
    return m;
  }, [shownTables]);

  const filteredSidebarTables = useMemo(() => {
    const q = filterText.trim().toLowerCase();
    const list = data?.tables ?? [];
    if (!q) return list;
    return list.filter((tbl) => tbl.name.toLowerCase().includes(q));
  }, [data, filterText]);

  const handleFitView = useCallback(() => {
    const el = svgRef.current;
    if (!el || shownTables.length === 0) return;
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const tbl of shownTables) {
      const p = positions[tbl.name] ?? { x: 0, y: 0 };
      minX = Math.min(minX, p.x);
      minY = Math.min(minY, p.y);
      maxX = Math.max(maxX, p.x + CARD_WIDTH);
      maxY = Math.max(maxY, p.y + cardHeight(tbl));
    }
    const pad = 40;
    const rect = el.getBoundingClientRect();
    const bw = Math.max(100, maxX - minX + pad * 2);
    const bh = Math.max(100, maxY - minY + pad * 2);
    const nextZoom = Math.max(0.25, Math.min(1.5, Math.min(rect.width / bw, rect.height / bh)));
    setZoom(nextZoom);
    setPan({
      x: (rect.width - (maxX - minX) * nextZoom) / 2 - minX * nextZoom,
      y: (rect.height - (maxY - minY) * nextZoom) / 2 - minY * nextZoom,
    });
  }, [shownTables, positions]);

  const onPointerMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const d = dragRef.current;
    if (!d) return;
    if (d.kind === "node") {
      const dx = (e.clientX - d.startClientX) / zoom;
      const dy = (e.clientY - d.startClientY) / zoom;
      setPositions((prev) => ({
        ...prev,
        [d.table]: { x: d.origX + dx, y: d.origY + dy },
      }));
    } else {
      setPan({
        x: d.origPanX + (e.clientX - d.startClientX),
        y: d.origPanY + (e.clientY - d.startClientY),
      });
    }
  };

  const onPointerUp = () => {
    dragRef.current = null;
  };

  const onWheel = (e: React.WheelEvent<SVGSVGElement>) => {
    e.preventDefault();
    const el = svgRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const mx = e.clientX - rect.left;
    const my = e.clientY - rect.top;
    const factor = e.deltaY < 0 ? 1.12 : 1 / 1.12;
    const nextZoom = Math.max(0.25, Math.min(2.5, zoom * factor));
    const ratio = nextZoom / zoom;
    setPan((prev) => ({
      x: mx - (mx - prev.x) * ratio,
      y: my - (my - prev.y) * ratio,
    }));
    setZoom(nextZoom);
  };

  const buildStandaloneSvg = (): { svg: string; width: number; height: number } => {
    const isDark = theme === "dark";
    const bg = isDark ? "#0b1120" : "#f8fafc";
    const cardBg = isDark ? "#111827" : "#ffffff";
    const hdrBg = isDark ? "#1e293b" : "#e2e8f0";
    const border = isDark ? "#334155" : "#cbd5e1";
    const textMain = isDark ? "#e2e8f0" : "#0f172a";
    const textMuted = isDark ? "#94a3b8" : "#64748b";
    const accent = isDark ? "#38bdf8" : "#0284c7";
    const lineColor = isDark ? "#64748b" : "#94a3b8";

    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const tbl of shownTables) {
      const p = positions[tbl.name] ?? { x: 40, y: 40 };
      minX = Math.min(minX, p.x);
      minY = Math.min(minY, p.y);
      maxX = Math.max(maxX, p.x + CARD_WIDTH);
      maxY = Math.max(maxY, p.y + cardHeight(tbl));
    }
    if (!Number.isFinite(minX)) {
      minX = 0;
      minY = 0;
      maxX = 640;
      maxY = 360;
    }
    const pad = 40;
    const width = Math.ceil(maxX - minX + pad * 2);
    const height = Math.ceil(maxY - minY + pad * 2);
    const ox = -minX + pad;
    const oy = -minY + pad;

    const parts: string[] = [
      `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">`,
      `<rect width="${width}" height="${height}" fill="${bg}" />`,
      `<g transform="translate(${ox},${oy})" font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace">`,
    ];

    for (const rel of shownRelations) {
      const src = tableByName.get(rel.source_table);
      const dst = tableByName.get(rel.target_table);
      if (!src || !dst) continue;
      const sp = positions[src.name] ?? { x: 0, y: 0 };
      const dp = positions[dst.name] ?? { x: 0, y: 0 };
      const { d, midX, midY } = buildConnectorPath(src, sp, dst, dp, rel);
      parts.push(`<path d="${d}" fill="none" stroke="${lineColor}" stroke-width="1.5" />`);
      parts.push(
        `<rect x="${midX - 16}" y="${midY - 9}" width="32" height="16" rx="4" fill="${cardBg}" stroke="${border}" stroke-width="1" />`,
      );
      parts.push(
        `<text x="${midX}" y="${midY + 3}" text-anchor="middle" font-size="10" fill="${accent}">${escapeXml(rel.cardinality)}</text>`,
      );
    }

    for (const tbl of shownTables) {
      const p = positions[tbl.name] ?? { x: 0, y: 0 };
      const h = cardHeight(tbl);
      parts.push(`<g transform="translate(${p.x},${p.y})">`);
      parts.push(
        `<rect width="${CARD_WIDTH}" height="${h}" rx="8" fill="${cardBg}" stroke="${border}" stroke-width="1.2" />`,
      );
      parts.push(`<path d="M 0 8 Q 0 0 8 0 L ${CARD_WIDTH - 8} 0 Q ${CARD_WIDTH} 0 ${CARD_WIDTH} 8 L ${CARD_WIDTH} ${HEADER_HEIGHT} L 0 ${HEADER_HEIGHT} Z" fill="${hdrBg}" />`);
      parts.push(`<line x1="0" y1="${HEADER_HEIGHT}" x2="${CARD_WIDTH}" y2="${HEADER_HEIGHT}" stroke="${border}" />`);
      const tblLabel = tbl.name.length > 26 ? `${tbl.name.slice(0, 25)}…` : tbl.name;
      parts.push(
        `<text x="12" y="21" font-size="12" font-weight="700" fill="${textMain}">${escapeXml(tblLabel)}</text>`,
      );
      tbl.columns.forEach((col, i) => {
        const y = HEADER_HEIGHT + i * ROW_HEIGHT + 15;
        const badge = col.primary_key ? "PK" : col.foreign_key ? "FK" : col.unique ? "UQ" : "";
        const badgeColor = col.primary_key ? "#f59e0b" : col.foreign_key ? accent : "#a855f7";
        if (badge) {
          parts.push(`<text x="10" y="${y}" font-size="9" font-weight="700" fill="${badgeColor}">${badge}</text>`);
        }
        const colLabel = col.name.length > 18 ? `${col.name.slice(0, 17)}…` : col.name;
        const typeLabel =
          col.column_type.length > 14 ? `${col.column_type.slice(0, 13)}…` : col.column_type;
        parts.push(`<text x="30" y="${y}" font-size="11" fill="${textMain}">${escapeXml(colLabel)}</text>`);
        parts.push(
          `<text x="${CARD_WIDTH - 10}" y="${y}" text-anchor="end" font-size="10" fill="${textMuted}">${escapeXml(typeLabel)}</text>`,
        );
      });
      parts.push(`</g>`);
    }

    parts.push(`</g></svg>`);
    return { svg: parts.join(""), width, height };
  };

  const handleExportSvg = async () => {
    setError(null);
    setNotice(null);
    const { svg } = buildStandaloneSvg();
    const defaultName = `${tab.database}${tab.schema ? `_${tab.schema}` : ""}_er.svg`;
    try {
      if (isTauriRuntime()) {
        const path = await saveFileDialog({
          defaultPath: defaultName,
          filters: [{ name: "SVG Image", extensions: ["svg"] }],
        });
        if (!path) return;
        const b64 = bytesToBase64(new TextEncoder().encode(svg));
        const written = await saveErExportFile(path, "svg", b64);
        setNotice(t("er.exportedNotice", { bytes: written }));
      } else {
        const blob = new Blob([svg], { type: "image/svg+xml;charset=utf-8" });
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = defaultName;
        a.click();
        URL.revokeObjectURL(url);
      }
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleExportPng = async () => {
    setError(null);
    setNotice(null);
    const { svg, width, height } = buildStandaloneSvg();
    const scale = 2;
    const defaultName = `${tab.database}${tab.schema ? `_${tab.schema}` : ""}_er.png`;
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const img = new Image();
        const blob = new Blob([svg], { type: "image/svg+xml;charset=utf-8" });
        const url = URL.createObjectURL(blob);
        img.onload = () => {
          const effScale = Math.min(
            scale,
            8192 / Math.max(1, width),
            8192 / Math.max(1, height),
          );
          const canvas = document.createElement("canvas");
          canvas.width = Math.max(1, Math.round(width * effScale));
          canvas.height = Math.max(1, Math.round(height * effScale));
          const ctx = canvas.getContext("2d");
          if (!ctx) {
            URL.revokeObjectURL(url);
            reject(new Error("Canvas 2D context unavailable"));
            return;
          }
          ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
          URL.revokeObjectURL(url);
          resolve(canvas.toDataURL("image/png"));
        };
        img.onerror = () => {
          URL.revokeObjectURL(url);
          reject(new Error("Failed to rasterize SVG diagram"));
        };
        img.src = url;
      });

      if (isTauriRuntime()) {
        const path = await saveFileDialog({
          defaultPath: defaultName,
          filters: [{ name: "PNG Image", extensions: ["png"] }],
        });
        if (!path) return;
        const b64 = dataUrl.replace(/^data:image\/png;base64,/, "");
        const written = await saveErExportFile(path, "png", b64);
        setNotice(t("er.exportedNotice", { bytes: written }));
      } else {
        const a = document.createElement("a");
        a.href = dataUrl;
        a.download = defaultName;
        a.click();
      }
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const scopeLabel = tab.schema ? `${tab.database}.${tab.schema}` : tab.database;

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Toolbar */}
      <div
        className="flex min-h-10 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1 text-xs"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
      >
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setSidebarOpen((v) => !v)}
            title={t("er.toggleList")}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <PanelLeft className="h-3.5 w-3.5" />
          </button>
          <GitFork className="h-3.5 w-3.5" style={{ color: "var(--accent)" }} />
          <span className="font-mono font-medium">
            {connName} / {scopeLabel}
          </span>
          {data && (
            <span className="font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
              {t("er.stats", {
                tables: shownTables.length,
                relations: shownRelations.length,
                ms: data.duration_ms,
              })}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setZoom((z) => Math.max(0.25, z / 1.15))}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => setZoom(1)}
            className="h-7 cursor-pointer rounded border px-2 font-mono text-[11px] hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            {Math.round(zoom * 100)}%
          </button>
          <button
            type="button"
            onClick={() => setZoom((z) => Math.min(2.5, z * 1.15))}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <Plus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={handleFitView}
            title={t("er.fit")}
            className="flex h-7 cursor-pointer items-center gap-1 rounded border px-2 hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <Maximize2 className="h-3.5 w-3.5" />
            {t("er.fit")}
          </button>
          <button
            type="button"
            onClick={() => {
              if (data) setPositions(computeLayeredLayout(data.tables, data.relations));
            }}
            className="flex h-7 cursor-pointer items-center gap-1 rounded border px-2 hover:bg-white/5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <LayoutGrid className="h-3.5 w-3.5" />
            {t("er.autoLayout")}
          </button>
          <button
            type="button"
            disabled={loading}
            onClick={() => {
              void loadDiagram();
            }}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded border hover:bg-white/5 disabled:opacity-40"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          </button>
          <button
            type="button"
            disabled={shownTables.length === 0}
            onClick={() => {
              void handleExportSvg();
            }}
            className="flex h-7 cursor-pointer items-center gap-1 rounded border px-2 hover:bg-white/5 disabled:opacity-40"
            style={{ borderColor: "var(--border-strong)" }}
          >
            <Download className="h-3.5 w-3.5" />
            SVG
          </button>
          <button
            type="button"
            disabled={shownTables.length === 0}
            onClick={() => {
              void handleExportPng();
            }}
            className="flex h-7 cursor-pointer items-center gap-1 rounded px-2.5 font-medium disabled:opacity-40"
            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
          >
            <ImageIcon className="h-3.5 w-3.5" />
            PNG
          </button>
        </div>
      </div>

      {error && (
        <div
          className="mx-3 mt-2 rounded border px-3 py-1.5 text-xs break-all"
          style={{
            borderColor: "var(--danger)",
            backgroundColor: "rgba(239,68,68,0.1)",
            color: "var(--danger)",
          }}
        >
          {error}
        </div>
      )}
      {notice && (
        <div
          className="mx-3 mt-2 flex items-center gap-1.5 rounded border px-3 py-1.5 text-xs"
          style={{
            borderColor: "var(--success)",
            backgroundColor: "rgba(34,197,94,0.1)",
            color: "var(--success)",
          }}
        >
          <Check className="h-3.5 w-3.5" />
          <span>{notice}</span>
        </div>
      )}

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {/* Table filter panel */}
        {sidebarOpen && (
          <div
            className="flex w-60 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
          >
            <div className="space-y-1.5 border-b p-2 text-xs" style={{ borderColor: "var(--border-subtle)" }}>
              <div
                className="flex items-center gap-1.5 rounded border px-2 py-1"
                style={{
                  backgroundColor: "var(--bg-canvas)",
                  borderColor: "var(--border-strong)",
                }}
              >
                <Search className="h-3.5 w-3.5 opacity-60" />
                <input
                  value={filterText}
                  onChange={(e) => setFilterText(e.target.value)}
                  placeholder={t("er.filterPlaceholder")}
                  className="w-full bg-transparent text-xs outline-none"
                />
              </div>
              <div className="flex gap-1.5">
                <button
                  type="button"
                  onClick={() => {
                    const next: Record<string, boolean> = {};
                    for (const tbl of data?.tables ?? []) next[tbl.name] = true;
                    setVisibleTables(next);
                  }}
                  className="flex-1 cursor-pointer rounded border py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  {t("er.selectAll")}
                </button>
                <button
                  type="button"
                  onClick={() => setVisibleTables({})}
                  className="flex-1 cursor-pointer rounded border py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  {t("er.selectNone")}
                </button>
              </div>
            </div>
            <div className="flex-1 space-y-0.5 overflow-y-auto p-1.5 text-xs">
              {filteredSidebarTables.map((tbl) => (
                <label
                  key={tbl.name}
                  className="flex cursor-pointer items-center gap-2 rounded px-2 py-1 hover:bg-white/5"
                  onClick={() => setSelectedTable(tbl.name)}
                >
                  <input
                    type="checkbox"
                    checked={Boolean(visibleTables[tbl.name])}
                    onChange={(e) =>
                      setVisibleTables((prev) => ({ ...prev, [tbl.name]: e.target.checked }))
                    }
                  />
                  <span className="truncate font-mono">{tbl.name}</span>
                  <span className="ml-auto text-[10px]" style={{ color: "var(--text-muted)" }}>
                    {tbl.columns.length}
                  </span>
                </label>
              ))}
            </div>
          </div>
        )}

        {/* SVG Canvas */}
        <div className="relative min-w-0 flex-1 overflow-hidden" style={{ backgroundColor: "var(--bg-canvas)" }}>
          {loading ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: "var(--text-muted)" }}>
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>{t("er.loading")}</span>
            </div>
          ) : !data || shownTables.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 text-xs" style={{ color: "var(--text-muted)" }}>
              <GitFork className="h-8 w-8 opacity-35" />
              <p>{t("er.empty")}</p>
            </div>
          ) : (
            <svg
              ref={svgRef}
              className="h-full w-full cursor-grab active:cursor-grabbing"
              onPointerDown={(e) => {
                if (e.target === e.currentTarget) {
                  setSelectedTable(null);
                  dragRef.current = {
                    kind: "pan",
                    startClientX: e.clientX,
                    startClientY: e.clientY,
                    origPanX: pan.x,
                    origPanY: pan.y,
                  };
                }
              }}
              onPointerMove={onPointerMove}
              onPointerUp={onPointerUp}
              onPointerCancel={onPointerUp}
              onPointerLeave={onPointerUp}
              onWheel={onWheel}
            >
              <g transform={`translate(${pan.x}, ${pan.y}) scale(${zoom})`}>
                {/* Relation edges */}
                {shownRelations.map((rel) => {
                  const src = tableByName.get(rel.source_table);
                  const dst = tableByName.get(rel.target_table);
                  if (!src || !dst) return null;
                  const sp = positions[src.name] ?? { x: 0, y: 0 };
                  const dp = positions[dst.name] ?? { x: 0, y: 0 };
                  const { d, midX, midY } = buildConnectorPath(src, sp, dst, dp, rel);
                  const active =
                    selectedTable === rel.source_table || selectedTable === rel.target_table;
                  return (
                    <g key={rel.id}>
                      <path
                        d={d}
                        fill="none"
                        stroke={active ? "var(--accent)" : "var(--border-strong)"}
                        strokeWidth={active ? 2.2 : 1.5}
                      />
                      <rect
                        x={midX - 16}
                        y={midY - 9}
                        width={32}
                        height={16}
                        rx={4}
                        fill="var(--bg-surface)"
                        stroke={active ? "var(--accent)" : "var(--border-subtle)"}
                      />
                      <text
                        x={midX}
                        y={midY + 3}
                        textAnchor="middle"
                        fontSize={10}
                        className="font-mono select-none"
                        fill={active ? "var(--accent)" : "var(--text-secondary)"}
                      >
                        {rel.cardinality}
                      </text>
                      <title>
                        {rel.name}: {rel.source_table}({rel.source_columns.join(",")}) →{" "}
                        {rel.target_table}({rel.target_columns.join(",")}) [{rel.cardinality}]
                      </title>
                    </g>
                  );
                })}

                {/* Entity cards */}
                {shownTables.map((tbl) => {
                  const p = positions[tbl.name] ?? { x: 40, y: 40 };
                  const h = cardHeight(tbl);
                  const isSel = selectedTable === tbl.name;
                  return (
                    <g
                      key={tbl.name}
                      transform={`translate(${p.x}, ${p.y})`}
                      className="cursor-move"
                      onPointerDown={(e) => {
                        e.stopPropagation();
                        setSelectedTable(tbl.name);
                        dragRef.current = {
                          kind: "node",
                          table: tbl.name,
                          startClientX: e.clientX,
                          startClientY: e.clientY,
                          origX: p.x,
                          origY: p.y,
                        };
                      }}
                    >
                      <rect
                        width={CARD_WIDTH}
                        height={h}
                        rx={8}
                        fill="var(--bg-surface)"
                        stroke={isSel ? "var(--accent)" : "var(--border-strong)"}
                        strokeWidth={isSel ? 2 : 1.2}
                      />
                      <path
                        d={`M 0 8 Q 0 0 8 0 L ${CARD_WIDTH - 8} 0 Q ${CARD_WIDTH} 0 ${CARD_WIDTH} 8 L ${CARD_WIDTH} ${HEADER_HEIGHT} L 0 ${HEADER_HEIGHT} Z`}
                        fill="var(--bg-elevated)"
                        onDoubleClick={(e) => {
                          e.stopPropagation();
                          void openTableTab(tab.connectionId, tab.database, tbl.name, tab.schema);
                        }}
                      />
                      <line
                        x1={0}
                        y1={HEADER_HEIGHT}
                        x2={CARD_WIDTH}
                        y2={HEADER_HEIGHT}
                        stroke="var(--border-subtle)"
                      />
                      <text
                        x={12}
                        y={21}
                        fontSize={12}
                        fontWeight={700}
                        className="font-mono select-none"
                        fill="var(--text-primary)"
                        onDoubleClick={(e) => {
                          e.stopPropagation();
                          void openTableTab(tab.connectionId, tab.database, tbl.name, tab.schema);
                        }}
                      >
                        {tbl.name.length > 26 ? `${tbl.name.slice(0, 25)}…` : tbl.name}
                      </text>
                      {tbl.columns.map((col, idx) => {
                        const y = HEADER_HEIGHT + idx * ROW_HEIGHT + 15;
                        const badge = col.primary_key
                          ? "PK"
                          : col.foreign_key
                            ? "FK"
                            : col.unique
                              ? "UQ"
                              : "";
                        const badgeColor = col.primary_key
                          ? "#f59e0b"
                          : col.foreign_key
                            ? "var(--accent)"
                            : "#a855f7";
                        return (
                          <g key={col.name}>
                            {badge && (
                              <text
                                x={9}
                                y={y}
                                fontSize={9}
                                fontWeight={700}
                                className="font-mono select-none"
                                fill={badgeColor}
                              >
                                {badge}
                              </text>
                            )}
                            <text
                              x={29}
                              y={y}
                              fontSize={11}
                              className="font-mono select-none"
                              fill="var(--text-primary)"
                            >
                              {col.name.length > 18 ? `${col.name.slice(0, 17)}…` : col.name}
                            </text>
                            <text
                              x={CARD_WIDTH - 9}
                              y={y}
                              textAnchor="end"
                              fontSize={10}
                              className="font-mono select-none"
                              fill="var(--text-muted)"
                            >
                              {col.column_type.length > 14
                                ? `${col.column_type.slice(0, 13)}…`
                                : col.column_type}
                            </text>
                          </g>
                        );
                      })}
                    </g>
                  );
                })}
              </g>
            </svg>
          )}
        </div>
      </div>
    </div>
  );
}
