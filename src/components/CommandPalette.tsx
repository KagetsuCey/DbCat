import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeftRight,
  BookMarked,
  Bot,
  Database,
  Eye,
  FilePlus2,
  FolderInput,
  FolderOpen,
  GitCompareArrows,
  GitFork,
  HeartPulse,
  Languages,
  ListChecks,
  Lock,
  Moon,
  Plug,
  Plus,
  Repeat2,
  Save,
  Search,
  SearchCode,
  Shield,
  ShieldCheck,
  Table2,
  Users,
} from "lucide-react";
import { DbEngineIcon } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import { openSqlFileDialog, saveActiveQueryTab } from "@/lib/sqlFileActions";
import { useWorkbenchStore } from "@/store/workbench";

interface PaletteItem {
  id: string;
  category: string;
  label: string;
  hint?: string;
  icon: React.ReactNode;
  run: () => void;
}

export function CommandPalette() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.commandPaletteOpen);
  const close = useWorkbenchStore((s) => s.closeCommandPalette);
  const connections = useWorkbenchStore((s) => s.connections);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const objectsByDb = useWorkbenchStore((s) => s.objectsByDb);
  const snippets = useWorkbenchStore((s) => s.snippets);

  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openTableTab = useWorkbenchStore((s) => s.openTableTab);
  const openSnippetsModal = useWorkbenchStore((s) => s.openSnippetsModal);
  const openTaskProfilesModal = useWorkbenchStore((s) => s.openTaskProfilesModal);
  const openUsersModal = useWorkbenchStore((s) => s.openUsersModal);
  const openWorkspaceBundleModal = useWorkbenchStore((s) => s.openWorkspaceBundleModal);
  const openProcesslistModal = useWorkbenchStore((s) => s.openProcesslistModal);
  const openSchemaDiffTab = useWorkbenchStore((s) => s.openSchemaDiffTab);
  const openDataDiffTab = useWorkbenchStore((s) => s.openDataDiffTab);
  const openErDiagramTab = useWorkbenchStore((s) => s.openErDiagramTab);
  const openMonitorTab = useWorkbenchStore((s) => s.openMonitorTab);
  const openDbSearchModal = useWorkbenchStore((s) => s.openDbSearchModal);
  const openDataTransferModal = useWorkbenchStore((s) => s.openDataTransferModal);
  const openNcxModal = useWorkbenchStore((s) => s.openNcxModal);
  const openMcpModal = useWorkbenchStore((s) => s.openMcpModal);
  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);
  const toggleAiSidebar = useWorkbenchStore((s) => s.toggleAiSidebar);
  const openAiSettingsModal = useWorkbenchStore((s) => s.openAiSettingsModal);
  const openSecurityModal = useWorkbenchStore((s) => s.openSecurityModal);
  const lockVaultAction = useWorkbenchStore((s) => s.lockVaultAction);
  const vaultMode = useWorkbenchStore((s) => s.vaultStatus?.mode);
  const toggleTheme = useWorkbenchStore((s) => s.toggleTheme);
  const toggleLocale = useWorkbenchStore((s) => s.toggleLocale);
  const connectAction = useWorkbenchStore((s) => s.connectAction);

  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setActiveIndex(0);
    const timer = window.setTimeout(() => inputRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    itemRefs.current[activeIndex]?.scrollIntoView({ block: "nearest" });
  }, [open, activeIndex]);

  const items = useMemo<PaletteItem[]>(() => {
    const out: PaletteItem[] = [
      {
        id: "act-new-conn",
        category: t("palette.catActions"),
        label: t("palette.actionNewConn"),
        icon: <Plus className="h-3.5 w-3.5" />,
        run: () => openNewConnectionModal(),
      },
      {
        id: "act-new-query",
        category: t("palette.catActions"),
        label: t("palette.actionNewQuery"),
        icon: <FilePlus2 className="h-3.5 w-3.5" />,
        run: () => openQueryTab(),
      },
      {
        id: "act-open-sql-file",
        category: t("palette.catActions"),
        label: t("palette.actionOpenSqlFile"),
        icon: <FolderOpen className="h-3.5 w-3.5" />,
        run: () => {
          void openSqlFileDialog();
        },
      },
      {
        id: "act-save-sql-file",
        category: t("palette.catActions"),
        label: t("palette.actionSaveSqlFile"),
        icon: <Save className="h-3.5 w-3.5" />,
        run: () => {
          void saveActiveQueryTab();
        },
      },
      {
        id: "act-db-search",
        category: t("palette.catActions"),
        label: t("palette.actionDbSearch"),
        icon: <SearchCode className="h-3.5 w-3.5" />,
        run: () => openDbSearchModal(),
      },
      {
        id: "act-data-transfer",
        category: t("palette.catActions"),
        label: t("palette.actionDataTransfer"),
        icon: <ArrowLeftRight className="h-3.5 w-3.5" />,
        run: () => openDataTransferModal(),
      },
      {
        id: "act-snippets",
        category: t("palette.catActions"),
        label: t("palette.actionSnippets"),
        icon: <BookMarked className="h-3.5 w-3.5" />,
        run: () => openSnippetsModal(null),
      },
      {
        id: "act-task-profiles",
        category: t("palette.catActions"),
        label: t("palette.actionTaskProfiles"),
        icon: <ListChecks className="h-3.5 w-3.5" />,
        run: () => openTaskProfilesModal(),
      },
      {
        id: "act-workspace-bundle",
        category: t("palette.catActions"),
        label: t("palette.actionWorkspaceBundle"),
        icon: <ShieldCheck className="h-3.5 w-3.5" />,
        run: () => openWorkspaceBundleModal(),
      },
      ...connections
        .filter(
          (c) =>
            Boolean(databasesByConn[c.id]) &&
            (c.db_type === "mysql" ||
              c.db_type === "mariadb" ||
              c.db_type === "postgres" ||
              c.db_type === "mssql"),
        )
        .map((c) => ({
          id: `act-users-${c.id}`,
          category: t("palette.catActions"),
          label: `${t("palette.actionUsers")}: ${c.name}`,
          icon: <Users className="h-3.5 w-3.5" />,
          run: () => openUsersModal(c.id),
        })),
      {
        id: "act-processlist",
        category: t("palette.catActions"),
        label: t("palette.actionProcesslist"),
        icon: <Activity className="h-3.5 w-3.5" />,
        run: () => openProcesslistModal(),
      },
      {
        id: "act-server-monitor",
        category: t("palette.catActions"),
        label: t("palette.actionServerMonitor"),
        icon: <HeartPulse className="h-3.5 w-3.5" />,
        run: () => openMonitorTab(),
      },
      {
        id: "act-schema-diff",
        category: t("palette.catActions"),
        label: t("palette.actionSchemaDiff"),
        icon: <GitCompareArrows className="h-3.5 w-3.5" />,
        run: () => openSchemaDiffTab(),
      },
      {
        id: "act-data-diff",
        category: t("palette.catActions"),
        label: t("palette.actionDataDiff"),
        icon: <Repeat2 className="h-3.5 w-3.5" />,
        run: () => openDataDiffTab(),
      },
      {
        id: "act-er-diagram",
        category: t("palette.catActions"),
        label: t("palette.actionErDiagram"),
        icon: <GitFork className="h-3.5 w-3.5" />,
        run: () => {
          const cid = Object.keys(databasesByConn).find((id) => {
            const dt = connections.find((c) => c.id === id)?.db_type;
            return (
              dt !== "redis" &&
              dt !== "clickhouse" &&
              dt !== "mongodb" &&
              (databasesByConn[id]?.length ?? 0) > 0
            );
          });
          if (!cid) return;
          const c = connections.find((x) => x.id === cid);
          const db = databasesByConn[cid]?.[0];
          if (db) {
            openErDiagramTab(
              cid,
              db,
              c?.db_type === "postgres" ? "public" : c?.db_type === "mssql" ? "dbo" : undefined,
            );
          }
        },
      },
      {
        id: "act-ncx",
        category: t("palette.catActions"),
        label: t("palette.actionImportNcx"),
        icon: <FolderInput className="h-3.5 w-3.5" />,
        run: () => openNcxModal(),
      },
      {
        id: "act-ai-copilot-sidebar",
        category: t("palette.catActions"),
        label: t("palette.actionAiCopilotSidebar"),
        icon: <Bot className="h-3.5 w-3.5" />,
        run: () => toggleAiSidebar(),
      },
      {
        id: "act-ai-assistant",
        category: t("palette.catActions"),
        label: t("palette.actionAiAssistant"),
        icon: <Bot className="h-3.5 w-3.5" />,
        run: () => openAiAssistantModal({ task: "generate_sql" }),
      },
      {
        id: "act-ai-settings",
        category: t("palette.catActions"),
        label: t("palette.actionAiSettings"),
        icon: <Bot className="h-3.5 w-3.5" />,
        run: () => openAiSettingsModal(),
      },
      {
        id: "act-mcp",
        category: t("palette.catActions"),
        label: t("palette.actionMcpServer"),
        icon: <Plug className="h-3.5 w-3.5" />,
        run: () => openMcpModal(),
      },
      {
        id: "act-security",
        category: t("palette.catActions"),
        label: t("palette.actionSecurity"),
        icon: <Shield className="h-3.5 w-3.5" />,
        run: () => openSecurityModal(),
      },
      ...(vaultMode === "master_password"
        ? [
            {
              id: "act-lock-vault",
              category: t("palette.catActions"),
              label: t("palette.actionLockVault"),
              icon: <Lock className="h-3.5 w-3.5" />,
              run: () => {
                void lockVaultAction();
              },
            },
          ]
        : []),
      {
        id: "act-theme",
        category: t("palette.catActions"),
        label: t("palette.actionToggleTheme"),
        icon: <Moon className="h-3.5 w-3.5" />,
        run: () => {
          void toggleTheme();
        },
      },
      {
        id: "act-locale",
        category: t("palette.catActions"),
        label: t("palette.actionToggleLocale"),
        icon: <Languages className="h-3.5 w-3.5" />,
        run: () => {
          void toggleLocale();
        },
      },
    ];

    const connMap = new Map(connections.map((c) => [c.id, c]));

    for (const c of connections) {
      out.push({
        id: `conn-${c.id}`,
        category: t("palette.catConnections"),
        label: c.name,
        hint: `${c.db_type.toUpperCase()} · ${c.host}:${c.port}`,
        icon: <DbEngineIcon dbType={c.db_type} size={15} />,
        run: () => {
          void connectAction(c.id);
        },
      });
    }

    for (const [connId, dbs] of Object.entries(databasesByConn)) {
      const conn = connMap.get(connId);
      const cName = conn?.name ?? connId;
      for (const db of dbs) {
        out.push({
          id: `db-${connId}-${db}`,
          category: t("palette.catDatabases"),
          label: db,
          hint: cName,
          icon: <Database className="h-3.5 w-3.5" />,
          run: () => {
            if (conn?.db_type === "redis") {
              const idx = Number.parseInt(db.replace(/^db/i, ""), 10);
              useWorkbenchStore.getState().openRedisTab(connId, Number.isNaN(idx) ? 0 : idx, "browser");
            } else if (conn?.db_type === "mongodb") {
              useWorkbenchStore.getState().openMongoTab(connId, db, undefined, "console");
            } else {
              openQueryTab({ connectionId: connId, database: db });
            }
          },
        });
      }
    }

    for (const [cacheKey, objs] of Object.entries(objectsByDb)) {
      const parts = cacheKey.split("::");
      if (parts.length < 2) continue;
      const connId = parts[0];
      const db = parts[1];
      const schema = parts.length >= 3 ? parts.slice(2).join("::") : undefined;
      const cName = connMap.get(connId)?.name ?? connId;
      const scopeLabel = schema ? `${db}.${schema}` : db;
      for (const tbl of objs.tables) {
        out.push({
          id: `tbl-${cacheKey}-${tbl.name}`,
          category: t("palette.catTables"),
          label: tbl.name,
          hint: `${cName} / ${scopeLabel}`,
          icon: <Table2 className="h-3.5 w-3.5" />,
          run: () => {
            void openTableTab(connId, db, tbl.name, schema);
          },
        });
      }
      for (const v of objs.views) {
        out.push({
          id: `view-${cacheKey}-${v.name}`,
          category: t("palette.catTables"),
          label: v.name,
          hint: `${cName} / ${scopeLabel} (VIEW)`,
          icon: <Eye className="h-3.5 w-3.5" />,
          run: () => {
            void openTableTab(connId, db, v.name, schema);
          },
        });
      }
    }

    for (const s of snippets) {
      out.push({
        id: `snip-${s.id}`,
        category: t("palette.catSnippets"),
        label: s.title,
        hint: s.tags || s.sql_text.slice(0, 48).replaceAll(/\s+/g, " "),
        icon: <BookMarked className="h-3.5 w-3.5" />,
        run: () => openQueryTab({ initialSql: s.sql_text, titleOverride: s.title }),
      });
    }

    return out;
  }, [
    t,
    connections,
    databasesByConn,
    objectsByDb,
    snippets,
    openNewConnectionModal,
    openQueryTab,
    openTableTab,
    openSnippetsModal,
    openProcesslistModal,
    openSchemaDiffTab,
    openDataDiffTab,
    openErDiagramTab,
    openNcxModal,
    openMcpModal,
    openAiAssistantModal,
    openAiSettingsModal,
    openSecurityModal,
    toggleTheme,
    toggleLocale,
    connectAction,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items.slice(0, 40);
    return items
      .filter(
        (it) =>
          it.label.toLowerCase().includes(q) ||
          (it.hint?.toLowerCase().includes(q) ?? false) ||
          it.category.toLowerCase().includes(q),
      )
      .slice(0, 40);
  }, [items, query]);

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  if (!open) return null;

  const execute = (item: PaletteItem | undefined) => {
    if (!item) return;
    close();
    item.run();
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-start justify-center px-4 pt-[12vh]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex w-full max-w-xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center gap-2.5 border-b px-4 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <Search className="h-4 w-4 shrink-0 opacity-60" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                close();
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                setActiveIndex((i) =>
                  filtered.length === 0 ? 0 : Math.min(filtered.length - 1, i + 1),
                );
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActiveIndex((i) => Math.max(0, i - 1));
              } else if (e.key === "Enter") {
                e.preventDefault();
                execute(filtered[activeIndex]);
              }
            }}
            placeholder={t("palette.placeholder")}
            className="w-full bg-transparent text-sm outline-none select-text"
            style={{ color: "var(--text-primary)" }}
          />
          <kbd
            className="rounded border px-1.5 py-0.5 font-mono text-[10px]"
            style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
          >
            ESC
          </kbd>
        </div>

        <div className="max-h-96 overflow-y-auto p-1.5 text-xs">
          {filtered.length === 0 ? (
            <div className="py-8 text-center" style={{ color: "var(--text-muted)" }}>
              {t("palette.empty")}
            </div>
          ) : (
            <ul>
              {filtered.map((item, idx) => (
                <li key={item.id}>
                  <button
                    ref={(el) => {
                      itemRefs.current[idx] = el;
                    }}
                    type="button"
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={() => execute(item)}
                    className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-3 py-2 text-left transition-colors"
                    style={{
                      backgroundColor: idx === activeIndex ? "var(--accent-soft)" : "transparent",
                    }}
                  >
                    <span
                      className="shrink-0"
                      style={{ color: idx === activeIndex ? "var(--accent)" : "var(--text-secondary)" }}
                    >
                      {item.icon}
                    </span>
                    <span className="truncate font-medium">{item.label}</span>
                    {item.hint && (
                      <span
                        className="truncate font-mono text-[11px]"
                        style={{ color: "var(--text-muted)" }}
                      >
                        {item.hint}
                      </span>
                    )}
                    <span
                      className="ml-auto shrink-0 rounded px-1.5 py-0.5 text-[10px]"
                      style={{
                        backgroundColor: "var(--bg-elevated)",
                        color: "var(--text-secondary)",
                      }}
                    >
                      {item.category}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </div>
  );
}
