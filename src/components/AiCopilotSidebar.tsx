import { useEffect, useRef, useState } from "react";
import {
  Bot,
  Check,
  Code2,
  Copy,
  FilePlus2,
  Loader2,
  Send,
  Settings,
  ShieldCheck,
  Square,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type AiChatMessage,
  type AiTaskKind,
  cancelTransfer,
  formatIpcError,
  onAiStream,
  runAiAssist,
} from "@/lib/ipc";
import { dbCacheKey, useWorkbenchStore } from "@/store/workbench";

interface ChatEntry {
  id: string;
  role: "user" | "assistant";
  content: string;
  extractedSql?: string | null;
  includedTables?: string[];
  error?: string;
}

const COPILOT_TASKS: { id: AiTaskKind; labelKey: string }[] = [
  { id: "chat", labelKey: "ai.taskChat" },
  { id: "generate_sql", labelKey: "ai.taskGenerateSql" },
  { id: "explain_or_rewrite", labelKey: "ai.taskExplainRewrite" },
  { id: "generate_mongo_query", labelKey: "ai.taskMongoQuery" },
  { id: "generate_redis_cmd", labelKey: "ai.taskRedisCmd" },
];

export function AiCopilotSidebar() {
  const { locale, t } = useI18n();
  const close = useWorkbenchStore((s) => s.closeAiSidebar);
  const aiProfiles = useWorkbenchStore((s) => s.aiProfiles);
  const refreshAiProfiles = useWorkbenchStore((s) => s.refreshAiProfiles);
  const openAiSettingsModal = useWorkbenchStore((s) => s.openAiSettingsModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const updateQueryTab = useWorkbenchStore((s) => s.updateQueryTab);

  const [profileId, setProfileId] = useState("");
  const [task, setTask] = useState<AiTaskKind>("chat");
  const [connId, setConnId] = useState("");
  const [database, setDatabase] = useState("");
  const [schema, setSchema] = useState("");
  const [includeEditorSql, setIncludeEditorSql] = useState(true);
  const [input, setInput] = useState("");
  const [messages, setMessages] = useState<ChatEntry[]>([]);
  const [running, setRunning] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState<string | null>(null);
  const activeTaskIdRef = useRef<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    return () => {
      if (activeTaskIdRef.current) {
        void cancelTransfer(activeTaskIdRef.current);
        activeTaskIdRef.current = null;
      }
    };
  }, []);

  const activeTab = tabs.find((tb) => tb.id === activeTabId);
  const activeQueryTab = activeTab?.type === "query" ? activeTab : null;
  const selectedConn = connections.find((c) => c.id === connId);
  const hasSchemas = selectedConn?.db_type === "postgres" || selectedConn?.db_type === "mssql";
  const dbs = connId ? (databasesByConn[connId] ?? []) : [];
  const schemas = hasSchemas && connId && database ? (schemasByDb[dbCacheKey(connId, database)] ?? []) : [];

  useEffect(() => {
    void refreshAiProfiles();
  }, [refreshAiProfiles]);

  useEffect(() => {
    if (aiProfiles.length === 0) {
      if (profileId) setProfileId("");
      return;
    }
    if (!profileId || !aiProfiles.some((p) => p.id === profileId)) {
      const def = aiProfiles.find((p) => p.is_default) ?? aiProfiles[0];
      setProfileId(def.id);
    }
  }, [aiProfiles, profileId]);

  // Seed connection/database from active tab when sidebar opens
  useEffect(() => {
    if (connId) return;
    if (activeTab && "connectionId" in activeTab && activeTab.connectionId) {
      setConnId(activeTab.connectionId);
      if ("database" in activeTab && activeTab.database) setDatabase(activeTab.database);
      if ("schema" in activeTab && activeTab.schema) setSchema(activeTab.schema);
    }
  }, [activeTab, connId]);

  useEffect(() => {
    if (!connId || !database || !hasSchemas) return;
    if (!schemasByDb[dbCacheKey(connId, database)]) {
      void loadSchemas(connId, database);
    }
  }, [connId, database, hasSchemas, schemasByDb, loadSchemas]);

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [messages, running]);

  const handleSend = async () => {
    const prompt = input.trim();
    if (!prompt || running) return;
    if (aiProfiles.length === 0) {
      openAiSettingsModal();
      return;
    }

    const historyPayload: AiChatMessage[] = messages
      .filter((m) => m.content.trim().length > 0 && !m.error)
      .slice(-20)
      .map((m) => ({ role: m.role, content: m.content }));

    const userMsgId = `u-${Date.now()}`;
    const assistantMsgId = `a-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`;
    const tid = `copilot-${Date.now()}-${Math.random().toString(16).slice(2, 6)}`;

    setInput("");
    setMessages((prev) => [
      ...prev,
      { id: userMsgId, role: "user", content: prompt },
      { id: assistantMsgId, role: "assistant", content: "" },
    ]);
    setRunning(true);
    setActiveTaskId(tid);
    activeTaskIdRef.current = tid;

    let unlisten: (() => void) | null = null;
    try {
      unlisten = await onAiStream((chunk) => {
        if (chunk.task_id !== tid) return;
        if (chunk.delta) {
          setMessages((prev) =>
            prev.map((m) =>
              m.id === assistantMsgId ? { ...m, content: m.content + chunk.delta } : m,
            ),
          );
        }
        if (chunk.error) {
          setMessages((prev) =>
            prev.map((m) => (m.id === assistantMsgId ? { ...m, error: chunk.error ?? undefined } : m)),
          );
        }
      });

      const res = await runAiAssist(
        {
          profile_id: profileId || null,
          task,
          prompt,
          history: historyPayload,
          locale,
          connection_id: connId || null,
          database: database || null,
          schema: hasSchemas ? schema || (selectedConn?.db_type === "mssql" ? "dbo" : "public") : null,
          db_type: selectedConn?.db_type ?? null,
          sql: includeEditorSql && activeQueryTab?.sql.trim() ? activeQueryTab.sql : null,
        },
        tid,
      );

      setMessages((prev) =>
        prev.map((m) =>
          m.id === assistantMsgId
            ? {
                ...m,
                content: res.full_text,
                extractedSql: res.extracted_sql,
                includedTables: res.included_tables,
              }
            : m,
        ),
      );
    } catch (err) {
      const msg = formatIpcError(err);
      setMessages((prev) =>
        prev.map((m) => (m.id === assistantMsgId ? { ...m, error: msg } : m)),
      );
    } finally {
      if (unlisten) unlisten();
      setRunning(false);
      setActiveTaskId(null);
      activeTaskIdRef.current = null;
    }
  };

  const handleInsertSql = (sql: string) => {
    if (activeQueryTab) {
      const nextSql = activeQueryTab.sql.trim()
        ? `${activeQueryTab.sql.trimEnd()}\n\n${sql}`
        : sql;
      updateQueryTab(activeQueryTab.id, { sql: nextSql });
    } else {
      openQueryTab({
        connectionId: connId || undefined,
        database: database || undefined,
        schema: hasSchemas ? schema || undefined : undefined,
        initialSql: sql,
      });
    }
  };

  const handleCopy = async (id: string, text: string) => {
    const ok = await copyTextSafe(text);
    if (!ok) return;
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1500);
  };

  const selectStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-subtle)",
    color: "var(--text-primary)",
  };

  return (
    <aside
      className="flex h-full w-[380px] shrink-0 flex-col border-l select-text"
      style={{
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      {/* Header */}
      <div
        className="flex h-11 shrink-0 items-center justify-between border-b px-3"
        style={{ borderColor: "var(--border-subtle)" }}
      >
        <div className="flex min-w-0 items-center gap-2">
          <Bot className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
          <span className="truncate text-[13px] font-semibold">{t("ai.copilotTitle")}</span>
          <span
            className="hidden shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[9px] sm:inline-flex"
            style={{ backgroundColor: "rgba(34,197,94,0.14)", color: "var(--success)" }}
          >
            <ShieldCheck className="h-2.5 w-2.5" />
            {t("ai.privacyBadge")}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={running}
            onClick={() => setMessages([])}
            title={t("ai.newChat")}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded disabled:opacity-40"
            style={{ color: "var(--text-secondary)" }}
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={openAiSettingsModal}
            title={t("topBar.aiSettings")}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded"
            style={{ color: "var(--text-secondary)" }}
          >
            <Settings className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={close}
            className="dbcat-icon-btn flex h-6 w-6 cursor-pointer items-center justify-center rounded"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Context bar */}
      <div
        className="space-y-1.5 border-b px-3 py-2 text-[11px]"
        style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
      >
        <div className="grid grid-cols-2 gap-1.5">
          <select
            value={profileId}
            onChange={(e) => setProfileId(e.target.value)}
            className="truncate rounded border px-1.5 py-1 outline-none"
            style={selectStyle}
          >
            {aiProfiles.length === 0 ? (
              <option value="">{t("ai.noProfiles")}</option>
            ) : (
              aiProfiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name} ({p.model})
                </option>
              ))
            )}
          </select>
          <select
            value={task}
            onChange={(e) => setTask(e.target.value as AiTaskKind)}
            className="truncate rounded border px-1.5 py-1 outline-none"
            style={selectStyle}
          >
            {COPILOT_TASKS.map((tk) => (
              <option key={tk.id} value={tk.id}>
                {t(tk.labelKey as Parameters<typeof t>[0])}
              </option>
            ))}
          </select>
        </div>

        <div className="grid grid-cols-2 gap-1.5">
          <select
            value={connId}
            onChange={(e) => {
              const next = e.target.value;
              setConnId(next);
              const nc = connections.find((c) => c.id === next);
              setDatabase(nc?.database_name ?? "");
              setSchema(nc?.db_type === "postgres" ? "public" : nc?.db_type === "mssql" ? "dbo" : "");
              if (next && !databasesByConn[next] && nc?.db_type !== "redis") {
                void loadDatabases(next);
              }
            }}
            className="truncate rounded border px-1.5 py-1 outline-none"
            style={selectStyle}
          >
            <option value="">{t("query.selectConnection")}</option>
            {connections.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name} ({c.db_type})
              </option>
            ))}
          </select>
          <select
            value={database}
            disabled={!connId || selectedConn?.db_type === "redis"}
            onChange={(e) => {
              const nextDb = e.target.value;
              setDatabase(nextDb);
              setSchema(selectedConn?.db_type === "postgres" ? "public" : selectedConn?.db_type === "mssql" ? "dbo" : "");
            }}
            className="truncate rounded border px-1.5 py-1 font-mono outline-none disabled:opacity-50"
            style={selectStyle}
          >
            <option value="">{t("query.selectDatabase")}</option>
            {database && !dbs.includes(database) && <option value={database}>{database}</option>}
            {dbs.map((db) => (
              <option key={db} value={db}>
                {db}
              </option>
            ))}
          </select>
        </div>

        <div className="flex items-center justify-between gap-2">
          {hasSchemas ? (
            <select
              value={schema}
              disabled={!database}
              onChange={(e) => setSchema(e.target.value)}
              className="max-w-36 truncate rounded border px-1.5 py-0.5 font-mono outline-none"
              style={selectStyle}
            >
              {schema && !schemas.includes(schema) && <option value={schema}>{schema}</option>}
              {schemas.map((s) => (
                <option key={s} value={s}>
                  {s}
                </option>
              ))}
            </select>
          ) : (
            <span />
          )}
          <label className="flex cursor-pointer items-center gap-1 text-[10px]" style={{ color: "var(--text-secondary)" }}>
            <input
              type="checkbox"
              checked={includeEditorSql}
              onChange={(e) => setIncludeEditorSql(e.target.checked)}
            />
            {t("ai.includeActiveSql")}
          </label>
        </div>
      </div>

      {/* Message feed */}
      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto p-3 text-xs">
        {messages.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-4 text-center" style={{ color: "var(--text-muted)" }}>
            <Bot className="h-7 w-7 opacity-40" />
            <p>{t("ai.copilotEmptyHint")}</p>
          </div>
        ) : (
          messages.map((m) => (
            <div
              key={m.id}
              className={`flex flex-col ${m.role === "user" ? "items-end" : "items-start"}`}
            >
              <div
                className="max-w-[94%] rounded-lg border px-3 py-2 break-words whitespace-pre-wrap leading-relaxed"
                style={{
                  borderColor: m.role === "user" ? "var(--accent-border)" : "var(--border-subtle)",
                  backgroundColor: m.role === "user" ? "var(--accent-soft)" : "var(--bg-elevated)",
                  color: "var(--text-primary)",
                }}
              >
                {m.content || (running && m.role === "assistant" && !m.error ? (
                  <span className="inline-flex items-center gap-1 text-[11px]" style={{ color: "var(--text-muted)" }}>
                    <Loader2 className="h-3 w-3 animate-spin" />
                    {t("ai.thinking")}
                  </span>
                ) : null)}
                {m.error && (
                  <div className="mt-1 font-mono text-[11px]" style={{ color: "var(--danger)" }}>
                    {m.error}
                  </div>
                )}
              </div>

              {m.role === "assistant" && (m.includedTables?.length || m.extractedSql) ? (
                <div className="mt-1 flex max-w-[94%] flex-wrap items-center gap-1">
                  {m.extractedSql && (
                    <>
                      <button
                        type="button"
                        onClick={() => handleInsertSql(m.extractedSql!)}
                        className="flex cursor-pointer items-center gap-1 rounded border px-1.5 py-0.5 text-[10px]"
                        style={{ borderColor: "var(--accent)", color: "var(--accent)" }}
                      >
                        <Code2 className="h-3 w-3" />
                        {t("ai.appendEditor")}
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          openQueryTab({
                            connectionId: connId || undefined,
                            database: database || undefined,
                            schema: hasSchemas ? schema || undefined : undefined,
                            initialSql: m.extractedSql!,
                          })
                        }
                        className="flex cursor-pointer items-center gap-1 rounded border px-1.5 py-0.5 text-[10px]"
                        style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                      >
                        <FilePlus2 className="h-3 w-3" />
                        {t("ai.openInNewTab")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleCopy(m.id, m.extractedSql!)}
                        className="flex cursor-pointer items-center gap-1 rounded border px-1.5 py-0.5 text-[10px]"
                        style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                      >
                        {copiedId === m.id ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                        {copiedId === m.id ? t("grid.copied") : t("ai.copySql")}
                      </button>
                    </>
                  )}
                  {m.includedTables && m.includedTables.length > 0 && (
                    <span className="text-[9px]" style={{ color: "var(--text-muted)" }}>
                      {t("ai.schemaTablesUsed", { count: m.includedTables.length })}
                    </span>
                  )}
                </div>
              ) : null}
            </div>
          ))
        )}
        <div ref={endRef} />
      </div>

      {/* Composer */}
      <div
        className="shrink-0 border-t p-2.5"
        style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
      >
        <div className="flex items-end gap-1.5">
          <textarea
            rows={2}
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void handleSend();
              }
            }}
            placeholder={t("ai.copilotPlaceholder")}
            className="min-w-0 flex-1 resize-none rounded-md border px-2.5 py-1.5 text-xs outline-none"
            style={selectStyle}
          />
          {running ? (
            <button
              type="button"
              onClick={() => {
                if (activeTaskId) void cancelTransfer(activeTaskId);
              }}
              className="flex h-9 w-9 shrink-0 cursor-pointer items-center justify-center rounded-md"
              style={{ backgroundColor: "rgba(239,68,68,0.16)", color: "var(--danger)" }}
              title={t("query.cancel")}
            >
              <Square className="h-3.5 w-3.5 fill-current" />
            </button>
          ) : (
            <button
              type="button"
              disabled={!input.trim()}
              onClick={() => void handleSend()}
              className="flex h-9 w-9 shrink-0 cursor-pointer items-center justify-center rounded-md disabled:opacity-40"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              title={t("ai.sendBtn")}
            >
              <Send className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
