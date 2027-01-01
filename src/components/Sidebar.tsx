import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeftRight,
  Bot,
  ChevronDown,
  ChevronRight,
  Columns3,
  Copy,
  Database,
  Download,
  Eye,
  FileCode2,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  GitCompareArrows,
  GitFork,
  Hash,
  HeartPulse,
  KeyRound,
  Layers,
  Loader2,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Repeat2,
  Search,
  ShieldCheck,
  Sparkles,
  Table2,
  Terminal,
  Trash2,
  Unplug,
  Upload,
  Users,
  X,
} from "lucide-react";
import { ActionDialog, ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { DbCatLogo } from "@/components/DbCatLogo";
import { DbEngineIcon, DbEnginePill } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import { formatIpcError, mongoCreateCollection, redisFlushDb } from "@/lib/ipc";
import { dbCacheKey, tableCacheKey, useWorkbenchStore } from "@/store/workbench";

type PendingDialog =
  | { kind: "create_group" }
  | { kind: "rename_group"; groupId: string; name: string }
  | { kind: "delete_group"; groupId: string; name: string }
  | { kind: "move_conn_group"; connId: string; connName: string; currentGroupId: string | null }
  | { kind: "delete_conn"; connId: string; name: string }
  | { kind: "create_db"; connId: string; dbType: string }
  | { kind: "drop_db"; connId: string; db: string }
  | { kind: "create_schema"; connId: string; db: string }
  | { kind: "drop_schema"; connId: string; db: string; schema: string }
  | { kind: "mongo_create_coll"; connId: string; db: string }
  | { kind: "redis_flush"; connId: string; db: number }
  | { kind: "rename"; connId: string; db: string; schema?: string; table: string }
  | { kind: "duplicate"; connId: string; db: string; schema?: string; table: string }
  | { kind: "truncate"; connId: string; db: string; schema?: string; table: string }
  | { kind: "drop_table"; connId: string; db: string; schema?: string; table: string }
  | { kind: "drop_view"; connId: string; db: string; schema?: string; table: string };

const PROTECTED_MYSQL_DBS = new Set(["information_schema", "performance_schema", "mysql", "sys"]);
const PROTECTED_PG_DBS = new Set(["postgres", "template0", "template1"]);
const PROTECTED_CH_DBS = new Set(["system", "information_schema", "default"]);
const PROTECTED_MSSQL_DBS = new Set(["master", "tempdb", "model", "msdb"]);
const PROTECTED_MONGO_DBS = new Set(["admin", "local", "config"]);

function isProtectedDb(dbType: string, db: string): boolean {
  const lower = db.trim().toLowerCase();
  if (dbType === "postgres") return PROTECTED_PG_DBS.has(lower);
  if (dbType === "mysql" || dbType === "mariadb") return PROTECTED_MYSQL_DBS.has(lower);
  if (dbType === "clickhouse") return PROTECTED_CH_DBS.has(lower);
  if (dbType === "mssql") return PROTECTED_MSSQL_DBS.has(lower);
  if (dbType === "mongodb") return PROTECTED_MONGO_DBS.has(lower);
  return true;
}

function isProtectedPgSchema(schema: string): boolean {
  const lower = schema.trim().toLowerCase();
  return lower === "public" || lower === "information_schema" || lower.startsWith("pg_");
}

function isProtectedMssqlSchema(schema: string): boolean {
  const lower = schema.trim().toLowerCase();
  return (
    lower === "dbo" ||
    lower === "guest" ||
    lower === "sys" ||
    lower === "information_schema" ||
    lower.startsWith("db_")
  );
}

function quoteIdent(dbType: string, ident: string): string {
  if (dbType === "mssql") {
    return `[${ident.replaceAll("]", "]]")}]`;
  }
  if (dbType === "postgres" || dbType === "sqlite") {
    return `"${ident.replaceAll('"', '""')}"`;
  }
  return `\`${ident.replaceAll("`", "``")}\``;
}

function qualifiedTableName(dbType: string, db: string, table: string, schema?: string): string {
  if (dbType === "postgres") {
    return `${quoteIdent(dbType, schema ?? "public")}.${quoteIdent(dbType, table)}`;
  }
  if (dbType === "mssql") {
    return `${quoteIdent(dbType, schema ?? "dbo")}.${quoteIdent(dbType, table)}`;
  }
  if (dbType === "sqlite") {
    return quoteIdent(dbType, table);
  }
  return `${quoteIdent(dbType, db)}.${quoteIdent(dbType, table)}`;
}

function buildSelectTopSql(dbType: string, table: string, schema?: string): string {
  if (dbType === "mssql") {
    return `SELECT TOP 100 * FROM ${quoteIdent(dbType, schema ?? "dbo")}.${quoteIdent(dbType, table)};\n`;
  }
  if (dbType === "postgres") {
    return `SELECT * FROM ${quoteIdent(dbType, schema ?? "public")}.${quoteIdent(dbType, table)} LIMIT 100;\n`;
  }
  return `SELECT * FROM ${quoteIdent(dbType, table)} LIMIT 100;\n`;
}

function buildSelectCountSql(dbType: string, table: string, schema?: string): string {
  if (dbType === "mssql") {
    return `SELECT COUNT_BIG(*) AS total_rows FROM ${quoteIdent(dbType, schema ?? "dbo")}.${quoteIdent(dbType, table)};\n`;
  }
  if (dbType === "postgres") {
    return `SELECT COUNT(*) AS total_rows FROM ${quoteIdent(dbType, schema ?? "public")}.${quoteIdent(dbType, table)};\n`;
  }
  return `SELECT COUNT(*) AS total_rows FROM ${quoteIdent(dbType, table)};\n`;
}

function buildDistinctSql(dbType: string, table: string, column: string, schema?: string): string {
  const c = quoteIdent(dbType, column);
  if (dbType === "mssql") {
    const t = `${quoteIdent(dbType, schema ?? "dbo")}.${quoteIdent(dbType, table)}`;
    return `SELECT TOP 100 ${c}, COUNT(*) AS cnt FROM ${t} GROUP BY ${c} ORDER BY cnt DESC;\n`;
  }
  const t =
    dbType === "postgres"
      ? `${quoteIdent(dbType, schema ?? "public")}.${quoteIdent(dbType, table)}`
      : quoteIdent(dbType, table);
  return `SELECT ${c}, COUNT(*) AS cnt FROM ${t} GROUP BY ${c} ORDER BY cnt DESC LIMIT 100;\n`;
}

export function Sidebar() {
  const { t } = useI18n();
  const sidebarWidth = useWorkbenchStore((s) => s.sidebarWidth);
  const setSidebarWidth = useWorkbenchStore((s) => s.setSidebarWidth);
  const connections = useWorkbenchStore((s) => s.connections);
  const connectionGroups = useWorkbenchStore((s) => s.connectionGroups);
  const collapsedGroupIds = useWorkbenchStore((s) => s.collapsedGroupIds);
  const toggleGroupCollapsed = useWorkbenchStore((s) => s.toggleGroupCollapsed);
  const saveConnectionGroupAction = useWorkbenchStore((s) => s.saveConnectionGroupAction);
  const deleteConnectionGroupAction = useWorkbenchStore((s) => s.deleteConnectionGroupAction);
  const moveConnectionToGroupAction = useWorkbenchStore((s) => s.moveConnectionToGroupAction);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const redisDbsByConn = useWorkbenchStore((s) => s.redisDbsByConn);
  const schemasByDb = useWorkbenchStore((s) => s.schemasByDb);
  const objectsByDb = useWorkbenchStore((s) => s.objectsByDb);
  const columnsByTable = useWorkbenchStore((s) => s.columnsByTable);
  const indexesByTable = useWorkbenchStore((s) => s.indexesByTable);

  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openEditConnectionModal = useWorkbenchStore((s) => s.openEditConnectionModal);
  const deleteConnectionAction = useWorkbenchStore((s) => s.deleteConnectionAction);
  const connectAction = useWorkbenchStore((s) => s.connectAction);
  const disconnectAction = useWorkbenchStore((s) => s.disconnectAction);
  const loadDatabases = useWorkbenchStore((s) => s.loadDatabases);
  const loadRedisDatabases = useWorkbenchStore((s) => s.loadRedisDatabases);
  const loadSchemas = useWorkbenchStore((s) => s.loadSchemas);
  const loadDatabaseObjects = useWorkbenchStore((s) => s.loadDatabaseObjects);
  const loadTableSchema = useWorkbenchStore((s) => s.loadTableSchema);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openRedisTab = useWorkbenchStore((s) => s.openRedisTab);
  const openSchemaDiffTab = useWorkbenchStore((s) => s.openSchemaDiffTab);
  const openDataDiffTab = useWorkbenchStore((s) => s.openDataDiffTab);
  const openErDiagramTab = useWorkbenchStore((s) => s.openErDiagramTab);
  const openMockDataModal = useWorkbenchStore((s) => s.openMockDataModal);
  const openDbSearchModal = useWorkbenchStore((s) => s.openDbSearchModal);
  const openDataTransferModal = useWorkbenchStore((s) => s.openDataTransferModal);
  const openTableTab = useWorkbenchStore((s) => s.openTableTab);
  const openDdlTab = useWorkbenchStore((s) => s.openDdlTab);
  const openObjectDefinitionTab = useWorkbenchStore((s) => s.openObjectDefinitionTab);
  const openMongoTab = useWorkbenchStore((s) => s.openMongoTab);
  const openCreateTableTab = useWorkbenchStore((s) => s.openCreateTableTab);
  const openDesignTableTab = useWorkbenchStore((s) => s.openDesignTableTab);
  const openExportModal = useWorkbenchStore((s) => s.openExportModal);
  const openImportModal = useWorkbenchStore((s) => s.openImportModal);
  const openNcxModal = useWorkbenchStore((s) => s.openNcxModal);
  const openProcesslistModal = useWorkbenchStore((s) => s.openProcesslistModal);
  const openMonitorTab = useWorkbenchStore((s) => s.openMonitorTab);
  const openUsersModal = useWorkbenchStore((s) => s.openUsersModal);
  const openWorkspaceBundleModal = useWorkbenchStore((s) => s.openWorkspaceBundleModal);
  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);
  const createDatabaseAction = useWorkbenchStore((s) => s.createDatabaseAction);
  const dropDatabaseAction = useWorkbenchStore((s) => s.dropDatabaseAction);
  const createSchemaAction = useWorkbenchStore((s) => s.createSchemaAction);
  const dropSchemaAction = useWorkbenchStore((s) => s.dropSchemaAction);
  const pushToast = useWorkbenchStore((s) => s.pushToast);
  const runTableMaintenanceAction = useWorkbenchStore((s) => s.runTableMaintenanceAction);

  const copyWithToast = (text: string) => {
    void navigator.clipboard
      .writeText(text)
      .then(() => {
        const preview = text.length > 42 ? `${text.slice(0, 42)}…` : text;
        pushToast("info", t("toast.copied", { text: preview }), 2200);
      })
      .catch(() => {});
  };

  const [filter, setFilter] = useState("");
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [loadingNodes, setLoadingNodes] = useState<Record<string, boolean>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );
  const [pendingDialog, setPendingDialog] = useState<PendingDialog | null>(null);
  const cleanupResizeRef = useRef<(() => void) | null>(null);
  const viewClickTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
      if (viewClickTimerRef.current) {
        clearTimeout(viewClickTimerRef.current);
        viewClickTimerRef.current = null;
      }
    };
  }, []);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return connections;
    return connections.filter((c) => {
      const grpName = c.group_id
        ? (connectionGroups.find((g) => g.id === c.group_id)?.name.toLowerCase() ?? "")
        : "";
      return (
        c.name.toLowerCase().includes(q) ||
        c.host.toLowerCase().includes(q) ||
        c.db_type.toLowerCase().includes(q) ||
        grpName.includes(q)
      );
    });
  }, [connections, connectionGroups, filter]);

  const groupIdSet = useMemo(
    () => new Set(connectionGroups.map((g) => g.id)),
    [connectionGroups],
  );

  const groupedSections = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const byGroup = new Map<string, typeof filtered>();
    for (const grp of connectionGroups) {
      byGroup.set(grp.id, []);
    }
    const ungrouped: typeof filtered = [];
    for (const conn of filtered) {
      if (conn.group_id && groupIdSet.has(conn.group_id)) {
        byGroup.get(conn.group_id)?.push(conn);
      } else {
        ungrouped.push(conn);
      }
    }
    const groups = connectionGroups
      .map((group) => ({ group, items: byGroup.get(group.id) ?? [] }))
      .filter((entry) => !q || entry.items.length > 0 || entry.group.name.toLowerCase().includes(q));
    return { groups, ungrouped };
  }, [connectionGroups, filtered, groupIdSet, filter]);

  const startResize = (event: React.MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    cleanupResizeRef.current?.();
    const startX = event.clientX;
    const startWidth = sidebarWidth;
    const onMove = (e: MouseEvent) => setSidebarWidth(startWidth + (e.clientX - startX));
    const cleanup = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", cleanup);
      cleanupResizeRef.current = null;
    };
    cleanupResizeRef.current = cleanup;
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", cleanup);
  };

  const toggleNode = (key: string) => {
    setExpanded((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const withLoading = async (key: string, fn: () => Promise<void>) => {
    setLoadingNodes((prev) => ({ ...prev, [key]: true }));
    try {
      await fn();
    } finally {
      setLoadingNodes((prev) => ({ ...prev, [key]: false }));
    }
  };

  const handleToggleConn = async (connId: string) => {
    const nodeKey = `conn:${connId}`;
    const isOpen = !!expanded[nodeKey];
    if (isOpen) {
      toggleNode(nodeKey);
      return;
    }
    if (!connectedIds[connId]) {
      await withLoading(nodeKey, async () => {
        const ok = await connectAction(connId);
        if (ok) setExpanded((prev) => ({ ...prev, [nodeKey]: true }));
      });
    } else {
      setExpanded((prev) => ({ ...prev, [nodeKey]: true }));
      const connObj = connections.find((c) => c.id === connId);
      if (connObj?.db_type === "redis") {
        if (!redisDbsByConn[connId]) {
          await withLoading(nodeKey, async () => {
            await loadRedisDatabases(connId);
          });
        }
      } else if (!databasesByConn[connId]) {
        await withLoading(nodeKey, async () => {
          await loadDatabases(connId);
        });
      }
    }
  };

  const handleToggleDb = async (connId: string, db: string, isPostgres: boolean) => {
    const dKey = dbCacheKey(connId, db);
    const nodeKey = `db:${dKey}`;
    const isOpen = !!expanded[nodeKey];
    toggleNode(nodeKey);
    if (!isOpen) {
      if (isPostgres) {
        if (!schemasByDb[dKey]) {
          await withLoading(nodeKey, async () => {
            const schemas = await loadSchemas(connId, db);
            if (schemas.includes("public")) {
              const pubKey = dbCacheKey(connId, db, "public");
              setExpanded((prev) => ({ ...prev, [`sch:${pubKey}`]: true }));
              if (!objectsByDb[pubKey]) {
                await loadDatabaseObjects(connId, db, "public");
              }
            }
          });
        }
      } else if (!objectsByDb[dKey]) {
        await withLoading(nodeKey, async () => {
          await loadDatabaseObjects(connId, db);
        });
      }
    }
  };

  const handleToggleSchema = async (connId: string, db: string, schema: string) => {
    const sKey = dbCacheKey(connId, db, schema);
    const nodeKey = `sch:${sKey}`;
    const isOpen = !!expanded[nodeKey];
    toggleNode(nodeKey);
    if (!isOpen && !objectsByDb[sKey]) {
      await withLoading(nodeKey, async () => {
        await loadDatabaseObjects(connId, db, schema);
      });
    }
  };

  const handleToggleTable = async (
    connId: string,
    db: string,
    table: string,
    schema?: string,
  ) => {
    const key = tableCacheKey(connId, db, table, schema);
    const nodeKey = `tbl:${key}`;
    const isOpen = !!expanded[nodeKey];
    toggleNode(nodeKey);
    if (!isOpen && !columnsByTable[key]) {
      await withLoading(nodeKey, async () => {
        await loadTableSchema(connId, db, table, schema);
      });
    }
  };

  const openConnContextMenu = (
    e: React.MouseEvent,
    conn: (typeof connections)[number],
    isConnected: boolean,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const connKey = `conn:${conn.id}`;
    const canCreateDb =
      isConnected &&
      (conn.db_type === "mysql" ||
        conn.db_type === "mariadb" ||
        conn.db_type === "postgres" ||
        conn.db_type === "clickhouse" ||
        conn.db_type === "mssql" ||
        conn.db_type === "mongodb");
    const hostText = conn.db_type === "sqlite" ? conn.host : `${conn.host}:${conn.port}`;
    const items: ContextMenuItem[] = [
      isConnected
        ? {
            label: t("sidebar.ctxDisconnect"),
            icon: <Unplug className="h-3.5 w-3.5" />,
            onClick: () => {
              void disconnectAction(conn.id);
              setExpanded((prev) => ({ ...prev, [connKey]: false }));
            },
          }
        : {
            label: t("sidebar.ctxConnect"),
            icon: <Plug className="h-3.5 w-3.5" />,
            onClick: () => {
              void withLoading(connKey, async () => {
                const ok = await connectAction(conn.id);
                if (ok) setExpanded((prev) => ({ ...prev, [connKey]: true }));
              });
            },
          },
      ...(canCreateDb
        ? [
            {
              label: t("sidebar.ctxNewDatabase"),
              icon: <Database className="h-3.5 w-3.5" />,
              disabled: conn.read_only,
              onClick: () =>
                setPendingDialog({ kind: "create_db", connId: conn.id, dbType: conn.db_type }),
            },
          ]
        : []),
      ...(isConnected
        ? [
            {
              label: t("sidebar.actionRefresh"),
              icon: <RefreshCw className="h-3.5 w-3.5" />,
              onClick: () => {
                void withLoading(connKey, async () => {
                  if (conn.db_type === "redis") await loadRedisDatabases(conn.id);
                  else await loadDatabases(conn.id);
                });
              },
            },
          ]
        : []),
      ...(conn.db_type === "redis"
        ? [
            {
              label: t("sidebar.ctxRedisConsole"),
              icon: <Terminal className="h-3.5 w-3.5" />,
              dividerBefore: true,
              onClick: () => openRedisTab(conn.id, 0, "console"),
            },
            ...(isConnected
              ? [
                  {
                    label: t("sidebar.ctxRedisInfo"),
                    icon: <Activity className="h-3.5 w-3.5" />,
                    onClick: () => openRedisTab(conn.id, 0, "info"),
                  },
                ]
              : []),
          ]
        : [
            {
              label: t("sidebar.actionNewQuery"),
              icon: <FileCode2 className="h-3.5 w-3.5" />,
              dividerBefore: true,
              onClick: () => openQueryTab({ connectionId: conn.id }),
            },
          ]),
      ...(isConnected && conn.db_type !== "sqlite"
        ? [
            {
              label: t("sidebar.actionProcesslist"),
              icon: <Activity className="h-3.5 w-3.5" />,
              onClick: () => openProcesslistModal(conn.id),
            },
            {
              label: t("sidebar.actionServerMonitor"),
              icon: <HeartPulse className="h-3.5 w-3.5" />,
              onClick: () => openMonitorTab(conn.id, "overview"),
            },
          ]
        : []),
      ...(isConnected &&
      (conn.db_type === "mysql" ||
        conn.db_type === "mariadb" ||
        conn.db_type === "postgres" ||
        conn.db_type === "mssql")
        ? [
            {
              label: t("sidebar.actionUsers"),
              icon: <Users className="h-3.5 w-3.5" />,
              onClick: () => openUsersModal(conn.id),
            },
          ]
        : []),
      {
        label: t("sidebar.ctxCopyHost"),
        icon: <Copy className="h-3.5 w-3.5" />,
        dividerBefore: true,
        onClick: () => copyWithToast(hostText),
      },
      ...(connectionGroups.length > 0 || conn.group_id
        ? [
            {
              label: t("sidebar.ctxMoveToGroup"),
              icon: <FolderInput className="h-3.5 w-3.5" />,
              onClick: () =>
                setPendingDialog({
                  kind: "move_conn_group",
                  connId: conn.id,
                  connName: conn.name,
                  currentGroupId: conn.group_id,
                }),
            },
          ]
        : []),
      {
        label: t("sidebar.actionEdit"),
        icon: <Pencil className="h-3.5 w-3.5" />,
        onClick: () => openEditConnectionModal(conn),
      },
      {
        label: t("sidebar.actionDelete"),
        icon: <Trash2 className="h-3.5 w-3.5" />,
        danger: true,
        dividerBefore: true,
        onClick: () => setPendingDialog({ kind: "delete_conn", connId: conn.id, name: conn.name }),
      },
    ];
    setCtxMenu({ x: e.clientX, y: e.clientY, items });
  };

  const openGroupContextMenu = (e: React.MouseEvent, groupId: string, name: string) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.newConnection"),
          icon: <Plus className="h-3.5 w-3.5" />,
          onClick: () => openNewConnectionModal(groupId),
        },
        {
          label: t("sidebar.ctxRenameGroup"),
          icon: <Pencil className="h-3.5 w-3.5" />,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "rename_group", groupId, name }),
        },
        {
          label: t("sidebar.ctxDeleteGroup"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "delete_group", groupId, name }),
        },
      ],
    });
  };

  const openSidebarBlankContextMenu = (e: React.MouseEvent) => {
    if (e.defaultPrevented) return;
    e.preventDefault();
    const activeIds = Object.keys(connectedIds);
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.newConnection"),
          icon: <Plus className="h-3.5 w-3.5" />,
          onClick: () => openNewConnectionModal(),
        },
        {
          label: t("sidebar.ctxNewGroup"),
          icon: <FolderPlus className="h-3.5 w-3.5" />,
          onClick: () => setPendingDialog({ kind: "create_group" }),
        },
        {
          label: t("sidebar.importNcx"),
          icon: <FolderInput className="h-3.5 w-3.5" />,
          onClick: () => openNcxModal(),
        },
        {
          label: t("sidebar.workspaceBundle"),
          icon: <ShieldCheck className="h-3.5 w-3.5" />,
          onClick: () => openWorkspaceBundleModal(),
        },
        {
          label: t("sidebar.ctxRefreshAll"),
          icon: <RefreshCw className="h-3.5 w-3.5" />,
          disabled: activeIds.length === 0,
          dividerBefore: true,
          onClick: () => {
            for (const cid of activeIds) {
              const c = connections.find((item) => item.id === cid);
              if (!c) continue;
              void withLoading(`conn:${cid}`, async () => {
                if (c.db_type === "redis") await loadRedisDatabases(cid);
                else await loadDatabases(cid);
              });
            }
          },
        },
        {
          label: t("sidebar.ctxCollapseAll"),
          icon: <ChevronRight className="h-3.5 w-3.5" />,
          onClick: () => setExpanded({}),
        },
      ],
    });
  };

  const openRedisDbContextMenu = (
    e: React.MouseEvent,
    connId: string,
    dbIndex: number,
    readOnly: boolean,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.ctxRedisBrowser"),
          icon: <KeyRound className="h-3.5 w-3.5" />,
          onClick: () => openRedisTab(connId, dbIndex, "browser"),
        },
        {
          label: t("sidebar.ctxRedisConsole"),
          icon: <Terminal className="h-3.5 w-3.5" />,
          onClick: () => openRedisTab(connId, dbIndex, "console"),
        },
        {
          label: t("sidebar.ctxRedisInfo"),
          icon: <Activity className="h-3.5 w-3.5" />,
          onClick: () => openRedisTab(connId, dbIndex, "info"),
        },
        {
          label: t("sidebar.actionRefresh"),
          icon: <RefreshCw className="h-3.5 w-3.5" />,
          dividerBefore: true,
          onClick: () => {
            void loadRedisDatabases(connId);
          },
        },
        {
          label: t("sidebar.ctxFlushDb"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "redis_flush", connId, db: dbIndex }),
        },
      ],
    });
  };

  const openDbContextMenu = (
    e: React.MouseEvent,
    connId: string,
    dbType: string,
    readOnly: boolean,
    db: string,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const isSchemaDb = dbType === "postgres" || dbType === "mssql";
    const isSqlite = dbType === "sqlite";
    const isMongo = dbType === "mongodb";
    const isOltp = !isMongo && dbType !== "clickhouse" && dbType !== "mssql";
    const cacheKey = dbCacheKey(connId, db, schema);
    const nodeKey = schema ? `sch:${cacheKey}` : `db:${cacheKey}`;
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: isMongo
        ? [
            {
              label: t("mongo.ctxNewCollection"),
              icon: <Plus className="h-3.5 w-3.5" />,
              disabled: readOnly,
              onClick: () => setPendingDialog({ kind: "mongo_create_coll", connId, db }),
            },
            {
              label: t("mongo.ctxOpenConsole"),
              icon: <Terminal className="h-3.5 w-3.5" />,
              onClick: () => openMongoTab(connId, db, undefined, "console"),
            },
            {
              label: t("sidebar.ctxCopyName"),
              icon: <Copy className="h-3.5 w-3.5" />,
              dividerBefore: true,
              onClick: () => copyWithToast(db),
            },
            {
              label: t("sidebar.actionRefresh"),
              icon: <RefreshCw className="h-3.5 w-3.5" />,
              onClick: () => {
                void withLoading(nodeKey, async () => {
                  await loadDatabaseObjects(connId, db);
                });
              },
            },
            {
              label: t("sidebar.ctxDropDatabase"),
              icon: <Trash2 className="h-3.5 w-3.5" />,
              danger: true,
              disabled: readOnly || isProtectedDb(dbType, db),
              dividerBefore: true,
              onClick: () => setPendingDialog({ kind: "drop_db", connId, db }),
            },
          ]
        : [
        ...(isSchemaDb && !schema
          ? [
              {
                label: t("sidebar.ctxNewSchema"),
                icon: <Layers className="h-3.5 w-3.5" />,
                disabled: readOnly,
                onClick: () => setPendingDialog({ kind: "create_schema", connId, db }),
              },
              {
                label: t("sidebar.actionNewQuery"),
                icon: <FileCode2 className="h-3.5 w-3.5" />,
                onClick: () => openQueryTab({ connectionId: connId, database: db }),
              },
              {
                label: t("sidebar.ctxCopyName"),
                icon: <Copy className="h-3.5 w-3.5" />,
                dividerBefore: true,
                onClick: () => copyWithToast(db),
              },
              {
                label: t("sidebar.actionRefresh"),
                icon: <RefreshCw className="h-3.5 w-3.5" />,
                onClick: () => {
                  void withLoading(nodeKey, async () => {
                    await loadSchemas(connId, db);
                  });
                },
              },
              {
                label: t("sidebar.ctxDropDatabase"),
                icon: <Trash2 className="h-3.5 w-3.5" />,
                danger: true,
                disabled: readOnly || isProtectedDb(dbType, db),
                dividerBefore: true,
                onClick: () => setPendingDialog({ kind: "drop_db", connId, db }),
              },
            ]
          : [
              ...(isOltp || dbType === "mssql" || dbType === "clickhouse"
                ? [
                    {
                      label: t("sidebar.ctxNewTable"),
                      icon: <Plus className="h-3.5 w-3.5" />,
                      disabled: readOnly,
                      onClick: () => openCreateTableTab(connId, db, schema),
                    },
                  ]
                : []),
              {
                label: t("sidebar.actionNewQuery"),
                icon: <FileCode2 className="h-3.5 w-3.5" />,
                onClick: () => openQueryTab({ connectionId: connId, database: db, schema }),
              },
              ...(isOltp
                ? [
                    {
                      label: t("sidebar.ctxExportSqlDump"),
                      icon: <Download className="h-3.5 w-3.5" />,
                      dividerBefore: true,
                      onClick: () => {
                        const objs = objectsByDb[cacheKey];
                        openExportModal({
                          kind: "database",
                          connectionId: connId,
                          database: db,
                          schema,
                          tables: objs ? objs.tables.map((tbl) => tbl.name) : [],
                        });
                      },
                    },
                    {
                      label: t("sidebar.ctxImportSqlFile"),
                      icon: <Upload className="h-3.5 w-3.5" />,
                      disabled: readOnly,
                      onClick: () =>
                        openImportModal({
                          kind: "sql_file",
                          connectionId: connId,
                          database: db,
                          schema,
                        }),
                    },
                    {
                      label: t("sidebar.ctxCompareSchema"),
                      icon: <GitCompareArrows className="h-3.5 w-3.5" />,
                      onClick: () =>
                        openSchemaDiffTab({
                          connectionId: connId,
                          database: db,
                          schema,
                        }),
                    },
                    {
                      label: t("sidebar.ctxCompareData"),
                      icon: <Repeat2 className="h-3.5 w-3.5" />,
                      onClick: () =>
                        openDataDiffTab({
                          connectionId: connId,
                          database: db,
                          schema,
                        }),
                    },
                  ]
                : []),
              ...(dbType === "mssql" || dbType === "clickhouse"
                ? [
                    {
                      label: t("sidebar.ctxCompareSchema"),
                      icon: <GitCompareArrows className="h-3.5 w-3.5" />,
                      onClick: () =>
                        openSchemaDiffTab({
                          connectionId: connId,
                          database: db,
                          schema,
                        }),
                    },
                  ]
                : []),
              ...(isOltp || dbType === "mssql"
                ? [
                    {
                      label: t("sidebar.ctxErDiagram"),
                      icon: <GitFork className="h-3.5 w-3.5" />,
                      onClick: () => openErDiagramTab(connId, db, schema),
                    },
                  ]
                : []),
              {
                label: t("sidebar.ctxFindInDb"),
                icon: <Search className="h-3.5 w-3.5" />,
                onClick: () =>
                  openDbSearchModal({
                    connectionId: connId,
                    database: db,
                    schema,
                  }),
              },
              {
                label: t("sidebar.ctxCopyName"),
                icon: <Copy className="h-3.5 w-3.5" />,
                dividerBefore: true,
                onClick: () => copyWithToast(schema ?? db),
              },
              {
                label: t("sidebar.actionRefresh"),
                icon: <RefreshCw className="h-3.5 w-3.5" />,
                onClick: () => {
                  void withLoading(nodeKey, async () => {
                    await loadDatabaseObjects(connId, db, schema);
                  });
                },
              },
              ...(isSchemaDb && schema
                ? [
                    {
                      label: t("sidebar.ctxDropSchema"),
                      icon: <Trash2 className="h-3.5 w-3.5" />,
                      danger: true,
                      disabled:
                        readOnly ||
                        (dbType === "mssql"
                          ? isProtectedMssqlSchema(schema)
                          : isProtectedPgSchema(schema)),
                      dividerBefore: true,
                      onClick: () =>
                        setPendingDialog({ kind: "drop_schema", connId, db, schema }),
                    },
                  ]
                : !isSqlite
                  ? [
                      {
                        label: t("sidebar.ctxDropDatabase"),
                        icon: <Trash2 className="h-3.5 w-3.5" />,
                        danger: true,
                        disabled: readOnly || isProtectedDb(dbType, db),
                        dividerBefore: true,
                        onClick: () => setPendingDialog({ kind: "drop_db", connId, db }),
                      },
                    ]
                  : []),
            ]),
      ],
    });
  };

  const openTableContextMenu = (
    e: React.MouseEvent,
    connId: string,
    dbType: string,
    readOnly: boolean,
    db: string,
    table: string,
    isView: boolean,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const isMongo = dbType === "mongodb";
    const isOltp = !isMongo && dbType !== "clickhouse" && dbType !== "mssql";
    const items: ContextMenuItem[] = isMongo
      ? [
          {
            label: t("mongo.ctxBrowseDocs"),
            icon: <Table2 className="h-3.5 w-3.5" />,
            onClick: () => openMongoTab(connId, db, table, "documents"),
          },
          {
            label: t("mongo.ctxAggregate"),
            icon: <Layers className="h-3.5 w-3.5" />,
            onClick: () => openMongoTab(connId, db, table, "aggregate"),
          },
          {
            label: t("sidebar.actionShowDdl"),
            icon: <FileCode2 className="h-3.5 w-3.5" />,
            onClick: () => {
              void openDdlTab(connId, db, table);
            },
          },
          {
            label: t("sidebar.ctxCopyName"),
            icon: <Copy className="h-3.5 w-3.5" />,
            dividerBefore: true,
            onClick: () => copyWithToast(table),
          },
        ]
      : [
      {
        label: t("sidebar.ctxOpenData"),
        icon: isView ? <Eye className="h-3.5 w-3.5" /> : <Table2 className="h-3.5 w-3.5" />,
        onClick: () => {
          void openTableTab(connId, db, table, schema);
        },
      },
      ...(!isView && (isOltp || dbType === "mssql" || dbType === "clickhouse")
        ? [
            {
              label: t("sidebar.ctxDesignTable"),
              icon: <Pencil className="h-3.5 w-3.5" />,
              disabled: readOnly,
              onClick: () => {
                void openDesignTableTab(connId, db, table, schema);
              },
            },
          ]
        : []),
      {
        label: isView ? t("sidebar.ctxEditDefinition") : t("sidebar.actionShowDdl"),
        icon: <FileCode2 className="h-3.5 w-3.5" />,
        onClick: () => {
          if (isView) {
            void openObjectDefinitionTab(connId, db, "view", table, schema);
          } else {
            void openDdlTab(connId, db, table, schema);
          }
        },
      },
      {
        label: t("sidebar.actionNewQuery"),
        icon: <Search className="h-3.5 w-3.5" />,
        onClick: () => {
          openQueryTab({
            connectionId: connId,
            database: db,
            schema,
            initialSql: buildSelectTopSql(dbType, table, schema),
          });
        },
      },
      {
        label: t("sidebar.ctxSelectCount"),
        icon: <Hash className="h-3.5 w-3.5" />,
        onClick: () => {
          openQueryTab({
            connectionId: connId,
            database: db,
            schema,
            initialSql: buildSelectCountSql(dbType, table, schema),
          });
        },
      },
      {
        label: t("sidebar.ctxAiAssist"),
        icon: <Bot className="h-3.5 w-3.5" />,
        onClick: () =>
          openAiAssistantModal({
            task: "generate_sql",
            connectionId: connId,
            database: db,
            schema,
            dbType,
            defaultPrompt: `Table: ${schema ? `${schema}.` : ""}${table} `,
          }),
      },
      ...(isOltp || dbType === "mssql" || dbType === "clickhouse"
        ? [
            {
              label: t("sidebar.ctxExportData"),
              icon: <Download className="h-3.5 w-3.5" />,
              dividerBefore: true,
              onClick: () =>
                openExportModal({
                  kind: "table",
                  connectionId: connId,
                  database: db,
                  schema,
                  table,
                }),
            },
          ]
        : []),
      ...(!isView && isOltp
        ? [
            {
              label: t("sidebar.ctxImportData"),
              icon: <Upload className="h-3.5 w-3.5" />,
              disabled: readOnly,
              onClick: () =>
                openImportModal({
                  kind: "table",
                  connectionId: connId,
                  database: db,
                  schema,
                  table,
                }),
            },
            {
              label: t("sidebar.ctxMockData"),
              icon: <Sparkles className="h-3.5 w-3.5" />,
              disabled: readOnly,
              onClick: () =>
                openMockDataModal({
                  connectionId: connId,
                  database: db,
                  schema,
                  table,
                }),
            },
            {
              label: t("sidebar.ctxCompareData"),
              icon: <Repeat2 className="h-3.5 w-3.5" />,
              onClick: () =>
                openDataDiffTab({
                  connectionId: connId,
                  database: db,
                  schema,
                  table,
                }),
            },
            {
              label: t("sidebar.ctxTransferTable"),
              icon: <ArrowLeftRight className="h-3.5 w-3.5" />,
              onClick: () =>
                openDataTransferModal({
                  sourceConnectionId: connId,
                  sourceDatabase: db,
                  sourceSchema: schema,
                  sourceTable: table,
                }),
            },
          ]
        : []),
      {
        label: t("sidebar.ctxCopyName"),
        icon: <Copy className="h-3.5 w-3.5" />,
        dividerBefore: true,
        onClick: () => copyWithToast(table),
      },
      {
        label: t("sidebar.ctxCopyFullName"),
        icon: <Copy className="h-3.5 w-3.5" />,
        onClick: () => copyWithToast(qualifiedTableName(dbType, db, table, schema)),
      },
    ];

    if (!isView && !isMongo) {
      items.push(
        {
          label: t("sidebar.ctxDuplicate"),
          icon: <Copy className="h-3.5 w-3.5" />,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "duplicate", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxRename"),
          icon: <Pencil className="h-3.5 w-3.5" />,
          disabled: readOnly,
          onClick: () => setPendingDialog({ kind: "rename", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxTruncate"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "truncate", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxDropTable"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          onClick: () => setPendingDialog({ kind: "drop_table", connId, db, schema, table }),
        },
      );
    } else if (isMongo) {
      items.push(
        {
          label: t("sidebar.ctxRename"),
          icon: <Pencil className="h-3.5 w-3.5" />,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "rename", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxTruncate"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "truncate", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxDropTable"),
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          disabled: readOnly,
          onClick: () => setPendingDialog({ kind: "drop_table", connId, db, schema, table }),
        },
      );
    } else {
      items.push({
        label: t("sidebar.ctxDropView"),
        icon: <Trash2 className="h-3.5 w-3.5" />,
        danger: true,
        disabled: readOnly,
        dividerBefore: true,
        onClick: () => setPendingDialog({ kind: "drop_view", connId, db, schema, table }),
      });
    }

    setCtxMenu({ x: e.clientX, y: e.clientY, items });
  };

  const openColumnContextMenu = (
    e: React.MouseEvent,
    connId: string,
    dbType: string,
    readOnly: boolean,
    db: string,
    table: string,
    column: string,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.ctxCopyName"),
          icon: <Copy className="h-3.5 w-3.5" />,
          onClick: () => copyWithToast(column),
        },
        {
          label: t("sidebar.ctxQueryDistinct"),
          icon: <Search className="h-3.5 w-3.5" />,
          onClick: () =>
            openQueryTab({
              connectionId: connId,
              database: db,
              schema,
              initialSql: buildDistinctSql(dbType, table, column, schema),
            }),
        },
        {
          label: t("sidebar.ctxDesignTable"),
          icon: <Pencil className="h-3.5 w-3.5" />,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => {
            void openDesignTableTab(connId, db, table, schema);
          },
        },
      ],
    });
  };

  const openIndexContextMenu = (
    e: React.MouseEvent,
    connId: string,
    readOnly: boolean,
    db: string,
    table: string,
    indexName: string,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.ctxCopyName"),
          icon: <Copy className="h-3.5 w-3.5" />,
          onClick: () => copyWithToast(indexName),
        },
        {
          label: t("sidebar.ctxDesignTable"),
          icon: <Pencil className="h-3.5 w-3.5" />,
          disabled: readOnly,
          dividerBefore: true,
          onClick: () => {
            void openDesignTableTab(connId, db, table, schema);
          },
        },
      ],
    });
  };

  const openRoutineContextMenu = (
    e: React.MouseEvent,
    connId: string,
    db: string,
    routineType: string,
    name: string,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const normalized = routineType.trim().toLowerCase();
    const objectType: "procedure" | "function" | "trigger" =
      normalized === "function"
        ? "function"
        : normalized === "trigger"
          ? "trigger"
          : "procedure";
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.ctxEditDefinition"),
          icon: <FileCode2 className="h-3.5 w-3.5" />,
          onClick: () => {
            void openObjectDefinitionTab(connId, db, objectType, name, schema);
          },
        },
        {
          label: t("sidebar.ctxCopyName"),
          icon: <Copy className="h-3.5 w-3.5" />,
          dividerBefore: true,
          onClick: () => copyWithToast(name),
        },
      ],
    });
  };

  const renderObjectFolders = (
    connId: string,
    dbType: string,
    readOnly: boolean,
    db: string,
    schema?: string,
  ) => {
    const scopeKey = dbCacheKey(connId, db, schema);
    const objs = objectsByDb[scopeKey];
    if (!objs) return null;
    const isSqlite = dbType === "sqlite";
    const tablesFolderKey = `folder:t:${scopeKey}`;
    const viewsFolderKey = `folder:v:${scopeKey}`;
    const routinesFolderKey = `folder:r:${scopeKey}`;
    const isTablesOpen = expanded[tablesFolderKey] ?? true;
    const isViewsOpen = expanded[viewsFolderKey] ?? false;
    const isRoutinesOpen = expanded[routinesFolderKey] ?? false;

    return (
      <div
        className="ml-3.5 space-y-0.5 border-l pl-1.5"
        style={{ borderColor: "var(--border-subtle)" }}
      >
        {/* Tables Folder */}
        <div
          className="dbcat-row-hover flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 text-xs"
          style={{ color: "var(--text-secondary)" }}
          onClick={() => toggleNode(tablesFolderKey)}
          onContextMenu={(e) => openDbContextMenu(e, connId, dbType, readOnly, db, schema)}
        >
          {isTablesOpen ? (
            <ChevronDown className="h-3 w-3 opacity-60" />
          ) : (
            <ChevronRight className="h-3 w-3 opacity-60" />
          )}
          <Folder className="h-3.5 w-3.5 opacity-70" />
          <span>{t("sidebar.tables")}</span>
          <span className="ml-auto font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
            {objs.tables.length}
          </span>
        </div>
        {isTablesOpen && (
          <ul className="ml-3 space-y-0.5">
            {objs.tables.length === 0 ? (
              <li className="px-2 py-0.5 text-[11px]" style={{ color: "var(--text-muted)" }}>
                {t("sidebar.none")}
              </li>
            ) : (
              objs.tables.map((tbl) => {
                const tKey = tableCacheKey(connId, db, tbl.name, schema);
                const tNodeKey = `tbl:${tKey}`;
                const isTOpen = !!expanded[tNodeKey];
                const isTLoading = !!loadingNodes[tNodeKey];
                const cols = columnsByTable[tKey];
                const idxs = indexesByTable[tKey];
                return (
                  <li key={tbl.name}>
                    <div
                      className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 text-xs"
                      onClick={() => {
                        if (dbType === "mongodb") {
                          openMongoTab(connId, db, tbl.name, "documents");
                        } else {
                          void openTableTab(connId, db, tbl.name, schema);
                        }
                      }}
                      onContextMenu={(e) =>
                        openTableContextMenu(e, connId, dbType, readOnly, db, tbl.name, false, schema)
                      }
                    >
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          void handleToggleTable(connId, db, tbl.name, schema);
                        }}
                        className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center opacity-70 hover:opacity-100"
                      >
                        {isTLoading ? (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        ) : isTOpen ? (
                          <ChevronDown className="h-3 w-3" />
                        ) : (
                          <ChevronRight className="h-3 w-3" />
                        )}
                      </button>
                      <Table2 className="h-3.5 w-3.5 shrink-0 opacity-80" />
                      <span className="truncate font-mono">{tbl.name}</span>
                      <button
                        type="button"
                        title={t("sidebar.actionShowDdl")}
                        onClick={(e) => {
                          e.stopPropagation();
                          void openDdlTab(connId, db, tbl.name, schema);
                        }}
                        className={`ml-auto hidden group-hover:flex ${iconBtnClass}`}
                      >
                        <FileCode2 className="h-3 w-3" />
                      </button>
                    </div>
                    {isTOpen && (cols || idxs) && (
                      <div className="ml-5 space-y-0.5 py-0.5 font-mono text-[11px]">
                        {cols && cols.length > 0 && (
                          <>
                            <div
                              className="flex items-center gap-1 px-1 pt-0.5 font-sans text-[10px] uppercase"
                              style={{ color: "var(--text-muted)" }}
                            >
                              <Columns3 className="h-3 w-3" />
                              {t("sidebar.columns")}
                            </div>
                            {cols.map((col) => (
                              <div
                                key={col.name}
                                className="dbcat-row-hover flex items-center gap-1.5 rounded px-1.5 py-0.5"
                                onContextMenu={(e) =>
                                  openColumnContextMenu(
                                    e,
                                    connId,
                                    dbType,
                                    readOnly,
                                    db,
                                    tbl.name,
                                    col.name,
                                    schema,
                                  )
                                }
                              >
                                {col.column_key === "PRI" && (
                                  <KeyRound
                                    className="h-3 w-3 shrink-0"
                                    style={{ color: "var(--warning)" }}
                                  />
                                )}
                                <span className="truncate">{col.name}</span>
                                <span
                                  className="ml-auto shrink-0 text-[10px]"
                                  style={{ color: "var(--text-muted)" }}
                                >
                                  {col.data_type}
                                </span>
                              </div>
                            ))}
                          </>
                        )}
                        {idxs && idxs.length > 0 && (
                          <>
                            <div
                              className="flex items-center gap-1 px-1 pt-1 font-sans text-[10px] uppercase"
                              style={{ color: "var(--text-muted)" }}
                            >
                              {t("sidebar.indexes")}
                            </div>
                            {idxs.map((idx) => (
                              <div
                                key={idx.name}
                                className="dbcat-row-hover flex items-center gap-1.5 rounded px-1.5 py-0.5"
                                onContextMenu={(e) =>
                                  openIndexContextMenu(
                                    e,
                                    connId,
                                    readOnly,
                                    db,
                                    tbl.name,
                                    idx.name,
                                    schema,
                                  )
                                }
                              >
                                <span className="truncate">{idx.name}</span>
                                <span
                                  className="ml-auto shrink-0 text-[10px]"
                                  style={{ color: "var(--text-muted)" }}
                                >
                                  {idx.non_unique ? "IDX" : "UNQ"}
                                </span>
                              </div>
                            ))}
                          </>
                        )}
                      </div>
                    )}
                  </li>
                );
              })
            )}
          </ul>
        )}

        {/* Views Folder */}
        {objs.views.length > 0 && (
          <>
            <div
              className="dbcat-row-hover flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 text-xs"
              style={{ color: "var(--text-secondary)" }}
              onClick={() => toggleNode(viewsFolderKey)}
            >
              {isViewsOpen ? (
                <ChevronDown className="h-3 w-3 opacity-60" />
              ) : (
                <ChevronRight className="h-3 w-3 opacity-60" />
              )}
              <Eye className="h-3.5 w-3.5 opacity-70" />
              <span>{t("sidebar.views")}</span>
              <span className="ml-auto font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                {objs.views.length}
              </span>
            </div>
            {isViewsOpen && (
              <ul className="ml-5 space-y-0.5">
                {objs.views.map((v) => (
                  <li
                    key={v.name}
                    className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 font-mono text-xs"
                    onClick={() => {
                      if (viewClickTimerRef.current) {
                        clearTimeout(viewClickTimerRef.current);
                      }
                      viewClickTimerRef.current = setTimeout(() => {
                        viewClickTimerRef.current = null;
                        void openTableTab(connId, db, v.name, schema);
                      }, 220);
                    }}
                    onDoubleClick={(e) => {
                      e.stopPropagation();
                      if (viewClickTimerRef.current) {
                        clearTimeout(viewClickTimerRef.current);
                        viewClickTimerRef.current = null;
                      }
                      void openObjectDefinitionTab(connId, db, "view", v.name, schema);
                    }}
                    onContextMenu={(e) =>
                      openTableContextMenu(e, connId, dbType, readOnly, db, v.name, true, schema)
                    }
                  >
                    <Eye className="h-3 w-3 shrink-0 opacity-70" />
                    <span className="truncate">{v.name}</span>
                    <button
                      type="button"
                      title={t("sidebar.ctxEditDefinition")}
                      onClick={(e) => {
                        e.stopPropagation();
                        void openObjectDefinitionTab(connId, db, "view", v.name, schema);
                      }}
                      className={`ml-auto hidden group-hover:flex ${iconBtnClass}`}
                    >
                      <FileCode2 className="h-3 w-3" />
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}

        {/* Routines / Triggers Folder */}
        {objs.routines.length > 0 && (
          <>
            <div
              className="dbcat-row-hover flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 text-xs"
              style={{ color: "var(--text-secondary)" }}
              onClick={() => toggleNode(routinesFolderKey)}
            >
              {isRoutinesOpen ? (
                <ChevronDown className="h-3 w-3 opacity-60" />
              ) : (
                <ChevronRight className="h-3 w-3 opacity-60" />
              )}
              <FileCode2 className="h-3.5 w-3.5 opacity-70" />
              <span>{isSqlite ? t("sidebar.triggers") : t("sidebar.routines")}</span>
              <span className="ml-auto font-mono text-[10px]" style={{ color: "var(--text-muted)" }}>
                {objs.routines.length}
              </span>
            </div>
            {isRoutinesOpen && (
              <ul className="ml-5 space-y-0.5">
                {objs.routines.map((r, idx) => {
                  const normalized = r.routine_type.trim().toLowerCase();
                  const objectType: "procedure" | "function" | "trigger" =
                    normalized === "function"
                      ? "function"
                      : normalized === "trigger"
                        ? "trigger"
                        : "procedure";
                  return (
                    <li
                      key={`${r.routine_type}:${r.name}:${idx}`}
                      className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-0.5 font-mono text-xs"
                      onDoubleClick={() => {
                        void openObjectDefinitionTab(connId, db, objectType, r.name, schema);
                      }}
                      onContextMenu={(e) =>
                        openRoutineContextMenu(e, connId, db, r.routine_type, r.name, schema)
                      }
                    >
                      <span className="truncate">{r.name}</span>
                      <span className="ml-auto text-[10px]" style={{ color: "var(--text-muted)" }}>
                        {r.routine_type}
                      </span>
                      <button
                        type="button"
                        title={t("sidebar.ctxEditDefinition")}
                        onClick={(e) => {
                          e.stopPropagation();
                          void openObjectDefinitionTab(connId, db, objectType, r.name, schema);
                        }}
                        className={`hidden group-hover:flex ${iconBtnClass}`}
                      >
                        <FileCode2 className="h-3 w-3" />
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </>
        )}
      </div>
    );
  };

  const iconBtnClass =
    "dbcat-icon-btn flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100";

  const renderConnectionNode = (conn: (typeof connections)[number]) => {
    const connKey = `conn:${conn.id}`;
    const isConnOpen = !!expanded[connKey];
    const isConnected = !!connectedIds[conn.id];
    const isLoading = !!loadingNodes[connKey];
    const dbs = databasesByConn[conn.id] ?? [];

    return (
      <li key={conn.id}>
        <div
          className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded-r border-l-2 py-1.5 pr-2 pl-1.5"
          style={{
            borderLeftColor: conn.color_tag ?? "transparent",
          }}
          onClick={() => {
            void handleToggleConn(conn.id);
          }}
          onContextMenu={(e) => openConnContextMenu(e, conn, isConnected)}
        >
          {isLoading ? (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin" />
          ) : isConnOpen ? (
            <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-70" />
          ) : (
            <ChevronRight className="h-3.5 w-3.5 shrink-0 opacity-70" />
          )}
          <span className="relative flex shrink-0 items-center justify-center">
            <DbEngineIcon dbType={conn.db_type} size={16} />
            {isConnected && (
              <span
                className="absolute -right-0.5 -bottom-0.5 h-2 w-2 rounded-full ring-1"
                style={{
                  backgroundColor: "var(--success)",
                  boxShadow: "0 0 0 1px var(--bg-surface)",
                }}
              />
            )}
          </span>
          <span className="truncate font-medium">{conn.name}</span>
          <DbEnginePill dbType={conn.db_type} compact />
          {conn.read_only && (
            <span
              className="rounded px-1 text-[10px] font-medium"
              style={{
                backgroundColor: "rgba(245, 158, 11, 0.16)",
                color: "var(--warning)",
              }}
            >
              {t("sidebar.readOnlyBadge")}
            </span>
          )}

          <div
            className="ml-auto hidden items-center gap-0.5 group-hover:flex"
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              title={t("sidebar.actionNewQuery")}
              onClick={() => openQueryTab({ connectionId: conn.id })}
              className={iconBtnClass}
            >
              <FileCode2 className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              title={t("sidebar.actionRefresh")}
              onClick={() => {
                void withLoading(connKey, async () => {
                  if (!connectedIds[conn.id]) await connectAction(conn.id);
                  else if (conn.db_type === "redis") await loadRedisDatabases(conn.id);
                  else await loadDatabases(conn.id);
                });
              }}
              className={iconBtnClass}
            >
              <RefreshCw className="h-3 w-3" />
            </button>
            <button
              type="button"
              title={t("sidebar.actionEdit")}
              onClick={() => openEditConnectionModal(conn)}
              className={iconBtnClass}
            >
              <Pencil className="h-3 w-3" />
            </button>
            {isConnected && (
              <>
                {conn.db_type !== "sqlite" && (
                  <button
                    type="button"
                    title={t("sidebar.actionProcesslist")}
                    onClick={() => openProcesslistModal(conn.id)}
                    className={iconBtnClass}
                  >
                    <Activity className="h-3 w-3" />
                  </button>
                )}
                <button
                  type="button"
                  title={t("sidebar.actionDisconnect")}
                  onClick={() => {
                    void disconnectAction(conn.id);
                    setExpanded((prev) => ({ ...prev, [connKey]: false }));
                  }}
                  className={iconBtnClass}
                >
                  <Unplug className="h-3 w-3" />
                </button>
              </>
            )}
            <button
              type="button"
              title={
                confirmDeleteId === conn.id
                  ? t("sidebar.actionConfirmDelete")
                  : t("sidebar.actionDelete")
              }
              onClick={() => {
                if (confirmDeleteId === conn.id) {
                  setConfirmDeleteId(null);
                  void deleteConnectionAction(conn.id);
                } else {
                  setConfirmDeleteId(conn.id);
                  setTimeout(() => {
                    setConfirmDeleteId((prev) => (prev === conn.id ? null : prev));
                  }, 3000);
                }
              }}
              className={iconBtnClass}
              style={{
                color: confirmDeleteId === conn.id ? "var(--danger)" : undefined,
                opacity: confirmDeleteId === conn.id ? 1 : undefined,
              }}
            >
              <Trash2 className="h-3 w-3" />
            </button>
          </div>
        </div>

        {/* Databases / Redis Logical DBs */}
        {isConnOpen && conn.db_type === "redis" && (
          <ul
            className="ml-4 space-y-0.5 border-l pl-1.5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            {(redisDbsByConn[conn.id] ?? []).map((rdb) => (
              <li key={rdb.index}>
                <div
                  className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1"
                  onClick={() => openRedisTab(conn.id, rdb.index, "browser")}
                  onContextMenu={(e) =>
                    openRedisDbContextMenu(e, conn.id, rdb.index, conn.read_only)
                  }
                >
                  <DbEngineIcon dbType="redis" size={14} className="shrink-0" />
                  <span className="truncate font-mono text-xs">{rdb.name}</span>
                  {rdb.keys > 0 && (
                    <span
                      className="ml-auto rounded px-1.5 font-mono text-[10px]"
                      style={{
                        backgroundColor: "var(--bg-elevated)",
                        color: "var(--text-muted)",
                      }}
                    >
                      {rdb.keys}
                    </span>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}

        {isConnOpen && conn.db_type !== "redis" && (
          <ul
            className="ml-4 space-y-0.5 border-l pl-1.5"
            style={{ borderColor: "var(--border-subtle)" }}
          >
            {dbs.map((db) => {
              const isPostgres = conn.db_type === "postgres" || conn.db_type === "mssql";
              const dKey = dbCacheKey(conn.id, db);
              const dbNodeKey = `db:${dKey}`;
              const isDbOpen = !!expanded[dbNodeKey];
              const isDbLoading = !!loadingNodes[dbNodeKey];
              const schemas = schemasByDb[dKey] ?? [];

              return (
                <li key={db}>
                  <div
                    className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1"
                    onClick={() => {
                      void handleToggleDb(conn.id, db, isPostgres);
                    }}
                    onContextMenu={(e) =>
                      openDbContextMenu(e, conn.id, conn.db_type, conn.read_only, db)
                    }
                  >
                    {isDbLoading ? (
                      <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
                    ) : isDbOpen ? (
                      <ChevronDown className="h-3 w-3 shrink-0 opacity-70" />
                    ) : (
                      <ChevronRight className="h-3 w-3 shrink-0 opacity-70" />
                    )}
                    <Database
                      className="h-3.5 w-3.5 shrink-0"
                      style={{ color: "var(--accent)" }}
                    />
                    <span className="truncate font-mono text-xs">{db}</span>

                    <div
                      className="ml-auto hidden items-center gap-0.5 group-hover:flex"
                      onClick={(e) => e.stopPropagation()}
                    >
                      {!isPostgres && (
                        <button
                          type="button"
                          title={t("sidebar.ctxNewTable")}
                          onClick={() => openCreateTableTab(conn.id, db)}
                          className={iconBtnClass}
                        >
                          <Plus className="h-3 w-3" />
                        </button>
                      )}
                      <button
                        type="button"
                        title={t("sidebar.actionNewQuery")}
                        onClick={() =>
                          openQueryTab({ connectionId: conn.id, database: db })
                        }
                        className={iconBtnClass}
                      >
                        <FileCode2 className="h-3 w-3" />
                      </button>
                      <button
                        type="button"
                        title={t("sidebar.actionRefresh")}
                        onClick={() => {
                          void withLoading(dbNodeKey, async () => {
                            if (isPostgres) await loadSchemas(conn.id, db);
                            else await loadDatabaseObjects(conn.id, db);
                          });
                        }}
                        className={iconBtnClass}
                      >
                        <RefreshCw className="h-3 w-3" />
                      </button>
                    </div>
                  </div>

                  {isDbOpen && isPostgres && (
                    <ul
                      className="ml-3.5 space-y-0.5 border-l pl-1.5"
                      style={{ borderColor: "var(--border-subtle)" }}
                    >
                      {schemas.map((sch) => {
                        const sKey = dbCacheKey(conn.id, db, sch);
                        const schNodeKey = `sch:${sKey}`;
                        const isSchOpen = !!expanded[schNodeKey];
                        const isSchLoading = !!loadingNodes[schNodeKey];
                        return (
                          <li key={sch}>
                            <div
                              className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1"
                              onClick={() => {
                                void handleToggleSchema(conn.id, db, sch);
                              }}
                              onContextMenu={(e) =>
                                openDbContextMenu(
                                  e,
                                  conn.id,
                                  conn.db_type,
                                  conn.read_only,
                                  db,
                                  sch,
                                )
                              }
                            >
                              {isSchLoading ? (
                                <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
                              ) : isSchOpen ? (
                                <ChevronDown className="h-3 w-3 shrink-0 opacity-70" />
                              ) : (
                                <ChevronRight className="h-3 w-3 shrink-0 opacity-70" />
                              )}
                              <Layers
                                className="h-3.5 w-3.5 shrink-0 opacity-80"
                                style={{ color: "var(--accent)" }}
                              />
                              <span className="truncate font-mono text-xs">{sch}</span>
                              <div
                                className="ml-auto hidden items-center gap-0.5 group-hover:flex"
                                onClick={(e) => e.stopPropagation()}
                              >
                                <button
                                  type="button"
                                  title={t("sidebar.ctxNewTable")}
                                  onClick={() => openCreateTableTab(conn.id, db, sch)}
                                  className={iconBtnClass}
                                >
                                  <Plus className="h-3 w-3" />
                                </button>
                                <button
                                  type="button"
                                  title={t("sidebar.actionNewQuery")}
                                  onClick={() =>
                                    openQueryTab({
                                      connectionId: conn.id,
                                      database: db,
                                      schema: sch,
                                    })
                                  }
                                  className={iconBtnClass}
                                >
                                  <FileCode2 className="h-3 w-3" />
                                </button>
                                <button
                                  type="button"
                                  title={t("sidebar.actionRefresh")}
                                  onClick={() => {
                                    void withLoading(schNodeKey, async () => {
                                      await loadDatabaseObjects(conn.id, db, sch);
                                    });
                                  }}
                                  className={iconBtnClass}
                                >
                                  <RefreshCw className="h-3 w-3" />
                                </button>
                              </div>
                            </div>
                            {isSchOpen &&
                              renderObjectFolders(
                                conn.id,
                                conn.db_type,
                                conn.read_only,
                                db,
                                sch,
                              )}
                          </li>
                        );
                      })}
                    </ul>
                  )}

                  {isDbOpen &&
                    !isPostgres &&
                    renderObjectFolders(conn.id, conn.db_type, conn.read_only, db)}
                </li>
              );
            })}
          </ul>
        )}
      </li>
    );
  };

  return (
    <aside
      className="relative flex h-full shrink-0 flex-col border-r"
      style={{
        width: sidebarWidth,
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div
        className="flex items-center justify-between border-b px-3.5 py-2.5 text-xs font-semibold uppercase tracking-wider"
        style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
      >
        <span>{t("sidebar.connections")}</span>
        <div className="flex items-center gap-1.5">
          <span className="font-mono text-xs" style={{ color: "var(--text-muted)" }}>
            {filtered.length}
          </span>
          <button
            type="button"
            onClick={() => setPendingDialog({ kind: "create_group" })}
            title={t("sidebar.ctxNewGroup")}
            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <FolderPlus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={openNcxModal}
            title={t("sidebar.importNcx")}
            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <FolderInput className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => openNewConnectionModal()}
            title={t("sidebar.newConnection")}
            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-80 hover:opacity-100"
            style={{ color: "var(--accent)" }}
          >
            <Plus className="h-4 w-4" />
          </button>
        </div>
      </div>

      <div className="p-2.5">
        <div
          className="flex items-center gap-2 rounded-md border px-2.5 py-1.5 transition-colors focus-within:border-[var(--accent)]"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-subtle)",
          }}
        >
          <Search className="h-4 w-4 shrink-0" style={{ color: "var(--text-muted)" }} />
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={t("sidebar.filterPlaceholder")}
            className="w-full bg-transparent text-[13px] outline-none select-text"
            style={{ color: "var(--text-primary)" }}
          />
          {filter.length > 0 && (
            <button
              type="button"
              onClick={() => setFilter("")}
              aria-label={t("sidebar.clearFilter")}
              className="dbcat-icon-btn flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded"
              style={{ color: "var(--text-muted)" }}
            >
              <X className="h-3 w-3" />
            </button>
          )}
        </div>
      </div>

      <div
        className="flex-1 overflow-y-auto px-1.5 pb-3 text-[13px]"
        onContextMenu={openSidebarBlankContextMenu}
      >
        {groupedSections.groups.length === 0 && groupedSections.ungrouped.length === 0 ? (
          <div
            className="mx-1 mt-6 flex flex-col items-center rounded-lg border border-dashed px-4 py-6 text-center"
            style={{ borderColor: "var(--border-strong)", color: "var(--text-muted)" }}
          >
            <DbCatLogo size={40} className="mb-2.5 opacity-90" />
            <p className="text-[13px] font-medium" style={{ color: "var(--text-secondary)" }}>
              {t("sidebar.emptyTitle")}
            </p>
            <p className="mt-1.5 text-xs leading-relaxed">{t("sidebar.emptyDesc")}</p>
            <button
              type="button"
              onClick={() => openNewConnectionModal()}
              className="mt-3 flex cursor-pointer items-center gap-1 rounded px-3 py-1 text-xs font-medium"
              style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("sidebar.newConnection")}
            </button>
          </div>
        ) : (
          <ul className="space-y-0.5">
            {groupedSections.groups.map(({ group, items }) => {
              const isFiltering = filter.trim().length > 0;
              const isCollapsed = !isFiltering && collapsedGroupIds.includes(group.id);
              return (
                <li key={`grp:${group.id}`} className="mb-0.5">
                  <div
                    className="dbcat-row-hover group flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1.5 text-xs font-semibold"
                    style={{ color: "var(--text-secondary)" }}
                    onClick={() => toggleGroupCollapsed(group.id)}
                    onContextMenu={(e) => openGroupContextMenu(e, group.id, group.name)}
                  >
                    {isCollapsed ? (
                      <ChevronRight className="h-3.5 w-3.5 shrink-0 opacity-70" />
                    ) : (
                      <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-70" />
                    )}
                    {isCollapsed ? (
                      <Folder className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--accent)" }} />
                    ) : (
                      <FolderOpen
                        className="h-3.5 w-3.5 shrink-0"
                        style={{ color: "var(--accent)" }}
                      />
                    )}
                    <span className="truncate">{group.name}</span>
                    <span
                      className="ml-auto font-mono text-[10px] font-normal"
                      style={{ color: "var(--text-muted)" }}
                    >
                      {items.length}
                    </span>
                    <div
                      className="hidden items-center gap-0.5 group-hover:flex"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <button
                        type="button"
                        title={t("sidebar.newConnection")}
                        onClick={() => openNewConnectionModal(group.id)}
                        className={iconBtnClass}
                      >
                        <Plus className="h-3 w-3" />
                      </button>
                      <button
                        type="button"
                        title={t("sidebar.ctxRenameGroup")}
                        onClick={() =>
                          setPendingDialog({ kind: "rename_group", groupId: group.id, name: group.name })
                        }
                        className={iconBtnClass}
                      >
                        <Pencil className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                  {!isCollapsed && (
                    <ul
                      className="ml-2.5 space-y-0.5 border-l pl-1"
                      style={{ borderColor: "var(--border-subtle)" }}
                    >
                      {items.length === 0 ? (
                        <li
                          className="px-2 py-1 text-[11px] italic"
                          style={{ color: "var(--text-muted)" }}
                        >
                          {t("sidebar.emptyGroup")}
                        </li>
                      ) : (
                        items.map((conn) => renderConnectionNode(conn))
                      )}
                    </ul>
                  )}
                </li>
              );
            })}
            {groupedSections.groups.length > 0 && groupedSections.ungrouped.length > 0 && (
              <li
                aria-hidden="true"
                className="my-1.5 border-t"
                style={{ borderColor: "var(--border-subtle)" }}
              />
            )}
            {groupedSections.ungrouped.map((conn) => renderConnectionNode(conn))}
          </ul>
        )}
      </div>

      {/* Drag resize handle */}
      <div
        role="separator"
        aria-orientation="vertical"
        onMouseDown={startResize}
        className="absolute top-0 right-0 h-full w-1 cursor-col-resize transition-colors hover:bg-[var(--accent)]/40"
      />

      {ctxMenu && (
        <ContextMenu
          x={ctxMenu.x}
          y={ctxMenu.y}
          items={ctxMenu.items}
          onClose={() => setCtxMenu(null)}
        />
      )}

      {pendingDialog?.kind === "create_group" && (
        <ActionDialog
          title={t("dialog.createGroupTitle")}
          inputLabel={t("dialog.groupNameLabel")}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (groupName) => {
            await saveConnectionGroupAction({ name: groupName });
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "rename_group" && (
        <ActionDialog
          title={t("dialog.renameGroupTitle")}
          inputLabel={t("dialog.groupNameLabel")}
          initialValue={pendingDialog.name}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (groupName) => {
            await saveConnectionGroupAction({ id: pendingDialog.groupId, name: groupName });
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "delete_group" && (
        <ActionDialog
          title={t("dialog.deleteGroupTitle")}
          description={t("dialog.deleteGroupDesc", { name: pendingDialog.name })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await deleteConnectionGroupAction(pendingDialog.groupId);
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "move_conn_group" && (
        <ActionDialog
          title={t("dialog.moveGroupTitle")}
          description={t("dialog.moveGroupDesc", { name: pendingDialog.connName })}
          selectLabel={t("connModal.groupLabel")}
          selectOptions={[
            { value: "", label: t("connModal.ungrouped") },
            ...connectionGroups.map((g) => ({ value: g.id, label: g.name })),
          ]}
          initialSelect={pendingDialog.currentGroupId ?? ""}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (_val, _checked, selectedGroupId) => {
            await moveConnectionToGroupAction(
              pendingDialog.connId,
              selectedGroupId ? selectedGroupId : null,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "delete_conn" && (
        <ActionDialog
          title={t("sidebar.ctxDeleteConnTitle")}
          description={t("sidebar.ctxDeleteConnDesc", { name: pendingDialog.name })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await deleteConnectionAction(pendingDialog.connId);
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "create_db" && (
        <ActionDialog
          title={t("dialog.createDbTitle")}
          inputLabel={t("dialog.createDbNameLabel")}
          selectLabel={
            pendingDialog.dbType === "clickhouse" ||
            pendingDialog.dbType === "mssql" ||
            pendingDialog.dbType === "mongodb"
              ? undefined
              : pendingDialog.dbType === "postgres"
                ? t("dialog.createDbEncodingLabel")
                : t("dialog.createDbCharsetLabel")
          }
          selectOptions={
            pendingDialog.dbType === "clickhouse" ||
            pendingDialog.dbType === "mssql" ||
            pendingDialog.dbType === "mongodb"
              ? undefined
              : pendingDialog.dbType === "postgres"
                ? [
                    { value: "UTF8", label: "UTF8" },
                    { value: "", label: t("dialog.createDbDefaultOption") },
                  ]
                : [
                    { value: "utf8mb4", label: "utf8mb4" },
                    { value: "utf8mb3", label: "utf8mb3" },
                    { value: "latin1", label: "latin1" },
                    { value: "", label: t("dialog.createDbDefaultOption") },
                  ]
          }
          initialSelect={
            pendingDialog.dbType === "clickhouse" ||
            pendingDialog.dbType === "mssql" ||
            pendingDialog.dbType === "mongodb"
              ? ""
              : pendingDialog.dbType === "postgres"
                ? "UTF8"
                : "utf8mb4"
          }
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (dbName, _checked, selectedCharset) => {
            const ok = await createDatabaseAction(
              pendingDialog.connId,
              dbName,
              selectedCharset || null,
            );
            if (ok) {
              setExpanded((prev) => ({ ...prev, [`conn:${pendingDialog.connId}`]: true }));
            }
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "mongo_create_coll" && (
        <ActionDialog
          title={t("mongo.ctxNewCollection")}
          inputLabel={t("mongo.collectionNameLabel")}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (collName) => {
            try {
              await mongoCreateCollection(pendingDialog.connId, pendingDialog.db, collName.trim());
              await loadDatabaseObjects(pendingDialog.connId, pendingDialog.db);
              openMongoTab(pendingDialog.connId, pendingDialog.db, collName.trim(), "documents");
            } catch (err) {
              pushToast("error", formatIpcError(err));
            }
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "drop_db" && (
        <ActionDialog
          title={t("dialog.dropDbTitle")}
          description={t("dialog.dropDbDesc", { name: pendingDialog.db })}
          confirmMatchText={pendingDialog.db}
          confirmMatchPlaceholder={pendingDialog.db}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await dropDatabaseAction(pendingDialog.connId, pendingDialog.db);
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "create_schema" && (
        <ActionDialog
          title={t("dialog.createSchemaTitle")}
          inputLabel={t("dialog.createSchemaNameLabel")}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (schemaName) => {
            const ok = await createSchemaAction(
              pendingDialog.connId,
              pendingDialog.db,
              schemaName,
            );
            if (ok) {
              setExpanded((prev) => ({
                ...prev,
                [`db:${dbCacheKey(pendingDialog.connId, pendingDialog.db)}`]: true,
              }));
            }
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "drop_schema" && (
        <ActionDialog
          title={t("dialog.dropSchemaTitle")}
          description={t("dialog.dropSchemaDesc", { name: pendingDialog.schema })}
          checkboxLabel={
            connections.find((c) => c.id === pendingDialog.connId)?.db_type === "mssql"
              ? undefined
              : t("dialog.dropSchemaCascade")
          }
          initialChecked={false}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (_val, cascade) => {
            await dropSchemaAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.schema,
              cascade,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "redis_flush" && (
        <ActionDialog
          title={t("redis.flushTitle")}
          description={t("redis.flushDesc", { db: pendingDialog.db })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            try {
              await redisFlushDb(pendingDialog.connId, pendingDialog.db);
              await loadRedisDatabases(pendingDialog.connId);
            } catch (err) {
              useWorkbenchStore
                .getState()
                .addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
            }
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "rename" && (
        <ActionDialog
          title={t("dialog.renameTitle")}
          inputLabel={t("dialog.renameLabel")}
          initialValue={pendingDialog.table}
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (newName) => {
            await runTableMaintenanceAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.table,
              { kind: "rename", new_name: newName },
              pendingDialog.schema,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "duplicate" && (
        <ActionDialog
          title={t("dialog.duplicateTitle")}
          inputLabel={t("dialog.duplicateLabel")}
          initialValue={`${pendingDialog.table}_copy`}
          checkboxLabel={t("dialog.duplicateWithData")}
          initialChecked
          onCancel={() => setPendingDialog(null)}
          onConfirm={async (newName, withData) => {
            await runTableMaintenanceAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.table,
              { kind: "duplicate", new_name: newName, with_data: withData },
              pendingDialog.schema,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "truncate" && (
        <ActionDialog
          title={t("dialog.truncateTitle")}
          description={t("dialog.truncateDesc", { table: pendingDialog.table })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await runTableMaintenanceAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.table,
              { kind: "truncate" },
              pendingDialog.schema,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "drop_table" && (
        <ActionDialog
          title={t("dialog.dropTableTitle")}
          description={t("dialog.dropTableDesc", { table: pendingDialog.table })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await runTableMaintenanceAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.table,
              { kind: "drop_table" },
              pendingDialog.schema,
            );
            setPendingDialog(null);
          }}
        />
      )}

      {pendingDialog?.kind === "drop_view" && (
        <ActionDialog
          title={t("dialog.dropViewTitle")}
          description={t("dialog.dropViewDesc", { table: pendingDialog.table })}
          danger
          onCancel={() => setPendingDialog(null)}
          onConfirm={async () => {
            await runTableMaintenanceAction(
              pendingDialog.connId,
              pendingDialog.db,
              pendingDialog.table,
              { kind: "drop_view" },
              pendingDialog.schema,
            );
            setPendingDialog(null);
          }}
        />
      )}
    </aside>
  );
}
