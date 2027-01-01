import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Database,
  Folder,
  KeyRound,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Save,
  Search,
  Server,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { ActionDialog, ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type RedisCollectionMutation,
  type RedisKeyDetail,
  type RedisKeyEntry,
  type RedisServerInfo,
  formatIpcError,
  redisCreateKey,
  redisDeleteKeys,
  redisExecuteCommand,
  redisGetKey,
  redisGetServerInfo,
  redisMutateCollection,
  redisRenameKey,
  redisScanKeys,
  redisSetString,
  redisUpdateTtl,
} from "@/lib/ipc";
import { type RedisTab, useWorkbenchStore } from "@/store/workbench";

type RedisView = "browser" | "console" | "info";
type StringFormat = "raw" | "json" | "hex";

interface ConsoleEntry {
  id: number;
  db: number;
  command: string;
  formatted: string;
  resultType: string;
  durationMs: number;
  isError: boolean;
}

function typeBadgeStyle(keyType: string): { label: string; bg: string; color: string } {
  switch (keyType.toLowerCase()) {
    case "string":
      return { label: "STR", bg: "rgba(56,189,248,0.16)", color: "#38bdf8" };
    case "hash":
      return { label: "HASH", bg: "rgba(168,85,247,0.16)", color: "#c084fc" };
    case "list":
      return { label: "LIST", bg: "rgba(34,197,94,0.16)", color: "#4ade80" };
    case "set":
      return { label: "SET", bg: "rgba(245,158,11,0.16)", color: "#fbbf24" };
    case "zset":
      return { label: "ZSET", bg: "rgba(236,72,153,0.16)", color: "#f472b6" };
    case "stream":
      return { label: "STRM", bg: "rgba(20,184,166,0.16)", color: "#2dd4bf" };
    default:
      return {
        label: keyType.slice(0, 4).toUpperCase(),
        bg: "rgba(148,163,184,0.16)",
        color: "var(--text-muted)",
      };
  }
}

function formatTtl(ttl: number, noExpiryLabel: string): string {
  if (ttl < 0) return noExpiryLabel;
  if (ttl < 60) return `${ttl}s`;
  if (ttl < 3600) return `${Math.floor(ttl / 60)}m ${ttl % 60}s`;
  if (ttl < 86400) return `${Math.floor(ttl / 3600)}h`;
  return `${Math.floor(ttl / 86400)}d`;
}

function formatUptime(secs: number): string {
  const days = Math.floor(secs / 86400);
  const hours = Math.floor((secs % 86400) / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h ${mins}m`;
  if (hours > 0) return `${hours}h ${mins}m`;
  return `${mins}m ${secs % 60}s`;
}

interface TreeNode {
  name: string;
  fullPath: string;
  children: Map<string, TreeNode>;
  entry?: RedisKeyEntry;
}

function buildKeyTree(entries: RedisKeyEntry[]): TreeNode {
  const root: TreeNode = { name: "", fullPath: "", children: new Map() };
  for (const e of entries) {
    const parts = e.key.split(":");
    let cur = root;
    let prefix = "";
    parts.forEach((part, idx) => {
      const isLeaf = idx === parts.length - 1;
      const segKey = isLeaf ? `\0leaf:${e.key}` : part;
      prefix = prefix ? `${prefix}:${part}` : part;
      if (!cur.children.has(segKey)) {
        cur.children.set(segKey, {
          name: part,
          fullPath: prefix,
          children: new Map(),
          entry: isLeaf ? e : undefined,
        });
      }
      cur = cur.children.get(segKey)!;
    });
  }
  return root;
}

export function RedisBrowserTab({ tab }: { tab: RedisTab }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const redisDbsByConn = useWorkbenchStore((s) => s.redisDbsByConn);
  const loadRedisDatabases = useWorkbenchStore((s) => s.loadRedisDatabases);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [keyCtxMenu, setKeyCtxMenu] = useState<{
    x: number;
    y: number;
    items: ContextMenuItem[];
  } | null>(null);
  const [ctxDeleteKey, setCtxDeleteKey] = useState<string | null>(null);

  const quoteRedisArg = (raw: string) =>
    /[\s"'\\]/.test(raw) ? `"${raw.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"` : raw;

  const buildInspectCmd = (entry: RedisKeyEntry) => {
    const k = quoteRedisArg(entry.key);
    switch (entry.key_type.toLowerCase()) {
      case "hash":
        return `HGETALL ${k}`;
      case "list":
        return `LRANGE ${k} 0 -1`;
      case "set":
        return `SMEMBERS ${k}`;
      case "zset":
        return `ZRANGE ${k} 0 -1 WITHSCORES`;
      case "stream":
        return `XRANGE ${k} - + COUNT 50`;
      default:
        return `GET ${k}`;
    }
  };

  const openKeyContextMenu = (e: React.MouseEvent, entry: RedisKeyEntry) => {
    e.preventDefault();
    e.stopPropagation();
    const copyStr = (text: string) => {
      void navigator.clipboard
        .writeText(text)
        .then(() => {
          const preview = text.length > 42 ? `${text.slice(0, 42)}…` : text;
          pushToast("info", t("toast.copied", { text: preview }), 2200);
        })
        .catch(() => {});
    };
    setKeyCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("redis.ctxInspect"),
          icon: <KeyRound className="h-3.5 w-3.5" />,
          onClick: () => {
            void loadKeyDetail(entry.key);
          },
        },
        {
          label: t("redis.ctxCopyKey"),
          icon: <Copy className="h-3.5 w-3.5" />,
          onClick: () => copyStr(entry.key),
        },
        {
          label: t("redis.ctxCopyCmd"),
          icon: <Terminal className="h-3.5 w-3.5" />,
          onClick: () => copyStr(buildInspectCmd(entry)),
        },
        {
          label: t("redis.ctxDeleteKey"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setCtxDeleteKey(entry.key),
        },
      ],
    });
  };

  const conn = connections.find((c) => c.id === tab.connectionId);
  const readOnly = Boolean(conn?.read_only);
  const dbList = redisDbsByConn[tab.connectionId] ?? [];

  const [view, setView] = useState<RedisView>(tab.initialView ?? "browser");
  const [db, setDb] = useState<number>(tab.dbIndex);

  // Sync initialView when triggered from sidebar context menu on existing tab
  useEffect(() => {
    if (tab.initialView) setView(tab.initialView);
  }, [tab.initialView]);

  // Browser state
  const [pattern, setPattern] = useState("*");
  const [typeFilter, setTypeFilter] = useState("all");
  const [treeMode, setTreeMode] = useState(true);
  const [expandedDirs, setExpandedDirs] = useState<Record<string, boolean>>({});
  const [keys, setKeys] = useState<RedisKeyEntry[]>([]);
  const [cursor, setCursor] = useState("0");
  const [dbSize, setDbSize] = useState(0);
  const [scanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState<string | null>(null);

  // Detail state
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [detail, setDetail] = useState<RedisKeyDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [stringFormat, setStringFormat] = useState<StringFormat>("raw");
  const [stringDraft, setStringDraft] = useState("");
  const [ttlDraft, setTtlDraft] = useState("-1");
  const [saving, setSaving] = useState(false);
  const [savedFlag, setSavedFlag] = useState(false);

  // Collection add inputs
  const [newField, setNewField] = useState("");
  const [newValue, setNewValue] = useState("");
  const [newScore, setNewScore] = useState("0");

  // Modals / dialogs
  const [newKeyOpen, setNewKeyOpen] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [nkName, setNkName] = useState("");
  const [nkType, setNkType] = useState("string");
  const [nkField, setNkField] = useState("");
  const [nkValue, setNkValue] = useState("");
  const [nkScore, setNkScore] = useState("0");
  const [nkTtl, setNkTtl] = useState("");
  const [renameOpen, setRenameOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);

  // Console state
  const [cmdInput, setCmdInput] = useState("");
  const [cmdHistory, setCmdHistory] = useState<string[]>([]);
  const [historyIdx, setHistoryIdx] = useState(-1);
  const [consoleLog, setConsoleLog] = useState<ConsoleEntry[]>([]);
  const [cmdRunning, setCmdRunning] = useState(false);
  const [pendingDestructiveCmd, setPendingDestructiveCmd] = useState<string | null>(null);
  const consoleEndRef = useRef<HTMLDivElement | null>(null);
  const entryIdRef = useRef(1);
  const scanSeqRef = useRef(0);
  const detailSeqRef = useRef(0);

  // Info state
  const [serverInfo, setServerInfo] = useState<RedisServerInfo | null>(null);
  const [infoLoading, setInfoLoading] = useState(false);
  const [infoError, setInfoError] = useState<string | null>(null);

  const runScan = useCallback(
    async (reset: boolean, cursorOverride?: string, typeOverride?: string) => {
      const seq = ++scanSeqRef.current;
      setScanning(true);
      setScanError(null);
      const effectiveType = typeOverride ?? typeFilter;
      try {
        const res = await redisScanKeys({
          connectionId: tab.connectionId,
          db,
          cursor: reset ? "0" : (cursorOverride ?? cursor),
          pattern,
          count: 200,
          typeFilter: effectiveType === "all" ? null : effectiveType,
        });
        if (scanSeqRef.current !== seq) return;
        setCursor(res.cursor);
        setDbSize(res.db_size);
        setKeys((prev) => {
          if (reset) return res.keys;
          const seen = new Set(prev.map((k) => k.key));
          return [...prev, ...res.keys.filter((k) => !seen.has(k.key))];
        });
      } catch (err) {
        if (scanSeqRef.current !== seq) return;
        setScanError(formatIpcError(err));
      } finally {
        if (scanSeqRef.current === seq) setScanning(false);
      }
    },
    [tab.connectionId, db, cursor, pattern, typeFilter],
  );

  const loadKeyDetail = useCallback(
    async (keyName: string) => {
      const seq = ++detailSeqRef.current;
      setSelectedKey(keyName);
      setDetailLoading(true);
      setDetailError(null);
      setSavedFlag(false);
      try {
        const d = await redisGetKey(tab.connectionId, db, keyName, 500);
        if (detailSeqRef.current !== seq) return;
        setDetail(d);
        setTtlDraft(String(d.ttl));
        if (d.value.kind === "string") {
          setStringDraft(d.value.value);
          setStringFormat(d.value.is_binary ? "hex" : "raw");
        }
      } catch (err) {
        if (detailSeqRef.current !== seq) return;
        setDetail(null);
        setDetailError(formatIpcError(err));
      } finally {
        if (detailSeqRef.current === seq) setDetailLoading(false);
      }
    },
    [tab.connectionId, db],
  );

  const loadInfo = useCallback(async () => {
    setInfoLoading(true);
    setInfoError(null);
    try {
      const info = await redisGetServerInfo(tab.connectionId);
      setServerInfo(info);
    } catch (err) {
      setInfoError(formatIpcError(err));
    } finally {
      setInfoLoading(false);
    }
  }, [tab.connectionId]);

  useEffect(() => {
    if (dbList.length === 0) {
      void loadRedisDatabases(tab.connectionId);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.connectionId]);

  useEffect(() => {
    if (view === "browser") {
      void runScan(true, "0");
    } else if (view === "info") {
      void loadInfo();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab.connectionId, db, view]);

  useEffect(() => {
    consoleEndRef.current?.scrollIntoView({ block: "end" });
  }, [consoleLog.length]);

  const handleSaveString = async () => {
    if (!detail || readOnly) return;
    setSaving(true);
    setDetailError(null);
    try {
      await redisSetString(tab.connectionId, db, detail.key, stringDraft, null);
      setSavedFlag(true);
      window.setTimeout(() => setSavedFlag(false), 1800);
      await loadKeyDetail(detail.key);
    } catch (err) {
      setDetailError(formatIpcError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleUpdateTtl = async (nextTtl: number) => {
    if (!detail || readOnly) return;
    try {
      await redisUpdateTtl(tab.connectionId, db, detail.key, nextTtl);
      await loadKeyDetail(detail.key);
      void runScan(true, "0");
    } catch (err) {
      setDetailError(formatIpcError(err));
    }
  };

  const handleMutate = async (mutation: RedisCollectionMutation) => {
    if (!detail || readOnly) return;
    setDetailError(null);
    try {
      await redisMutateCollection(tab.connectionId, db, detail.key, mutation);
      setNewField("");
      setNewValue("");
      await loadKeyDetail(detail.key);
    } catch (err) {
      setDetailError(formatIpcError(err));
    }
  };

  const handleCreateKey = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!nkName.trim() || readOnly) return;
    setCreateError(null);
    const ttlNum = nkTtl.trim() ? Number.parseInt(nkTtl, 10) : null;
    try {
      await redisCreateKey(tab.connectionId, db, {
        key: nkName.trim(),
        key_type: nkType,
        string_value: nkValue,
        field: nkField.trim() || null,
        score: nkType === "zset" ? Number.parseFloat(nkScore) || 0 : null,
        ttl_secs: ttlNum && ttlNum > 0 ? ttlNum : null,
      });
      setNewKeyOpen(false);
      setCreateError(null);
      const created = nkName.trim();
      setNkName("");
      setNkValue("");
      setNkField("");
      setNkTtl("");
      await runScan(true, "0");
      void loadRedisDatabases(tab.connectionId);
      await loadKeyDetail(created);
    } catch (err) {
      setCreateError(formatIpcError(err));
    }
  };

  const execConsole = async (line: string, confirmDestructive = false) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    setCmdRunning(true);
    try {
      const out = await redisExecuteCommand(tab.connectionId, db, trimmed, confirmDestructive);
      setConsoleLog((prev) => [
        ...prev.slice(-300),
        {
          id: entryIdRef.current++,
          db,
          command: trimmed,
          formatted: out.formatted,
          resultType: out.result_type,
          durationMs: out.duration_ms,
          isError: out.result_type === "error",
        },
      ]);
      setCmdHistory((prev) => (prev[0] === trimmed ? prev : [trimmed, ...prev].slice(0, 100)));
      setHistoryIdx(-1);
      setCmdInput("");
    } catch (err) {
      const msg = formatIpcError(err);
      if (msg.startsWith("DESTRUCTIVE_REDIS_COMMAND:")) {
        setPendingDestructiveCmd(trimmed);
      } else {
        setConsoleLog((prev) => [
          ...prev.slice(-300),
          {
            id: entryIdRef.current++,
            db,
            command: trimmed,
            formatted: msg,
            resultType: "error",
            durationMs: 0,
            isError: true,
          },
        ]);
        setCmdInput("");
      }
    } finally {
      setCmdRunning(false);
    }
  };

  const treeRoot = useMemo(() => buildKeyTree(keys), [keys]);

  const renderTree = (node: TreeNode, depth = 0): React.ReactNode => {
    const entries = Array.from(node.children.entries()).sort(([ak, av], [bk, bv]) => {
      const aLeaf = Boolean(av.entry);
      const bLeaf = Boolean(bv.entry);
      if (aLeaf !== bLeaf) return aLeaf ? 1 : -1;
      return ak.localeCompare(bk);
    });

    return entries.map(([segKey, child]) => {
      if (child.entry) {
        const badge = typeBadgeStyle(child.entry.key_type);
        const active = selectedKey === child.entry.key;
        return (
          <button
            key={child.entry.key}
            type="button"
            onClick={() => {
              void loadKeyDetail(child.entry!.key);
            }}
            onContextMenu={(e) => openKeyContextMenu(e, child.entry!)}
            className="dbcat-row-hover flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-left font-mono text-xs"
            style={{
              paddingLeft: `${depth * 14 + 8}px`,
              backgroundColor: active ? "var(--accent-soft)" : undefined,
              color: active ? "var(--text-primary)" : "var(--text-secondary)",
            }}
          >
            <span
              className="shrink-0 rounded px-1 text-[9px] font-semibold"
              style={{ backgroundColor: badge.bg, color: badge.color }}
            >
              {badge.label}
            </span>
            <span className="min-w-0 flex-1 truncate">{child.name}</span>
            {child.entry.ttl >= 0 && (
              <span className="shrink-0 text-[10px] opacity-65">
                {formatTtl(child.entry.ttl, t("redis.ttlNoExpiry"))}
              </span>
            )}
          </button>
        );
      }
      const isOpen = expandedDirs[child.fullPath] ?? depth < 2;
      return (
        <div key={segKey}>
          <button
            type="button"
            onClick={() =>
              setExpandedDirs((prev) => ({ ...prev, [child.fullPath]: !isOpen }))
            }
            className="dbcat-row-hover flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-left font-mono text-xs"
            style={{
              paddingLeft: `${depth * 14 + 6}px`,
              color: "var(--text-primary)",
            }}
          >
            {isOpen ? (
              <ChevronDown className="h-3 w-3 shrink-0 opacity-60" />
            ) : (
              <ChevronRight className="h-3 w-3 shrink-0 opacity-60" />
            )}
            <Folder className="h-3.5 w-3.5 shrink-0 opacity-70" style={{ color: "var(--accent)" }} />
            <span className="truncate">{child.name}</span>
          </button>
          {isOpen && renderTree(child, depth + 1)}
        </div>
      );
    });
  };

  const prettyJson = useMemo(() => {
    if (!detail || detail.value.kind !== "string") return "";
    try {
      return JSON.stringify(JSON.parse(detail.value.value), null, 2);
    } catch {
      return detail.value.value;
    }
  }, [detail]);

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div className="flex h-full min-h-0 flex-col select-text">
      {/* Sub-header */}
      <div
        className="flex min-h-10 shrink-0 flex-wrap items-center justify-between gap-2 border-b px-3 py-1 text-xs"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
      >
        <div className="flex items-center gap-2">
          <div className="flex items-center gap-1 font-mono font-medium">
            <Server className="h-3.5 w-3.5" style={{ color: "var(--accent)" }} />
            <span>{conn?.name ?? tab.connectionId}</span>
          </div>

          <select
            value={db}
            onChange={(e) => {
              setDb(Number(e.target.value));
              setSelectedKey(null);
              setDetail(null);
            }}
            className="rounded border px-2 py-0.5 font-mono text-xs outline-none"
            style={inputStyle}
          >
            {(dbList.length > 0
              ? dbList
              : Array.from({ length: 16 }, (_, i) => ({ index: i, name: `db${i}`, keys: 0 }))
            ).map((d) => (
              <option key={d.index} value={d.index}>
                {d.name}
                {d.keys > 0 ? ` (${d.keys})` : ""}
              </option>
            ))}
          </select>

          {readOnly && (
            <span
              className="rounded px-1.5 py-0.5 text-[10px] font-medium"
              style={{ backgroundColor: "rgba(245,158,11,0.16)", color: "var(--warning)" }}
            >
              {t("sidebar.readOnlyBadge")}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1">
          {(
            [
              ["browser", t("redis.tabBrowser"), KeyRound],
              ["console", t("redis.tabConsole"), Terminal],
              ["info", t("redis.tabInfo"), Activity],
            ] as const
          ).map(([v, label, Icon]) => (
            <button
              key={v}
              type="button"
              onClick={() => setView(v)}
              className="flex cursor-pointer items-center gap-1.5 rounded px-2.5 py-1 text-xs font-medium"
              style={{
                backgroundColor: view === v ? "var(--accent-soft)" : "transparent",
                color: view === v ? "var(--accent)" : "var(--text-secondary)",
              }}
            >
              <Icon className="h-3.5 w-3.5" />
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* Keys Browser */}
      {view === "browser" && (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left Key List */}
          <div
            className="flex w-80 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
          >
            <div className="space-y-2 border-b p-2.5 text-xs" style={{ borderColor: "var(--border-subtle)" }}>
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void runScan(true, "0");
                }}
                className="flex items-center gap-1.5"
              >
                <div
                  className="flex min-w-0 flex-1 items-center gap-1.5 rounded border px-2 py-1"
                  style={inputStyle}
                >
                  <Search className="h-3.5 w-3.5 shrink-0 opacity-60" />
                  <input
                    type="text"
                    value={pattern}
                    onChange={(e) => setPattern(e.target.value)}
                    placeholder={t("redis.patternPlaceholder")}
                    className="w-full bg-transparent font-mono text-xs outline-none"
                  />
                </div>
                <button
                  type="submit"
                  disabled={scanning}
                  title={t("redis.refresh")}
                  className="flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
                  style={{ borderColor: "var(--border-strong)" }}
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${scanning ? "animate-spin" : ""}`} />
                </button>
              </form>

              <div className="flex items-center gap-1.5">
                <select
                  value={typeFilter}
                  onChange={(e) => {
                    const nextType = e.target.value;
                    setTypeFilter(nextType);
                    void runScan(true, "0", nextType);
                  }}
                  className="min-w-0 flex-1 rounded border px-2 py-1 text-xs outline-none"
                  style={inputStyle}
                >
                  <option value="all">{t("redis.allTypes")}</option>
                  <option value="string">string</option>
                  <option value="hash">hash</option>
                  <option value="list">list</option>
                  <option value="set">set</option>
                  <option value="zset">zset</option>
                  <option value="stream">stream</option>
                </select>
                <button
                  type="button"
                  onClick={() => setTreeMode((v) => !v)}
                  className="cursor-pointer rounded border px-2 py-1 text-[11px]"
                  style={{
                    borderColor: "var(--border-subtle)",
                    backgroundColor: "var(--bg-elevated)",
                  }}
                >
                  {treeMode ? t("redis.treeView") : t("redis.flatView")}
                </button>
                <button
                  type="button"
                  disabled={readOnly}
                  onClick={() => {
                    setCreateError(null);
                    setNewKeyOpen(true);
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded px-2 py-1 text-[11px] font-medium disabled:opacity-40"
                  style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                >
                  <Plus className="h-3 w-3" />
                  {t("redis.newKey")}
                </button>
              </div>
              <div className="flex items-center justify-between text-[11px]" style={{ color: "var(--text-muted)" }}>
                <span>
                  {keys.length} / {dbSize} keys
                </span>
                {cursor !== "0" && <span>cursor: {cursor}</span>}
              </div>
            </div>

            {scanError && (
              <div
                className="m-2 rounded border px-2.5 py-1.5 text-[11px] break-all"
                style={{
                  borderColor: "var(--danger)",
                  backgroundColor: "rgba(239,68,68,0.1)",
                  color: "var(--danger)",
                }}
              >
                {scanError}
              </div>
            )}

            <div className="flex-1 overflow-y-auto p-1.5">
              {keys.length === 0 && !scanning ? (
                <div className="py-8 text-center text-xs" style={{ color: "var(--text-muted)" }}>
                  {t("redis.noKeys")}
                </div>
              ) : treeMode ? (
                renderTree(treeRoot)
              ) : (
                <div className="space-y-0.5">
                  {keys.map((entry) => {
                    const badge = typeBadgeStyle(entry.key_type);
                    const active = selectedKey === entry.key;
                    return (
                      <button
                        key={entry.key}
                        type="button"
                        onClick={() => {
                          void loadKeyDetail(entry.key);
                        }}
                        onContextMenu={(e) => openKeyContextMenu(e, entry)}
                        className="dbcat-row-hover flex w-full cursor-pointer items-center gap-1.5 rounded px-2 py-1 text-left font-mono text-xs"
                        style={{
                          backgroundColor: active ? "var(--accent-soft)" : undefined,
                          color: active ? "var(--text-primary)" : "var(--text-secondary)",
                        }}
                      >
                        <span
                          className="shrink-0 rounded px-1 text-[9px] font-semibold"
                          style={{ backgroundColor: badge.bg, color: badge.color }}
                        >
                          {badge.label}
                        </span>
                        <span className="min-w-0 flex-1 truncate">{entry.key}</span>
                        {entry.ttl >= 0 && (
                          <span className="shrink-0 text-[10px] opacity-65">
                            {formatTtl(entry.ttl, t("redis.ttlNoExpiry"))}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>
              )}

              {cursor !== "0" && (
                <button
                  type="button"
                  disabled={scanning}
                  onClick={() => {
                    void runScan(false);
                  }}
                  className="mt-2 flex w-full cursor-pointer items-center justify-center gap-1.5 rounded border py-1.5 text-xs hover:bg-white/5 disabled:opacity-50"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  {scanning && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {t("redis.loadMore")}
                </button>
              )}
            </div>
          </div>

          {/* Right Key Inspector / Editor */}
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden" style={{ backgroundColor: "var(--bg-canvas)" }}>
            {!selectedKey ? (
              <div
                className="flex h-full flex-col items-center justify-center gap-2 text-xs"
                style={{ color: "var(--text-muted)" }}
              >
                <KeyRound className="h-8 w-8 opacity-40" />
                <span>{t("redis.selectKeyHint")}</span>
              </div>
            ) : detailLoading ? (
              <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
                <Loader2 className="h-4 w-4 animate-spin" />
                <span>{t("sidebar.loading")}</span>
              </div>
            ) : detail ? (
              <>
                {/* Key Header */}
                <div
                  className="flex shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2.5 text-xs"
                  style={{ backgroundColor: "var(--bg-elevated)", borderColor: "var(--border-subtle)" }}
                >
                  <span
                    className="rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold"
                    style={{
                      backgroundColor: typeBadgeStyle(detail.key_type).bg,
                      color: typeBadgeStyle(detail.key_type).color,
                    }}
                  >
                    {detail.key_type.toUpperCase()}
                  </span>
                  <span className="min-w-0 flex-1 truncate font-mono text-sm font-medium">
                    {detail.key}
                  </span>
                  <button
                    type="button"
                    title="Copy key"
                    onClick={() => {
                      void copyTextSafe(detail.key);
                    }}
                    className="cursor-pointer rounded border p-1 hover:bg-white/5"
                    style={{ borderColor: "var(--border-subtle)" }}
                  >
                    <Copy className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    disabled={readOnly}
                    onClick={() => setRenameOpen(true)}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 hover:bg-white/5 disabled:opacity-40"
                    style={{ borderColor: "var(--border-subtle)" }}
                  >
                    <Pencil className="h-3 w-3" />
                    {t("redis.rename")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      void loadKeyDetail(detail.key);
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 hover:bg-white/5"
                    style={{ borderColor: "var(--border-subtle)" }}
                  >
                    <RefreshCw className="h-3 w-3" />
                    {t("redis.refresh")}
                  </button>
                  <button
                    type="button"
                    disabled={readOnly}
                    onClick={() => setDeleteOpen(true)}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 disabled:opacity-40"
                    style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
                  >
                    <Trash2 className="h-3 w-3" />
                    {t("redis.deleteKey")}
                  </button>
                </div>

                {/* Metadata / TTL bar */}
                <div
                  className="flex shrink-0 flex-wrap items-center gap-3 border-b px-4 py-1.5 text-[11px]"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                >
                  <div className="flex items-center gap-1.5">
                    <Clock className="h-3.5 w-3.5 opacity-70" />
                    <span>{t("redis.ttlLabel")}:</span>
                    <input
                      type="number"
                      disabled={readOnly}
                      value={ttlDraft}
                      onChange={(e) => setTtlDraft(e.target.value)}
                      className="w-20 rounded border px-1.5 py-0.5 font-mono text-[11px] outline-none disabled:opacity-50"
                      style={inputStyle}
                    />
                    <button
                      type="button"
                      disabled={readOnly}
                      onClick={() => {
                        const n = Number.parseInt(ttlDraft, 10);
                        if (!Number.isNaN(n)) void handleUpdateTtl(n);
                      }}
                      className="cursor-pointer rounded border px-1.5 py-0.5 hover:bg-white/5 disabled:opacity-40"
                      style={{ borderColor: "var(--border-strong)" }}
                    >
                      {t("redis.save")}
                    </button>
                    {detail.ttl >= 0 && (
                      <button
                        type="button"
                        disabled={readOnly}
                        onClick={() => {
                          void handleUpdateTtl(-1);
                        }}
                        className="cursor-pointer rounded border px-1.5 py-0.5 hover:bg-white/5 disabled:opacity-40"
                        style={{ borderColor: "var(--border-subtle)" }}
                      >
                        {t("redis.persist")}
                      </button>
                    )}
                  </div>
                  {detail.encoding && (
                    <span className="font-mono">encoding: {detail.encoding}</span>
                  )}
                  {detail.memory_bytes !== null && (
                    <span className="font-mono">mem: {detail.memory_bytes} B</span>
                  )}
                </div>

                {detailError && (
                  <div
                    className="m-3 rounded border px-3 py-2 text-xs break-all"
                    style={{
                      borderColor: "var(--danger)",
                      backgroundColor: "rgba(239,68,68,0.1)",
                      color: "var(--danger)",
                    }}
                  >
                    {detailError}
                  </div>
                )}

                {/* Type-Specific Value Editor */}
                <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4">
                  {detail.value.kind === "string" && (
                    <div className="flex min-h-0 flex-1 flex-col gap-2">
                      <div className="flex items-center justify-between">
                        <div className="flex items-center gap-1 text-xs">
                          {(["raw", "json", "hex"] as StringFormat[]).map((fmt) => (
                            <button
                              key={fmt}
                              type="button"
                              onClick={() => setStringFormat(fmt)}
                              className="cursor-pointer rounded border px-2 py-0.5"
                              style={{
                                borderColor:
                                  stringFormat === fmt ? "var(--accent)" : "var(--border-subtle)",
                                backgroundColor:
                                  stringFormat === fmt ? "var(--accent-soft)" : "transparent",
                                color:
                                  stringFormat === fmt ? "var(--accent)" : "var(--text-secondary)",
                              }}
                            >
                              {t(`redis.${fmt}`)}
                            </button>
                          ))}
                          <span className="ml-2 font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
                            {detail.value.byte_len} bytes
                          </span>
                        </div>
                        <button
                          type="button"
                          disabled={readOnly || saving || detail.value.is_binary}
                          onClick={() => {
                            void handleSaveString();
                          }}
                          className="flex cursor-pointer items-center gap-1 rounded px-3 py-1 text-xs font-medium disabled:opacity-40"
                          style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                        >
                          <Save className="h-3.5 w-3.5" />
                          {savedFlag ? t("redis.saved") : t("redis.save")}
                        </button>
                      </div>
                      {detail.value.is_binary && (
                        <div
                          className="rounded border px-3 py-1.5 text-xs"
                          style={{
                            borderColor: "var(--warning)",
                            color: "var(--warning)",
                            backgroundColor: "rgba(245,158,11,0.08)",
                          }}
                        >
                          {t("redis.binaryNotice", { bytes: detail.value.byte_len })}
                        </div>
                      )}
                      {stringFormat === "hex" ? (
                        <pre
                          className="min-h-0 flex-1 overflow-auto rounded border p-3 font-mono text-xs break-all whitespace-pre-wrap"
                          style={inputStyle}
                        >
                          {detail.value.hex ??
                            Array.from(new TextEncoder().encode(detail.value.value))
                              .map((b) => b.toString(16).padStart(2, "0"))
                              .join(" ")}
                        </pre>
                      ) : stringFormat === "json" ? (
                        <pre
                          className="min-h-0 flex-1 overflow-auto rounded border p-3 font-mono text-xs whitespace-pre-wrap"
                          style={inputStyle}
                        >
                          {prettyJson}
                        </pre>
                      ) : (
                        <textarea
                          value={stringDraft}
                          readOnly={readOnly || detail.value.is_binary}
                          onChange={(e) => setStringDraft(e.target.value)}
                          className="min-h-48 flex-1 resize-none rounded border p-3 font-mono text-xs outline-none focus:border-sky-400"
                          style={inputStyle}
                        />
                      )}
                    </div>
                  )}

                  {detail.value.kind === "hash" && (
                    <div className="space-y-3">
                      {!readOnly && (
                        <form
                          onSubmit={(e) => {
                            e.preventDefault();
                            if (newField.trim()) {
                              void handleMutate({
                                kind: "hash_set",
                                field: newField.trim(),
                                value: newValue,
                              });
                            }
                          }}
                          className="flex items-center gap-2 text-xs"
                        >
                          <input
                            value={newField}
                            onChange={(e) => setNewField(e.target.value)}
                            placeholder={t("redis.field")}
                            className="w-48 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <input
                            value={newValue}
                            onChange={(e) => setNewValue(e.target.value)}
                            placeholder={t("redis.value")}
                            className="min-w-0 flex-1 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <button
                            type="submit"
                            className="cursor-pointer rounded px-3 py-1 font-medium"
                            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                          >
                            {t("redis.add")}
                          </button>
                        </form>
                      )}
                      <div className="overflow-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
                        <table className="w-full text-left font-mono text-xs">
                          <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                            <tr>
                              <th className="px-3 py-1.5">{t("redis.field")}</th>
                              <th className="px-3 py-1.5">{t("redis.value")}</th>
                              {!readOnly && <th className="w-12 px-2 py-1.5" />}
                            </tr>
                          </thead>
                          <tbody>
                            {detail.value.entries.map((entry) => (
                              <tr key={entry.field} className="border-t" style={{ borderColor: "var(--border-subtle)" }}>
                                <td className="px-3 py-1.5 align-top font-semibold">{entry.field}</td>
                                <td className="px-3 py-1.5 break-all whitespace-pre-wrap">{entry.value}</td>
                                {!readOnly && (
                                  <td className="px-2 py-1 text-right">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        void handleMutate({ kind: "hash_delete", field: entry.field });
                                      }}
                                      className="cursor-pointer opacity-60 hover:opacity-100"
                                      style={{ color: "var(--danger)" }}
                                    >
                                      <Trash2 className="h-3.5 w-3.5" />
                                    </button>
                                  </td>
                                )}
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                      <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                        Showing {detail.value.entries.length} / {detail.value.total} fields
                      </div>
                    </div>
                  )}

                  {detail.value.kind === "list" && (
                    <div className="space-y-3">
                      {!readOnly && (
                        <div className="flex items-center gap-2 text-xs">
                          <input
                            value={newValue}
                            onChange={(e) => setNewValue(e.target.value)}
                            placeholder={t("redis.value")}
                            className="min-w-0 flex-1 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <button
                            type="button"
                            onClick={() => {
                              if (newValue) void handleMutate({ kind: "list_push", value: newValue, left: true });
                            }}
                            className="cursor-pointer rounded border px-2.5 py-1"
                            style={{ borderColor: "var(--border-strong)" }}
                          >
                            {t("redis.pushLeft")}
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              if (newValue) void handleMutate({ kind: "list_push", value: newValue, left: false });
                            }}
                            className="cursor-pointer rounded px-2.5 py-1 font-medium"
                            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                          >
                            {t("redis.pushRight")}
                          </button>
                        </div>
                      )}
                      <div className="overflow-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
                        <table className="w-full text-left font-mono text-xs">
                          <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                            <tr>
                              <th className="w-16 px-3 py-1.5">#</th>
                              <th className="px-3 py-1.5">{t("redis.value")}</th>
                              {!readOnly && <th className="w-12 px-2 py-1.5" />}
                            </tr>
                          </thead>
                          <tbody>
                            {detail.value.items.map((item, idx) => (
                              <tr key={idx} className="border-t" style={{ borderColor: "var(--border-subtle)" }}>
                                <td className="px-3 py-1.5 opacity-60">{idx}</td>
                                <td className="px-3 py-1.5 break-all whitespace-pre-wrap">{item}</td>
                                {!readOnly && (
                                  <td className="px-2 py-1 text-right">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        void handleMutate({ kind: "list_remove", value: item });
                                      }}
                                      className="cursor-pointer opacity-60 hover:opacity-100"
                                      style={{ color: "var(--danger)" }}
                                    >
                                      <Trash2 className="h-3.5 w-3.5" />
                                    </button>
                                  </td>
                                )}
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                      <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                        Showing {detail.value.items.length} / {detail.value.total} items
                      </div>
                    </div>
                  )}

                  {detail.value.kind === "set" && (
                    <div className="space-y-3">
                      {!readOnly && (
                        <form
                          onSubmit={(e) => {
                            e.preventDefault();
                            if (newValue) void handleMutate({ kind: "set_add", member: newValue });
                          }}
                          className="flex items-center gap-2 text-xs"
                        >
                          <input
                            value={newValue}
                            onChange={(e) => setNewValue(e.target.value)}
                            placeholder={t("redis.member")}
                            className="min-w-0 flex-1 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <button
                            type="submit"
                            className="cursor-pointer rounded px-3 py-1 font-medium"
                            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                          >
                            {t("redis.add")}
                          </button>
                        </form>
                      )}
                      <div className="space-y-1">
                        {detail.value.members.map((m) => (
                          <div
                            key={m}
                            className="flex items-center justify-between rounded border px-3 py-1.5 font-mono text-xs"
                            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
                          >
                            <span className="break-all">{m}</span>
                            {!readOnly && (
                              <button
                                type="button"
                                onClick={() => {
                                  void handleMutate({ kind: "set_remove", member: m });
                                }}
                                className="ml-2 cursor-pointer opacity-60 hover:opacity-100"
                                style={{ color: "var(--danger)" }}
                              >
                                <Trash2 className="h-3.5 w-3.5" />
                              </button>
                            )}
                          </div>
                        ))}
                      </div>
                    </div>
                  )}

                  {detail.value.kind === "zset" && (
                    <div className="space-y-3">
                      {!readOnly && (
                        <form
                          onSubmit={(e) => {
                            e.preventDefault();
                            if (newValue) {
                              void handleMutate({
                                kind: "zset_add",
                                member: newValue,
                                score: Number.parseFloat(newScore) || 0,
                              });
                            }
                          }}
                          className="flex items-center gap-2 text-xs"
                        >
                          <input
                            type="number"
                            step="any"
                            value={newScore}
                            onChange={(e) => setNewScore(e.target.value)}
                            placeholder={t("redis.score")}
                            className="w-28 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <input
                            value={newValue}
                            onChange={(e) => setNewValue(e.target.value)}
                            placeholder={t("redis.member")}
                            className="min-w-0 flex-1 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <button
                            type="submit"
                            className="cursor-pointer rounded px-3 py-1 font-medium"
                            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                          >
                            {t("redis.add")}
                          </button>
                        </form>
                      )}
                      <div className="overflow-auto rounded border" style={{ borderColor: "var(--border-subtle)" }}>
                        <table className="w-full text-left font-mono text-xs">
                          <thead style={{ backgroundColor: "var(--bg-elevated)" }}>
                            <tr>
                              <th className="w-32 px-3 py-1.5">{t("redis.score")}</th>
                              <th className="px-3 py-1.5">{t("redis.member")}</th>
                              {!readOnly && <th className="w-12 px-2 py-1.5" />}
                            </tr>
                          </thead>
                          <tbody>
                            {detail.value.members.map((m) => (
                              <tr key={m.member} className="border-t" style={{ borderColor: "var(--border-subtle)" }}>
                                <td className="px-3 py-1.5 font-semibold" style={{ color: "var(--accent)" }}>
                                  {m.score}
                                </td>
                                <td className="px-3 py-1.5 break-all">{m.member}</td>
                                {!readOnly && (
                                  <td className="px-2 py-1 text-right">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        void handleMutate({ kind: "zset_remove", member: m.member });
                                      }}
                                      className="cursor-pointer opacity-60 hover:opacity-100"
                                      style={{ color: "var(--danger)" }}
                                    >
                                      <Trash2 className="h-3.5 w-3.5" />
                                    </button>
                                  </td>
                                )}
                              </tr>
                            ))}
                          </tbody>
                        </table>
                      </div>
                    </div>
                  )}

                  {detail.value.kind === "stream" && (
                    <div className="space-y-3">
                      {!readOnly && (
                        <form
                          onSubmit={(e) => {
                            e.preventDefault();
                            if (newField.trim()) {
                              void handleMutate({
                                kind: "stream_add",
                                fields: [{ field: newField.trim(), value: newValue }],
                              });
                            }
                          }}
                          className="flex items-center gap-2 text-xs"
                        >
                          <input
                            value={newField}
                            onChange={(e) => setNewField(e.target.value)}
                            placeholder={t("redis.field")}
                            className="w-40 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <input
                            value={newValue}
                            onChange={(e) => setNewValue(e.target.value)}
                            placeholder={t("redis.value")}
                            className="min-w-0 flex-1 rounded border px-2 py-1 font-mono outline-none"
                            style={inputStyle}
                          />
                          <button
                            type="submit"
                            className="cursor-pointer rounded px-3 py-1 font-medium"
                            style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                          >
                            XADD
                          </button>
                        </form>
                      )}
                      <div className="space-y-2">
                        {detail.value.entries.map((entry) => (
                          <div
                            key={entry.id}
                            className="rounded border p-2.5 font-mono text-xs"
                            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
                          >
                            <div className="mb-1 flex items-center justify-between">
                              <span className="font-semibold" style={{ color: "var(--accent)" }}>
                                {entry.id}
                              </span>
                              {!readOnly && (
                                <button
                                  type="button"
                                  onClick={() => {
                                    void handleMutate({ kind: "stream_delete", id: entry.id });
                                  }}
                                  className="cursor-pointer opacity-60 hover:opacity-100"
                                  style={{ color: "var(--danger)" }}
                                >
                                  <Trash2 className="h-3.5 w-3.5" />
                                </button>
                              )}
                            </div>
                            <div className="space-y-0.5 text-[11px]">
                              {entry.fields.map((f, fi) => (
                                <div key={fi} className="flex gap-2">
                                  <span style={{ color: "var(--text-secondary)" }}>{f.field}:</span>
                                  <span className="break-all">{f.value}</span>
                                </div>
                              ))}
                            </div>
                          </div>
                        ))}
                      </div>
                    </div>
                  )}

                  {detail.value.kind === "unsupported" && (
                    <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                      Unsupported Redis type: {detail.value.raw_type}
                    </div>
                  )}
                </div>
              </>
            ) : detailError ? (
              <div
                className="m-4 rounded border p-3 font-mono text-xs"
                style={{
                  borderColor: "var(--danger)",
                  backgroundColor: "rgba(239,68,68,0.1)",
                  color: "var(--danger)",
                }}
              >
                {detailError}
              </div>
            ) : null}
          </div>
        </div>
      )}

      {/* Command Console */}
      {view === "console" && (
        <div className="flex min-h-0 flex-1 flex-col" style={{ backgroundColor: "var(--bg-canvas)" }}>
          {readOnly && (
            <div
              className="border-b px-4 py-1.5 text-xs"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "rgba(245,158,11,0.1)",
                color: "var(--warning)",
              }}
            >
              {t("redis.readOnlyHint")}
            </div>
          )}
          <div className="flex-1 space-y-2.5 overflow-y-auto p-4 font-mono text-xs">
            {consoleLog.map((item) => (
              <div key={item.id} className="space-y-1">
                <div className="flex items-center gap-2">
                  <span style={{ color: "var(--accent)" }}>db{item.db}&gt;</span>
                  <span className="font-semibold">{item.command}</span>
                  <span className="ml-auto text-[10px]" style={{ color: "var(--text-muted)" }}>
                    {item.durationMs} ms
                  </span>
                </div>
                <pre
                  className="rounded border px-3 py-2 break-all whitespace-pre-wrap"
                  style={{
                    borderColor: item.isError ? "var(--danger)" : "var(--border-subtle)",
                    backgroundColor: item.isError ? "rgba(239,68,68,0.08)" : "var(--bg-surface)",
                    color: item.isError ? "var(--danger)" : "var(--text-primary)",
                  }}
                >
                  {item.formatted}
                </pre>
              </div>
            ))}
            <div ref={consoleEndRef} />
          </div>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void execConsole(cmdInput);
            }}
            className="flex shrink-0 items-center gap-2 border-t px-4 py-2.5 font-mono text-xs"
            style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
          >
            <span style={{ color: "var(--accent)" }}>db{db}&gt;</span>
            <input
              type="text"
              value={cmdInput}
              disabled={cmdRunning}
              onChange={(e) => setCmdInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "ArrowUp" && cmdHistory.length > 0) {
                  e.preventDefault();
                  const next = Math.min(historyIdx + 1, cmdHistory.length - 1);
                  setHistoryIdx(next);
                  setCmdInput(cmdHistory[next]);
                } else if (e.key === "ArrowDown") {
                  e.preventDefault();
                  const next = historyIdx - 1;
                  if (next < 0) {
                    setHistoryIdx(-1);
                    setCmdInput("");
                  } else {
                    setHistoryIdx(next);
                    setCmdInput(cmdHistory[next]);
                  }
                }
              }}
              placeholder={t("redis.consolePlaceholder")}
              className="min-w-0 flex-1 bg-transparent outline-none"
            />
            <button
              type="submit"
              disabled={cmdRunning || !cmdInput.trim()}
              className="cursor-pointer rounded px-3 py-1 font-sans text-xs font-medium disabled:opacity-40"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
            >
              {t("redis.consoleRun")}
            </button>
            <button
              type="button"
              onClick={() => setConsoleLog([])}
              className="cursor-pointer rounded border px-2.5 py-1 font-sans text-xs"
              style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
            >
              {t("redis.consoleClear")}
            </button>
          </form>
        </div>
      )}

      {/* Server Info */}
      {view === "info" && (
        <div className="flex-1 overflow-y-auto p-5" style={{ backgroundColor: "var(--bg-canvas)" }}>
          <div className="mb-4 flex items-center justify-between">
            <h3 className="flex items-center gap-2 text-sm font-semibold">
              <Database className="h-4 w-4" style={{ color: "var(--accent)" }} />
              {t("redis.tabInfo")}
            </h3>
            <button
              type="button"
              disabled={infoLoading}
              onClick={() => {
                void loadInfo();
              }}
              className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
              style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
            >
              <RefreshCw className={`h-3.5 w-3.5 ${infoLoading ? "animate-spin" : ""}`} />
              {t("redis.refresh")}
            </button>
          </div>
          {infoError && (
            <div
              className="mb-4 rounded border px-3 py-2 text-xs"
              style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
            >
              {infoError}
            </div>
          )}
          {serverInfo && (
            <div className="space-y-5">
              <div className="grid grid-cols-2 gap-3 md:grid-cols-3 lg:grid-cols-5">
                {[
                  [t("redis.infoVersion"), serverInfo.version],
                  [t("redis.infoMode"), serverInfo.mode],
                  [t("redis.infoRole"), serverInfo.role],
                  [t("redis.infoUptime"), formatUptime(serverInfo.uptime_secs)],
                  [t("redis.infoClients"), String(serverInfo.connected_clients)],
                  [t("redis.infoMemory"), serverInfo.used_memory_human],
                  [t("redis.infoPeak"), serverInfo.used_memory_peak_human],
                  [t("redis.infoOps"), String(serverInfo.instantaneous_ops_per_sec)],
                  [t("redis.infoCommands"), String(serverInfo.total_commands_processed)],
                ].map(([label, val]) => (
                  <div
                    key={label}
                    className="rounded-lg border p-3"
                    style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-subtle)" }}
                  >
                    <div className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                      {label}
                    </div>
                    <div className="mt-1 truncate font-mono text-sm font-semibold">{val}</div>
                  </div>
                ))}
              </div>

              <div className="space-y-3">
                {Object.entries(serverInfo.raw_sections).map(([section, pairs]) => (
                  <details
                    key={section}
                    open={section === "Server" || section === "Keyspace"}
                    className="rounded-lg border"
                    style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-surface)" }}
                  >
                    <summary className="cursor-pointer px-3.5 py-2 text-xs font-semibold">
                      {section} ({pairs.length})
                    </summary>
                    <div className="border-t px-3.5 py-2" style={{ borderColor: "var(--border-subtle)" }}>
                      <table className="w-full text-left font-mono text-[11px]">
                        <tbody>
                          {pairs.map(([k, v]) => (
                            <tr key={k}>
                              <td className="w-64 py-0.5 pr-3" style={{ color: "var(--text-secondary)" }}>
                                {k}
                              </td>
                              <td className="py-0.5 break-all">{v}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  </details>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* New Key Modal */}
      {newKeyOpen && (
        <div
          className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setNewKeyOpen(false);
          }}
        >
          <form
            onSubmit={(e) => {
              void handleCreateKey(e);
            }}
            className="dbcat-modal w-full max-w-md space-y-3 rounded-xl border p-5"
            style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
          >
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold">{t("redis.newKey")}</h3>
              <button
                type="button"
                onClick={() => {
                  setCreateError(null);
                  setNewKeyOpen(false);
                }}
                className="cursor-pointer opacity-70 hover:opacity-100"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            {createError && (
              <div
                className="rounded border px-2.5 py-1.5 text-xs break-all"
                style={{
                  borderColor: "var(--danger)",
                  backgroundColor: "rgba(239,68,68,0.1)",
                  color: "var(--danger)",
                }}
              >
                {createError}
              </div>
            )}
            <label className="block text-xs">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {t("redis.keyName")}
              </span>
              <input
                required
                value={nkName}
                onChange={(e) => setNkName(e.target.value)}
                className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                style={inputStyle}
              />
            </label>
            <div className="grid grid-cols-2 gap-3 text-xs">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("redis.keyType")}
                </span>
                <select
                  value={nkType}
                  onChange={(e) => setNkType(e.target.value)}
                  className="w-full rounded border px-2 py-1.5 outline-none"
                  style={inputStyle}
                >
                  <option value="string">String</option>
                  <option value="hash">Hash</option>
                  <option value="list">List</option>
                  <option value="set">Set</option>
                  <option value="zset">ZSet</option>
                  <option value="stream">Stream</option>
                </select>
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("redis.ttlOptional")}
                </span>
                <input
                  type="number"
                  min={1}
                  value={nkTtl}
                  onChange={(e) => setNkTtl(e.target.value)}
                  className="w-full rounded border px-2 py-1.5 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
            </div>
            {(nkType === "hash" || nkType === "stream") && (
              <label className="block text-xs">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("redis.field")}
                </span>
                <input
                  required
                  value={nkField}
                  onChange={(e) => setNkField(e.target.value)}
                  className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
            )}
            {nkType === "zset" && (
              <label className="block text-xs">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("redis.score")}
                </span>
                <input
                  type="number"
                  step="any"
                  value={nkScore}
                  onChange={(e) => setNkScore(e.target.value)}
                  className="w-full rounded border px-2.5 py-1.5 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
            )}
            <label className="block text-xs">
              <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                {nkType === "set" || nkType === "zset" ? t("redis.member") : t("redis.value")}
              </span>
              <textarea
                rows={3}
                value={nkValue}
                onChange={(e) => setNkValue(e.target.value)}
                className="w-full rounded border p-2 font-mono outline-none"
                style={inputStyle}
              />
            </label>
            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => setNewKeyOpen(false)}
                className="cursor-pointer rounded border px-3 py-1.5 text-xs"
                style={{ borderColor: "var(--border-subtle)" }}
              >
                {t("dialog.cancel")}
              </button>
              <button
                type="submit"
                className="cursor-pointer rounded px-3.5 py-1.5 text-xs font-medium"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {t("dialog.confirm")}
              </button>
            </div>
          </form>
        </div>
      )}

      {renameOpen && detail && (
        <ActionDialog
          title={t("redis.rename")}
          inputLabel={t("redis.keyName")}
          initialValue={detail.key}
          onCancel={() => setRenameOpen(false)}
          onConfirm={async (newName) => {
            try {
              await redisRenameKey(tab.connectionId, db, detail.key, newName);
              setRenameOpen(false);
              await runScan(true, "0");
              await loadKeyDetail(newName);
            } catch (err) {
              setDetailError(formatIpcError(err));
              setRenameOpen(false);
            }
          }}
        />
      )}

      {deleteOpen && detail && (
        <ActionDialog
          title={t("redis.deleteKey")}
          description={t("redis.deleteConfirm", { key: detail.key })}
          danger
          onCancel={() => setDeleteOpen(false)}
          onConfirm={async () => {
            try {
              await redisDeleteKeys(tab.connectionId, db, [detail.key]);
              setDeleteOpen(false);
              setSelectedKey(null);
              setDetail(null);
              await runScan(true, "0");
              void loadRedisDatabases(tab.connectionId);
            } catch (err) {
              setDetailError(formatIpcError(err));
              setDeleteOpen(false);
            }
          }}
        />
      )}

      {keyCtxMenu && (
        <ContextMenu
          x={keyCtxMenu.x}
          y={keyCtxMenu.y}
          items={keyCtxMenu.items}
          onClose={() => setKeyCtxMenu(null)}
        />
      )}

      {ctxDeleteKey && (
        <ActionDialog
          title={t("redis.deleteKey")}
          description={t("redis.deleteConfirm", { key: ctxDeleteKey })}
          danger
          onCancel={() => setCtxDeleteKey(null)}
          onConfirm={async () => {
            const targetKey = ctxDeleteKey;
            try {
              await redisDeleteKeys(tab.connectionId, db, [targetKey]);
              setCtxDeleteKey(null);
              if (selectedKey === targetKey) {
                setSelectedKey(null);
                setDetail(null);
              }
              await runScan(true, "0");
              void loadRedisDatabases(tab.connectionId);
            } catch (err) {
              setDetailError(formatIpcError(err));
              setCtxDeleteKey(null);
            }
          }}
        />
      )}

      {pendingDestructiveCmd && (
        <ActionDialog
          title={t("redis.destructiveTitle")}
          description={`${t("redis.destructiveDesc")}\n${pendingDestructiveCmd}`}
          danger
          onCancel={() => setPendingDestructiveCmd(null)}
          onConfirm={async () => {
            const cmd = pendingDestructiveCmd;
            setPendingDestructiveCmd(null);
            await execConsole(cmd, true);
          }}
        />
      )}
    </div>
  );
}
