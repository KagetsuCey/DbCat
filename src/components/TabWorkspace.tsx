import { useEffect, useMemo, useRef, useState } from "react";
import {
  Code2,
  Database,
  FileCode2,
  FolderOpen,
  Loader2,
  Lock,
  Play,
  Plus,
  RefreshCw,
  ShieldCheck,
  Square,
  Table2,
  X,
} from "lucide-react";
import { DataGrid } from "@/components/DataGrid";
import { SqlEditor } from "@/components/SqlEditor";
import { useI18n } from "@/i18n";
import { formatShortcut } from "@/lib/platform";
import {
  type QueryTab,
  type TableTab,
  type WorkbenchTab,
  dbCacheKey,
  tableCacheKey,
  useWorkbenchStore,
} from "@/store/workbench";

function WelcomeView() {
  const { t } = useI18n();
  const runtimeInfo = useWorkbenchStore((s) => s.runtimeInfo);
  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);

  const loadingText = t("welcome.loading");
  const cards = [
    {
      icon: FolderOpen,
      label: t("welcome.dataDirLabel"),
      value: runtimeInfo?.data_dir ?? loadingText,
      hint: runtimeInfo?.is_debug ? t("welcome.dataDirDebugHint") : t("welcome.dataDirReleaseHint"),
    },
    {
      icon: ShieldCheck,
      label: t("welcome.webviewLabel"),
      value: runtimeInfo?.webview_dir ?? loadingText,
      hint: t("welcome.webviewHint"),
    },
    {
      icon: Lock,
      label: t("welcome.vaultLabel"),
      value: runtimeInfo?.encryption_mode ?? "portable (ChaCha20-Poly1305)",
      hint: t("welcome.vaultHint"),
    },
    {
      icon: Database,
      label: t("welcome.driversLabel"),
      value: runtimeInfo?.supported_drivers.join(" / ") ?? "MySQL / MariaDB",
      hint: t("welcome.driversHint"),
    },
  ];

  const shortcuts = [
    { label: t("welcome.shortcutNewQuery"), combo: formatShortcut("Mod+T") },
    { label: t("welcome.shortcutToggleSidebar"), combo: formatShortcut("Mod+B") },
    { label: t("welcome.shortcutToggleOutput"), combo: formatShortcut("Mod+J") },
    { label: t("welcome.shortcutRunSql"), combo: formatShortcut("Mod+Enter") },
  ];

  return (
    <div className="flex h-full flex-col overflow-y-auto p-6">
      <div className="mx-auto w-full max-w-4xl">
        <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
          <div>
            <h1 className="text-2xl font-semibold tracking-tight">{t("welcome.title")}</h1>
            <p className="mt-1.5 text-sm" style={{ color: "var(--text-secondary)" }}>
              {t("welcome.subtitle")}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={openNewConnectionModal}
              className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-2 text-[13px] font-medium"
              style={{ backgroundColor: "var(--accent)", color: "#0b1220" }}
            >
              <Plus className="h-4 w-4" />
              {t("welcome.newConnection")}
            </button>
            <button
              type="button"
              onClick={() => openQueryTab()}
              className="flex cursor-pointer items-center gap-1.5 rounded border px-3.5 py-2 text-[13px] font-medium"
              style={{
                backgroundColor: "var(--accent-soft)",
                borderColor: "var(--accent)",
                color: "var(--accent)",
              }}
            >
              <Code2 className="h-4 w-4" />
              {t("welcome.openScratchQuery")}
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          {cards.map((card) => {
            const Icon = card.icon;
            return (
              <div
                key={card.label}
                className="rounded-lg border p-4"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                <div
                  className="flex items-center gap-2 text-[13px] font-medium"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <Icon className="h-4 w-4" style={{ color: "var(--accent)" }} />
                  <span>{card.label}</span>
                </div>
                <div
                  className="mt-2.5 truncate font-mono text-[13px] select-text"
                  title={card.value}
                  style={{ color: "var(--text-primary)" }}
                >
                  {card.value}
                </div>
                <div className="mt-1.5 text-xs" style={{ color: "var(--text-muted)" }}>
                  {card.hint}
                </div>
              </div>
            );
          })}
        </div>

        <div
          className="mt-5 rounded-lg border p-4"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
          }}
        >
          <h2
            className="mb-3 text-xs font-semibold uppercase tracking-wider"
            style={{ color: "var(--text-secondary)" }}
          >
            {t("welcome.shortcutsTitle")}
          </h2>
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {shortcuts.map((s) => (
              <div key={s.label} className="flex items-center justify-between text-[13px]">
                <span style={{ color: "var(--text-secondary)" }}>{s.label}</span>
                <kbd
                  className="rounded border px-2 py-0.5 font-mono text-xs"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    borderColor: "var(--border-strong)",
                    color: "var(--text-primary)",
                  }}
                >
                  {s.combo}
                </kbd>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

function QueryTabView({ tab }: { tab: QueryTab }) {
  const { t } = useI18n();
  const theme = useWorkbenchStore((s) => s.theme);
  const connections = useWorkbenchStore((s) => s.connections);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const objectsByDb = useWorkbenchStore((s) => s.objectsByDb);
  const columnsByTable = useWorkbenchStore((s) => s.columnsByTable);
  const updateQueryTab = useWorkbenchStore((s) => s.updateQueryTab);
  const runQueryInTab = useWorkbenchStore((s) => s.runQueryInTab);
  const cancelQueryInTab = useWorkbenchStore((s) => s.cancelQueryInTab);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);

  const [selection, setSelection] = useState("");
  const [editorRatio, setEditorRatio] = useState(0.46);
  const splitContainerRef = useRef<HTMLDivElement | null>(null);
  const cleanupSplitRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      cleanupSplitRef.current?.();
      cleanupSplitRef.current = null;
    };
  }, []);

  const selectedConn = connections.find((c) => c.id === tab.connectionId);
  const dbs = tab.connectionId ? (databasesByConn[tab.connectionId] ?? []) : [];

  // Build CodeMirror SQL completion schema from cached metadata
  const completionSchema = useMemo(() => {
    if (!tab.connectionId || !tab.database) return undefined;
    const objs = objectsByDb[dbCacheKey(tab.connectionId, tab.database)];
    if (!objs) return undefined;
    const map: Record<string, string[]> = {};
    for (const tbl of [...objs.tables, ...objs.views]) {
      const cols = columnsByTable[tableCacheKey(tab.connectionId, tab.database, tbl.name)];
      map[tbl.name] = cols ? cols.map((c) => c.name) : [];
    }
    return map;
  }, [tab.connectionId, tab.database, objectsByDb, columnsByTable]);

  const startSplitResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    cleanupSplitRef.current?.();
    const container = splitContainerRef.current;
    if (!container) return;

    const rect = container.getBoundingClientRect();
    const onMove = (e: MouseEvent) => {
      const next = (e.clientY - rect.top) / Math.max(1, rect.height);
      setEditorRatio(Math.max(0.2, Math.min(0.8, next)));
    };
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      cleanupSplitRef.current = null;
    };
    cleanupSplitRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
  };

  const results = tab.response?.results ?? [];
  const activeResult = results[tab.activeResultIndex];
  const showingMessages = tab.activeResultIndex === -1;

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Toolbar */}
      <div
        className="flex h-10 shrink-0 flex-wrap items-center gap-2 border-b px-3 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {tab.isRunning ? (
          <button
            type="button"
            onClick={() => {
              void cancelQueryInTab(tab.id);
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium"
            style={{ backgroundColor: "rgba(239, 68, 68, 0.16)", color: "var(--danger)" }}
          >
            <Square className="h-3.5 w-3.5 fill-current" />
            {t("query.cancel")}
          </button>
        ) : (
          <button
            type="button"
            onClick={() => {
              void runQueryInTab(tab.id);
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium"
            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {t("query.run", { shortcut: formatShortcut("Mod+Enter") })}
          </button>
        )}

        {!tab.isRunning && selection.trim().length > 0 && (
          <button
            type="button"
            onClick={() => {
              void runQueryInTab(tab.id, selection);
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs font-medium"
            style={{
              borderColor: "var(--accent)",
              color: "var(--accent)",
            }}
          >
            <Play className="h-3 w-3" />
            {t("query.runSelection")}
          </button>
        )}

        <span className="h-4 w-px" style={{ backgroundColor: "var(--border-strong)" }} />

        <select
          value={tab.connectionId ?? ""}
          onChange={(e) => {
            const nextId = e.target.value || undefined;
            const nextConn = connections.find((c) => c.id === nextId);
            updateQueryTab(tab.id, {
              connectionId: nextId,
              database: nextConn?.database_name ?? undefined,
            });
            if (nextId && !databasesByConn[nextId]) {
              void loadDatabases(nextId);
            }
          }}
          className="max-w-48 rounded border px-2 py-1 text-xs outline-none"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-strong)",
            color: "var(--text-primary)",
          }}
        >
          <option value="">{t("query.selectConnection")}</option>
          {connections.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
            </option>
          ))}
        </select>

        <select
          value={tab.database ?? ""}
          disabled={!tab.connectionId}
          onChange={(e) => updateQueryTab(tab.id, { database: e.target.value || undefined })}
          className="max-w-44 rounded border px-2 py-1 font-mono text-xs outline-none disabled:opacity-50"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-strong)",
            color: "var(--text-primary)",
          }}
        >
          <option value="">{t("query.selectDatabase")}</option>
          {tab.database && !dbs.includes(tab.database) && (
            <option value={tab.database}>{tab.database}</option>
          )}
          {dbs.map((db) => (
            <option key={db} value={db}>
              {db}
            </option>
          ))}
        </select>

        <div className="ml-auto flex items-center gap-1.5" style={{ color: "var(--text-muted)" }}>
          <span>{t("query.maxRows")}</span>
          <select
            value={tab.maxRows}
            onChange={(e) => updateQueryTab(tab.id, { maxRows: Number(e.target.value) })}
            className="rounded border px-2 py-1 font-mono text-xs outline-none"
            style={{
              backgroundColor: "var(--bg-canvas)",
              borderColor: "var(--border-strong)",
              color: "var(--text-primary)",
            }}
          >
            {[200, 500, 1000, 5000, 10000].map((lim) => (
              <option key={lim} value={lim}>
                {lim}
              </option>
            ))}
          </select>
        </div>
      </div>

      {/* Resizable Editor / Results split */}
      <div ref={splitContainerRef} className="flex min-h-0 flex-1 flex-col overflow-hidden">
        <div style={{ height: `${editorRatio * 100}%` }} className="min-h-0 shrink-0">
          <SqlEditor
            value={tab.sql}
            onChange={(next) => updateQueryTab(tab.id, { sql: next })}
            onRun={(selectedText) => {
              void runQueryInTab(tab.id, selectedText);
            }}
            theme={theme}
            dialect={selectedConn?.db_type === "mariadb" ? "mariadb" : "mysql"}
            schema={completionSchema}
            defaultSchema={tab.database}
            onSelectionChange={setSelection}
          />
        </div>

        <div
          role="separator"
          aria-orientation="horizontal"
          onMouseDown={startSplitResize}
          className="h-1 shrink-0 cursor-row-resize border-y transition-colors hover:bg-sky-400/50"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
          }}
        />

        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {tab.isRunning ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>{t("table.loading")}</span>
            </div>
          ) : tab.error ? (
            <div
              className="m-3 rounded border p-3 font-mono text-xs break-all select-text"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239, 68, 68, 0.1)",
                color: "var(--danger)",
              }}
            >
              {tab.error}
            </div>
          ) : !tab.response ? (
            <div className="flex h-full items-center justify-center text-xs" style={{ color: "var(--text-muted)" }}>
              {t("query.emptyHint")}
            </div>
          ) : (
            <>
              <div
                className="flex h-8 shrink-0 items-center gap-1 border-b px-2 text-xs"
                style={{
                  backgroundColor: "var(--bg-elevated)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                {results.map((r, idx) => (
                  <button
                    key={idx}
                    type="button"
                    onClick={() => updateQueryTab(tab.id, { activeResultIndex: idx })}
                    className="cursor-pointer rounded px-2.5 py-1 text-xs font-medium"
                    style={{
                      backgroundColor: tab.activeResultIndex === idx ? "var(--bg-canvas)" : "transparent",
                      color:
                        tab.activeResultIndex === idx
                          ? "var(--text-primary)"
                          : "var(--text-secondary)",
                    }}
                  >
                    {t("query.resultTab", { n: idx + 1 })} ({r.rows.length})
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => updateQueryTab(tab.id, { activeResultIndex: -1 })}
                  className="cursor-pointer rounded px-2.5 py-1 text-xs font-medium"
                  style={{
                    backgroundColor: showingMessages ? "var(--bg-canvas)" : "transparent",
                    color: showingMessages ? "var(--text-primary)" : "var(--text-secondary)",
                  }}
                >
                  {t("query.messagesTab")}
                </button>
              </div>

              <div className="min-h-0 flex-1 overflow-hidden">
                {showingMessages ? (
                  <div className="space-y-2 p-4 font-mono text-xs select-text">
                    <div style={{ color: "var(--success)" }}>
                      {t("query.executedSummary", {
                        count: tab.response.executed_statements,
                        ms: tab.response.total_duration_ms,
                      })}
                    </div>
                    {results.map((r, idx) => (
                      <div key={idx} style={{ color: "var(--text-secondary)" }}>
                        #{idx + 1}: {t("grid.rows", { count: r.rows.length })} ·{" "}
                        {t("query.affectedRows", { rows: r.affected_rows })} ·{" "}
                        {t("grid.duration", { ms: r.duration_ms })}
                        {r.last_insert_id ? ` · ${t("query.lastInsertId", { id: r.last_insert_id })}` : ""}
                      </div>
                    ))}
                  </div>
                ) : activeResult ? (
                  <DataGrid result={activeResult} />
                ) : null}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

function TableTabView({ tab }: { tab: TableTab }) {
  const { t } = useI18n();
  const connections = useWorkbenchStore((s) => s.connections);
  const loadTablePage = useWorkbenchStore((s) => s.loadTablePage);
  const openDdlTab = useWorkbenchStore((s) => s.openDdlTab);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);

  const conn = connections.find((c) => c.id === tab.connectionId);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div
        className="flex h-10 shrink-0 items-center justify-between gap-2 border-b px-3 text-xs"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <div className="flex min-w-0 items-center gap-1.5 font-mono">
          <Table2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
          <span className="truncate" style={{ color: "var(--text-secondary)" }}>
            {conn?.name ?? tab.connectionId} / {tab.database} /
          </span>
          <span className="truncate font-semibold" style={{ color: "var(--text-primary)" }}>
            {tab.table}
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            onClick={() => {
              void loadTablePage(tab.id);
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
            }}
          >
            <RefreshCw className={`h-3.5 w-3.5 ${tab.isLoading ? "animate-spin" : ""}`} />
            {t("table.refresh")}
          </button>
          <button
            type="button"
            onClick={() => {
              void openDdlTab(tab.connectionId, tab.database, tab.table);
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
            }}
          >
            <FileCode2 className="h-3.5 w-3.5" />
            {t("table.showDdl")}
          </button>
          <button
            type="button"
            onClick={() => {
              const escaped = tab.table.replaceAll("`", "``");
              openQueryTab({
                connectionId: tab.connectionId,
                database: tab.database,
                initialSql: `SELECT * FROM \`${escaped}\` LIMIT 100;\n`,
              });
            }}
            className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
            style={{
              borderColor: "var(--accent)",
              backgroundColor: "var(--accent-soft)",
              color: "var(--accent)",
            }}
          >
            <Code2 className="h-3.5 w-3.5" />
            {t("table.openSql")}
          </button>
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-hidden">
        {tab.isLoading && !tab.pageData ? (
          <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
            <Loader2 className="h-4 w-4 animate-spin" />
            <span>{t("table.loading")}</span>
          </div>
        ) : tab.error ? (
          <div
            className="m-3 rounded border p-3 font-mono text-xs break-all select-text"
            style={{
              borderColor: "var(--danger)",
              backgroundColor: "rgba(239, 68, 68, 0.1)",
              color: "var(--danger)",
            }}
          >
            {tab.error}
          </div>
        ) : tab.pageData ? (
          <DataGrid
            result={tab.pageData.result}
            pagination={{
              page: tab.pageData.page,
              pageSize: tab.pageData.page_size,
              hasMore: tab.pageData.has_more,
              totalRows: tab.pageData.total_rows,
              onPageChange: (nextPage) => {
                void loadTablePage(tab.id, nextPage, tab.pageSize);
              },
              onPageSizeChange: (nextSize) => {
                void loadTablePage(tab.id, 1, nextSize);
              },
            }}
          />
        ) : null}
      </div>
    </div>
  );
}

export function TabWorkspace() {
  const { t } = useI18n();
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const setActiveTab = useWorkbenchStore((s) => s.setActiveTab);
  const closeTab = useWorkbenchStore((s) => s.closeTab);

  const activeTab = tabs.find((tab) => tab.id === activeTabId) ?? tabs[0];

  const getTabTitle = (tab: WorkbenchTab) => {
    if (tab.type === "welcome") return t("tabs.welcome");
    if (tab.type === "table") return tab.table;
    return tab.titleOverride ?? t("tabs.queryTitle", { n: tab.queryIndex });
  };

  return (
    <section
      className="flex min-h-0 flex-1 flex-col"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      {/* Tab bar */}
      <div
        className="flex h-10 shrink-0 items-center overflow-x-auto border-b"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {tabs.map((tab) => {
          const isActive = tab.id === activeTab?.id;
          const title = getTabTitle(tab);
          return (
            <div
              key={tab.id}
              onClick={() => setActiveTab(tab.id)}
              className="group flex h-full cursor-pointer items-center gap-2 border-r px-3.5 text-[13px] transition-colors"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: isActive ? "var(--bg-canvas)" : "transparent",
                color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
                borderTop: isActive ? "2px solid var(--accent)" : "2px solid transparent",
              }}
            >
              {tab.type === "query" ? (
                <Code2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : tab.type === "table" ? (
                <Table2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : (
                <Database className="h-4 w-4 shrink-0" style={{ color: "var(--text-muted)" }} />
              )}
              <span className="whitespace-nowrap">{title}</span>
              <button
                type="button"
                aria-label={t("tabs.closeTab", { title })}
                onClick={(e) => {
                  e.stopPropagation();
                  closeTab(tab.id);
                }}
                className="ml-1 flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-60 transition-opacity hover:opacity-100"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          );
        })}
      </div>

      {/* Tab content */}
      <div className="min-h-0 flex-1 overflow-hidden">
        {activeTab?.type === "welcome" ? (
          <WelcomeView />
        ) : activeTab?.type === "query" ? (
          <QueryTabView key={activeTab.id} tab={activeTab} />
        ) : activeTab?.type === "table" ? (
          <TableTabView key={activeTab.id} tab={activeTab} />
        ) : null}
      </div>
    </section>
  );
}
