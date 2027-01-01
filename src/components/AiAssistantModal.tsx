import { useEffect, useRef, useState } from "react";
import {
  Bot,
  Check,
  Code2,
  Copy,
  Loader2,
  Play,
  Settings,
  ShieldCheck,
  Square,
  X,
} from "lucide-react";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type AiTaskKind,
  cancelTransfer,
  formatIpcError,
  onAiStream,
  runAiAssist,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

const TASKS: { id: AiTaskKind; key: string }[] = [
  { id: "generate_sql", key: "ai.taskGenerateSql" },
  { id: "explain_or_rewrite", key: "ai.taskExplainRewrite" },
  { id: "fix_sql_error", key: "ai.taskFixError" },
  { id: "analyze_explain", key: "ai.taskAnalyzeExplain" },
  { id: "review_migration", key: "ai.taskReviewMigration" },
  { id: "generate_redis_cmd", key: "ai.taskRedisCmd" },
  { id: "generate_mongo_query", key: "ai.taskMongoQuery" },
];

export function AiAssistantModal() {
  const { locale, t } = useI18n();
  const ctx = useWorkbenchStore((s) => s.aiAssistantModal);
  const close = useWorkbenchStore((s) => s.closeAiAssistantModal);
  const aiProfiles = useWorkbenchStore((s) => s.aiProfiles);
  const refreshAiProfiles = useWorkbenchStore((s) => s.refreshAiProfiles);
  const openAiSettingsModal = useWorkbenchStore((s) => s.openAiSettingsModal);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const updateQueryTab = useWorkbenchStore((s) => s.updateQueryTab);

  const [profileId, setProfileId] = useState("");
  const [task, setTask] = useState<AiTaskKind>("generate_sql");
  const [prompt, setPrompt] = useState("");
  const [running, setRunning] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState<string | null>(null);
  const [output, setOutput] = useState("");
  const [extractedSql, setExtractedSql] = useState<string | null>(null);
  const [includedTables, setIncludedTables] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const outRef = useRef<HTMLDivElement | null>(null);
  const activeTaskIdRef = useRef<string | null>(null);

  useEffect(() => {
    activeTaskIdRef.current = activeTaskId;
  }, [activeTaskId]);

  useEffect(() => {
    return () => {
      if (activeTaskIdRef.current) {
        void cancelTransfer(activeTaskIdRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!ctx) return;
    void refreshAiProfiles();
    setTask(ctx.task);
    setPrompt(ctx.defaultPrompt ?? "");
    setOutput("");
    setExtractedSql(null);
    setIncludedTables([]);
    setError(null);
  }, [ctx, refreshAiProfiles]);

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

  useEffect(() => {
    outRef.current?.scrollIntoView({ block: "end" });
  }, [output]);

  useEffect(() => {
    if (!ctx) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !running) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ctx, running, close]);

  if (!ctx) return null;

  const handleRun = async () => {
    if (aiProfiles.length === 0) {
      openAiSettingsModal();
      return;
    }
    const tid = `ai-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    setActiveTaskId(tid);
    setRunning(true);
    setError(null);
    setOutput("");
    setExtractedSql(null);
    setIncludedTables([]);
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await onAiStream((chunk) => {
        if (chunk.task_id !== tid) return;
        if (chunk.delta) {
          setOutput((prev) => prev + chunk.delta);
        }
        if (chunk.error) {
          setError(chunk.error);
        }
      });
      const res = await runAiAssist(
        {
          profile_id: profileId || null,
          task,
          prompt,
          locale,
          connection_id: ctx.connectionId ?? null,
          database: ctx.database ?? null,
          schema: ctx.schema ?? null,
          db_type: ctx.dbType ?? null,
          sql: ctx.sql ?? null,
          error_message: ctx.errorMessage ?? null,
          explain_text: ctx.explainText ?? null,
        },
        tid,
      );
      setOutput(res.full_text);
      setExtractedSql(res.extracted_sql);
      setIncludedTables(res.included_tables);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      if (unlisten) unlisten();
      setRunning(false);
      setActiveTaskId(null);
    }
  };

  const handleCopySql = async () => {
    if (!extractedSql) return;
    const ok = await copyTextSafe(extractedSql);
    if (!ok) return;
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !running) close();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[88vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Bot className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("ai.assistantTitle")}</h2>
            <span
              className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px]"
              style={{ backgroundColor: "rgba(34,197,94,0.14)", color: "var(--success)" }}
            >
              <ShieldCheck className="h-3 w-3" />
              {t("ai.privacyBadge")}
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={openAiSettingsModal}
              title={t("topBar.aiSettings")}
              className="flex h-7 w-7 cursor-pointer items-center justify-center rounded border hover:bg-white/5"
              style={{ borderColor: "var(--border-subtle)" }}
            >
              <Settings className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              disabled={running}
              onClick={close}
              className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100 disabled:opacity-30"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="flex-1 space-y-3 overflow-y-auto p-4 text-xs">
          {/* Controls */}
          <div className="flex flex-wrap items-center gap-2">
            <select
              value={task}
              onChange={(e) => setTask(e.target.value as AiTaskKind)}
              className="rounded border px-2 py-1.5 outline-none"
              style={inputStyle}
            >
              {TASKS.map((tk) => (
                <option key={tk.id} value={tk.id}>
                  {t(tk.key as Parameters<typeof t>[0])}
                </option>
              ))}
            </select>

            <select
              value={profileId}
              onChange={(e) => setProfileId(e.target.value)}
              className="min-w-44 flex-1 rounded border px-2 py-1.5 outline-none"
              style={inputStyle}
            >
              {aiProfiles.length === 0 ? (
                <option value="">{t("ai.noProfiles")}</option>
              ) : (
                aiProfiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name} · {p.model}
                  </option>
                ))
              )}
            </select>

            {ctx.database && (
              <span
                className="rounded border px-2 py-1 font-mono text-[11px]"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
              >
                {ctx.schema ? `${ctx.database}.${ctx.schema}` : ctx.database}
              </span>
            )}
          </div>

          <textarea
            rows={3}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            placeholder={t("ai.promptPlaceholder")}
            className="w-full rounded-lg border p-2.5 text-xs outline-none"
            style={inputStyle}
            onKeyDown={(e) => {
              if ((e.ctrlKey || e.metaKey) && e.key === "Enter" && !running) {
                e.preventDefault();
                void handleRun();
              }
            }}
          />

          <div className="flex items-center justify-between">
            <span className="text-[11px]" style={{ color: "var(--text-muted)" }}>
              {includedTables.length > 0
                ? t("ai.contextTables", { count: includedTables.length, list: includedTables.slice(0, 6).join(", ") })
                : t("ai.privacyHint")}
            </span>
            <div className="flex items-center gap-2">
              {running && activeTaskId && (
                <button
                  type="button"
                  onClick={() => {
                    void cancelTransfer(activeTaskId);
                  }}
                  className="flex cursor-pointer items-center gap-1 rounded border px-3 py-1.5"
                  style={{ borderColor: "var(--danger)", color: "var(--danger)" }}
                >
                  <Square className="h-3 w-3" />
                  {t("ai.stopBtn")}
                </button>
              )}
              <button
                type="button"
                disabled={running}
                onClick={() => {
                  void handleRun();
                }}
                className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 font-medium disabled:opacity-45"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {running ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                {aiProfiles.length === 0 ? t("ai.configureFirst") : t("ai.runBtn")}
              </button>
            </div>
          </div>

          {error && (
            <div
              className="rounded border px-3 py-2 break-all"
              style={{ borderColor: "var(--danger)", backgroundColor: "rgba(239,68,68,0.1)", color: "var(--danger)" }}
            >
              {error}
            </div>
          )}

          {output && (
            <div
              className="max-h-72 overflow-y-auto rounded-lg border p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words select-text"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}
            >
              {output}
              <div ref={outRef} />
            </div>
          )}

          {extractedSql && (
            <div
              className="space-y-2 rounded-lg border p-3"
              style={{ borderColor: "var(--accent)", backgroundColor: "var(--accent-soft)" }}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11px] font-semibold" style={{ color: "var(--accent)" }}>
                  {t("ai.extractedSqlTitle")}
                </span>
                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      void handleCopySql();
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px]"
                    style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                  >
                    {copied ? <Check className="h-3 w-3 text-emerald-400" /> : <Copy className="h-3 w-3" />}
                    {copied ? t("ai.copied") : t("ai.copySql")}
                  </button>
                  {ctx.queryTabId && (
                    <>
                      <button
                        type="button"
                        onClick={() => {
                          updateQueryTab(ctx.queryTabId!, { sql: extractedSql });
                          close();
                        }}
                        className="cursor-pointer rounded border px-2 py-1 text-[11px]"
                        style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                      >
                        {t("ai.replaceEditor")}
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          const tab = useWorkbenchStore
                            .getState()
                            .tabs.find((x) => x.id === ctx.queryTabId);
                          const prev = tab && tab.type === "query" ? tab.sql.trimEnd() : "";
                          updateQueryTab(ctx.queryTabId!, {
                            sql: prev ? `${prev}\n\n${extractedSql}` : extractedSql,
                          });
                          close();
                        }}
                        className="cursor-pointer rounded border px-2 py-1 text-[11px]"
                        style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-surface)" }}
                      >
                        {t("ai.appendEditor")}
                      </button>
                    </>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      openQueryTab({
                        connectionId: ctx.connectionId,
                        database: ctx.database,
                        schema: ctx.schema,
                        initialSql: extractedSql,
                      });
                      close();
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded px-2.5 py-1 text-[11px] font-medium"
                    style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                  >
                    <Code2 className="h-3 w-3" />
                    {t("ai.openNewQuery")}
                  </button>
                </div>
              </div>
              <pre className="max-h-40 overflow-auto font-mono text-[11px] whitespace-pre-wrap select-text">
                {extractedSql}
              </pre>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
