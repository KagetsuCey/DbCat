import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Check,
  Copy,
  Eye,
  EyeOff,
  Loader2,
  Plug,
  Power,
  RefreshCw,
  RotateCw,
  Save,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type McpAuditEntry,
  type McpConfig,
  type McpOAuthGrantSummary,
  type McpStatus,
  clearMcpAuditLogs,
  formatIpcError,
  getMcpStatus,
  getMcpToken,
  listMcpAuditLogs,
  listMcpOAuthGrants,
  revokeAllMcpOAuthGrants,
  revokeMcpOAuthGrant,
  rotateMcpToken,
  startMcpServer,
  stopMcpServer,
  updateMcpConfig,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

type SnippetTab = "oauth" | "http" | "cursor" | "claude";

const MCP_TOOLS = [
  "list_connections",
  "list_databases",
  "list_schemas",
  "list_objects",
  "get_table_schema",
  "list_table_indexes",
  "get_object_definition",
  "execute_sql",
  "explain_sql",
  "compare_schemas",
  "get_er_diagram",
  "redis_inspect",
  "mongo_inspect",
];

export function McpModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.mcpModalOpen);
  const close = useWorkbenchStore((s) => s.closeMcpModal);
  const setMcpRunning = useWorkbenchStore((s) => s.setMcpRunning);
  const connections = useWorkbenchStore((s) => s.connections);

  const [status, setStatus] = useState<McpStatus | null>(null);
  const [draft, setDraft] = useState<McpConfig>({
    port: 34215,
    auto_start: false,
    read_only: true,
    max_rows: 200,
    allowed_connection_ids: [],
  });
  const [revealedToken, setRevealedToken] = useState<string | null>(null);
  const [auditLogs, setAuditLogs] = useState<McpAuditEntry[]>([]);
  const [grants, setGrants] = useState<McpOAuthGrantSummary[]>([]);
  const [snippetTab, setSnippetTab] = useState<SnippetTab>("oauth");

  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const refreshAll = useCallback(async () => {
    try {
      const [st, logs, oauthGrants] = await Promise.all([
        getMcpStatus(),
        listMcpAuditLogs(),
        listMcpOAuthGrants(),
      ]);
      setStatus(st);
      setDraft(st.config);
      setAuditLogs(logs);
      setGrants(oauthGrants);
      setMcpRunning(st.running);
    } catch (err) {
      setError(formatIpcError(err));
    }
  }, [setMcpRunning]);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setRevealedToken(null);
    void refreshAll();
  }, [open, refreshAll]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  const tokenForSnippet = revealedToken ?? "<YOUR_DBCAT_MCP_TOKEN>";
  const endpointUrl = status?.endpoint_url ?? `http://127.0.0.1:${draft.port}/mcp`;

  const snippets = useMemo<Record<SnippetTab, string>>(
    () => ({
      oauth: JSON.stringify(
        {
          mcpServers: {
            dbcat: {
              url: endpointUrl,
            },
          },
        },
        null,
        2,
      ),
      http: JSON.stringify(
        {
          mcpServers: {
            dbcat: {
              url: endpointUrl,
              headers: {
                Authorization: `Bearer ${tokenForSnippet}`,
              },
            },
          },
        },
        null,
        2,
      ),
      cursor: JSON.stringify(
        {
          mcpServers: {
            dbcat: {
              type: "http",
              url: endpointUrl,
              headers: {
                Authorization: `Bearer ${tokenForSnippet}`,
              },
            },
          },
        },
        null,
        2,
      ),
      claude: `claude mcp add --transport http dbcat ${endpointUrl}`,
    }),
    [endpointUrl, tokenForSnippet],
  );

  if (!open) return null;

  const copyText = async (key: string, text: string) => {
    const ok = await copyTextSafe(text);
    if (!ok) return;
    setCopiedKey(key);
    window.setTimeout(() => setCopiedKey((prev) => (prev === key ? null : prev)), 1600);
  };

  const handleToggleServer = async () => {
    setBusy(true);
    setError(null);
    try {
      const st = status?.running ? await stopMcpServer() : await startMcpServer();
      setStatus(st);
      setDraft(st.config);
      setMcpRunning(st.running);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSaveConfig = async () => {
    setSaving(true);
    setError(null);
    try {
      const st = await updateMcpConfig({
        ...draft,
        port: Math.max(1024, Math.min(65535, Number(draft.port) || 34215)),
        max_rows: Math.max(1, Math.min(2000, Number(draft.max_rows) || 200)),
      });
      setStatus(st);
      setDraft(st.config);
      setMcpRunning(st.running);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRevealToken = async () => {
    if (revealedToken) {
      setRevealedToken(null);
      return;
    }
    try {
      const tok = await getMcpToken();
      setRevealedToken(tok);
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleCopyToken = async () => {
    try {
      const tok = revealedToken ?? (await getMcpToken());
      await copyText("token", tok);
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const handleRotateToken = async () => {
    setError(null);
    try {
      const tok = await rotateMcpToken();
      setRevealedToken(tok);
      await refreshAll();
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  const allowAll = draft.allowed_connection_ids.length === 0;

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[88vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        {/* Header */}
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2.5">
            <Plug className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("mcp.title")}</h2>
            <span
              className="flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium"
              style={{
                backgroundColor: status?.running ? "rgba(34,197,94,0.16)" : "var(--bg-elevated)",
                color: status?.running ? "var(--success)" : "var(--text-muted)",
              }}
            >
              <span
                className="h-1.5 w-1.5 rounded-full"
                style={{
                  backgroundColor: status?.running ? "var(--success)" : "var(--text-muted)",
                }}
              />
              {status?.running ? t("mcp.statusRunning") : t("mcp.statusStopped")}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                void handleToggleServer();
              }}
              className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-xs font-medium disabled:opacity-45"
              style={{
                backgroundColor: status?.running ? "rgba(239,68,68,0.15)" : "var(--accent)",
                color: status?.running ? "var(--danger)" : "var(--accent-fg)",
              }}
            >
              {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Power className="h-3.5 w-3.5" />}
              {status?.running ? t("mcp.stop") : t("mcp.start")}
            </button>
            <button
              type="button"
              onClick={close}
              className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto p-5 text-xs">
          {error && (
            <div
              className="rounded border px-3 py-2 break-all"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239,68,68,0.1)",
                color: "var(--danger)",
              }}
            >
              {error}
            </div>
          )}

          {/* Security notice + endpoint */}
          <div
            className="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3.5 py-2.5"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
          >
            <div className="flex items-center gap-2">
              <ShieldCheck className="h-4 w-4 shrink-0" style={{ color: "var(--success)" }} />
              <span className="font-mono text-xs">{endpointUrl}</span>
              <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                · {t("mcp.loopbackHint")}
              </span>
            </div>
            <button
              type="button"
              onClick={() => {
                void copyText("url", endpointUrl);
              }}
              className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] hover:bg-white/5"
              style={{ borderColor: "var(--border-strong)" }}
            >
              {copiedKey === "url" ? <Check className="h-3 w-3 text-emerald-400" /> : <Copy className="h-3 w-3" />}
              {copiedKey === "url" ? t("mcp.copied") : t("mcp.copyUrl")}
            </button>
          </div>

          {/* Out-of-band OAuth Pairing Code (shown while running) */}
          {status?.running && status.oauth_pairing_code && (
            <div
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3.5 py-2"
              style={{
                borderColor: "var(--accent)",
                backgroundColor: "var(--accent-soft)",
              }}
            >
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-[11px] font-semibold" style={{ color: "var(--accent)" }}>
                  {t("mcp.pairingCodeLabel")}:
                </span>
                <span className="rounded px-2 py-0.5 font-mono text-sm font-bold tracking-[0.2em] select-text">
                  {status.oauth_pairing_code}
                </span>
                <span className="text-[11px]" style={{ color: "var(--text-secondary)" }}>
                  · {t("mcp.pairingCodeHint")}
                </span>
              </div>
              <button
                type="button"
                onClick={() => {
                  void copyText("pairing", status.oauth_pairing_code!);
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px]"
                style={{
                  borderColor: "var(--border-strong)",
                  backgroundColor: "var(--bg-surface)",
                }}
              >
                {copiedKey === "pairing" ? (
                  <Check className="h-3 w-3 text-emerald-400" />
                ) : (
                  <Copy className="h-3 w-3" />
                )}
                {copiedKey === "pairing" ? t("mcp.copied") : t("mcp.copyToken")}
              </button>
            </div>
          )}

          {/* Token bar */}
          <div className="space-y-1.5">
            <div className="text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
              {t("mcp.tokenLabel")}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <div
                className="min-w-60 flex-1 truncate rounded border px-3 py-1.5 font-mono"
                style={inputStyle}
              >
                {revealedToken ?? (status?.token_preview || "—")}
              </div>
              <button
                type="button"
                onClick={() => {
                  void handleRevealToken();
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5 hover:bg-white/5"
                style={{ borderColor: "var(--border-strong)" }}
              >
                {revealedToken ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                {revealedToken ? t("mcp.hideToken") : t("mcp.revealToken")}
              </button>
              <button
                type="button"
                onClick={() => {
                  void handleCopyToken();
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5 hover:bg-white/5"
                style={{ borderColor: "var(--border-strong)" }}
              >
                {copiedKey === "token" ? <Check className="h-3.5 w-3.5 text-emerald-400" /> : <Copy className="h-3.5 w-3.5" />}
                {copiedKey === "token" ? t("mcp.copied") : t("mcp.copyToken")}
              </button>
              <button
                type="button"
                onClick={() => {
                  void handleRotateToken();
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5 hover:bg-white/5"
                style={{ borderColor: "var(--border-strong)", color: "var(--warning)" }}
              >
                <RotateCw className="h-3.5 w-3.5" />
                {t("mcp.rotateToken")}
              </button>
            </div>
          </div>

          {/* Settings */}
          <div
            className="space-y-3 rounded-lg border p-3.5"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
          >
            <div className="flex flex-wrap items-end gap-4">
              <label className="w-28">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("mcp.port")}
                </span>
                <input
                  type="number"
                  min={1024}
                  max={65535}
                  value={draft.port}
                  onChange={(e) => setDraft((p) => ({ ...p, port: Number(e.target.value) }))}
                  className="w-full rounded border px-2 py-1 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
              <label className="w-28">
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("mcp.maxRows")}
                </span>
                <input
                  type="number"
                  min={1}
                  max={2000}
                  value={draft.max_rows}
                  onChange={(e) => setDraft((p) => ({ ...p, max_rows: Number(e.target.value) }))}
                  className="w-full rounded border px-2 py-1 font-mono outline-none"
                  style={inputStyle}
                />
              </label>
              <label className="flex cursor-pointer items-center gap-1.5 pb-1.5">
                <input
                  type="checkbox"
                  checked={draft.read_only}
                  onChange={(e) => setDraft((p) => ({ ...p, read_only: e.target.checked }))}
                />
                <span>{t("mcp.readOnlyToggle")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-1.5 pb-1.5">
                <input
                  type="checkbox"
                  checked={draft.auto_start}
                  onChange={(e) => setDraft((p) => ({ ...p, auto_start: e.target.checked }))}
                />
                <span>{t("mcp.autoStartToggle")}</span>
              </label>
              <button
                type="button"
                disabled={saving}
                onClick={() => {
                  void handleSaveConfig();
                }}
                className="ml-auto flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 font-medium disabled:opacity-45"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
                {t("mcp.saveConfig")}
              </button>
            </div>

            <div className="space-y-1.5 border-t pt-2.5" style={{ borderColor: "var(--border-subtle)" }}>
              <div className="flex items-center gap-3">
                <span className="font-medium" style={{ color: "var(--text-secondary)" }}>
                  {t("mcp.allowedConnections")}
                </span>
                <label className="flex cursor-pointer items-center gap-1.5 text-[11px]">
                  <input
                    type="checkbox"
                    checked={allowAll}
                    onChange={(e) => {
                      if (e.target.checked) {
                        setDraft((p) => ({ ...p, allowed_connection_ids: [] }));
                      } else if (connections.length > 0) {
                        setDraft((p) => ({ ...p, allowed_connection_ids: [connections[0].id] }));
                      }
                    }}
                  />
                  <span>{t("mcp.allowAll")}</span>
                </label>
              </div>
              {!allowAll && connections.length > 0 && (
                <div className="flex flex-wrap gap-2">
                  {connections.map((c) => {
                    const checked = draft.allowed_connection_ids.includes(c.id);
                    return (
                      <label
                        key={c.id}
                        className="flex cursor-pointer items-center gap-1.5 rounded border px-2 py-1 text-[11px]"
                        style={{
                          borderColor: checked ? "var(--accent)" : "var(--border-subtle)",
                          backgroundColor: checked ? "var(--accent-soft)" : "var(--bg-surface)",
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={(e) =>
                            setDraft((p) => ({
                              ...p,
                              allowed_connection_ids: e.target.checked
                                ? [...p.allowed_connection_ids, c.id]
                                : p.allowed_connection_ids.filter((id) => id !== c.id),
                            }))
                          }
                        />
                        <span>{c.name}</span>
                        <span className="font-mono text-[10px] opacity-60">{c.db_type}</span>
                      </label>
                    );
                  })}
                </div>
              )}
            </div>
          </div>

          {/* Client Config Snippets */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <span className="mr-2 text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
                  {t("mcp.snippetsTitle")}
                </span>
                {(
                  [
                    ["oauth", "OAuth 2.1"],
                    ["claude", "Claude Code"],
                    ["http", "Bearer JSON"],
                    ["cursor", "Cursor Bearer"],
                  ] as const
                ).map(([k, label]) => (
                  <button
                    key={k}
                    type="button"
                    onClick={() => setSnippetTab(k)}
                    className="cursor-pointer rounded px-2 py-0.5 text-[11px]"
                    style={{
                      backgroundColor: snippetTab === k ? "var(--accent-soft)" : "transparent",
                      color: snippetTab === k ? "var(--accent)" : "var(--text-secondary)",
                    }}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <button
                type="button"
                onClick={() => {
                  void copyText("snippet", snippets[snippetTab]);
                }}
                className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] hover:bg-white/5"
                style={{ borderColor: "var(--border-strong)" }}
              >
                {copiedKey === "snippet" ? <Check className="h-3 w-3 text-emerald-400" /> : <Copy className="h-3 w-3" />}
                {copiedKey === "snippet" ? t("mcp.copied") : t("mcp.copySnippet")}
              </button>
            </div>
            <pre
              className="overflow-x-auto rounded-lg border p-3 font-mono text-[11px] leading-relaxed select-text"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: "var(--bg-canvas)",
              }}
            >
              {snippets[snippetTab]}
            </pre>
          </div>

          {/* Authorized OAuth Clients */}
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <span className="text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
                {t("mcp.oauthGrantsTitle")} ({grants.length})
              </span>
              {grants.length > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    void revokeAllMcpOAuthGrants()
                      .then(() => setGrants([]))
                      .catch((err) => setError(formatIpcError(err)));
                  }}
                  className="cursor-pointer rounded border px-2 py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
                >
                  {t("mcp.revokeAll")}
                </button>
              )}
            </div>
            <div
              className="max-h-36 overflow-y-auto rounded-lg border"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
            >
              {grants.length === 0 ? (
                <div className="py-4 text-center text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("mcp.noGrants")}
                </div>
              ) : (
                <table className="w-full text-left text-[11px]">
                  <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                    {grants.map((g) => (
                      <tr key={g.id}>
                        <td className="px-2.5 py-1.5 font-medium">{g.client_name}</td>
                        <td className="px-2 py-1.5">
                          <span
                            className="rounded px-1.5 py-0.5 text-[10px]"
                            style={{
                              backgroundColor: g.read_only
                                ? "rgba(34,197,94,0.14)"
                                : "rgba(245,158,11,0.14)",
                              color: g.read_only ? "var(--success)" : "var(--warning)",
                            }}
                          >
                            {g.read_only ? t("mcp.grantReadOnly") : t("mcp.grantReadWrite")}
                          </span>
                        </td>
                        <td className="px-2 py-1.5 font-mono opacity-65">
                          {g.last_used_at ? g.last_used_at.slice(0, 19).replace("T", " ") : g.created_at.slice(0, 19).replace("T", " ")}
                        </td>
                        <td className="w-20 px-2.5 py-1.5 text-right">
                          <button
                            type="button"
                            onClick={() => {
                              void revokeMcpOAuthGrant(g.id)
                                .then(() => setGrants((prev) => prev.filter((x) => x.id !== g.id)))
                                .catch((err) => setError(formatIpcError(err)));
                            }}
                            className="cursor-pointer rounded border px-2 py-0.5 text-[10px] hover:bg-white/5"
                            style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
                          >
                            {t("mcp.revoke")}
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>

          {/* Tools chips */}
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="mr-1 text-[11px]" style={{ color: "var(--text-muted)" }}>
              {t("mcp.toolsLabel")}:
            </span>
            {MCP_TOOLS.map((tool) => (
              <span
                key={tool}
                className="rounded border px-1.5 py-0.5 font-mono text-[10px]"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                  color: "var(--text-secondary)",
                }}
              >
                {tool}
              </span>
            ))}
          </div>

          {/* Audit log */}
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <span className="text-[11px] font-semibold uppercase tracking-wide" style={{ color: "var(--text-secondary)" }}>
                {t("mcp.auditTitle")} ({auditLogs.length})
              </span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => {
                    void refreshAll();
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  <RefreshCw className="h-3 w-3" />
                  {t("mcp.refresh")}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    void clearMcpAuditLogs().then(() => setAuditLogs([]));
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded border px-2 py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--border-subtle)" }}
                >
                  <Trash2 className="h-3 w-3" />
                  {t("mcp.clearLogs")}
                </button>
              </div>
            </div>
            <div
              className="max-h-44 overflow-y-auto rounded-lg border"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
            >
              {auditLogs.length === 0 ? (
                <div className="py-6 text-center text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {t("mcp.noLogs")}
                </div>
              ) : (
                <table className="w-full text-left font-mono text-[11px]">
                  <tbody className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                    {auditLogs.map((log) => (
                      <tr key={log.id}>
                        <td className="w-20 whitespace-nowrap px-2.5 py-1.5 opacity-60">
                          {log.timestamp.slice(11, 19)}
                        </td>
                        <td className="w-36 whitespace-nowrap px-2 py-1.5 font-semibold" style={{ color: log.ok ? "var(--accent)" : "var(--danger)" }}>
                          {log.tool ?? log.method}
                        </td>
                        <td className="truncate px-2 py-1.5" style={{ color: log.ok ? "var(--text-primary)" : "var(--danger)" }}>
                          {log.summary}
                        </td>
                        <td className="w-16 whitespace-nowrap px-2.5 py-1.5 text-right opacity-65">
                          {log.duration_ms}ms
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
