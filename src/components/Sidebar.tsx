import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Columns3,
  Database,
  Eye,
  FileCode2,
  Folder,
  FolderInput,
  KeyRound,
  Layers,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Table2,
  Trash2,
  Unplug,
  X,
} from "lucide-react";
import { ActionDialog, ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { DbCatLogo } from "@/components/DbCatLogo";
import { DbEngineIcon, DbEnginePill } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import { formatIpcError, redisFlushDb } from "@/lib/ipc";
import { dbCacheKey, tableCacheKey, useWorkbenchStore } from "@/store/workbench";

type PendingDialog =
  | { kind: "delete_conn"; connId: string; name: string }
  | { kind: "redis_flush"; connId: string; db: number }
  | { kind: "rename"; connId: string; db: string; schema?: string; table: string }
  | { kind: "duplicate"; connId: string; db: string; schema?: string; table: string }
  | { kind: "truncate"; connId: string; db: string; schema?: string; table: string }
  | { kind: "drop_table"; connId: string; db: string; schema?: string; table: string }
  | { kind: "drop_view"; connId: string; db: string; schema?: string; table: string };

function buildSelectTopSql(dbType: string, table: string, schema?: string): string {
  if (dbType === "postgres") {
    const sEsc = (schema ?? "public").replaceAll('"', '""');
    const tEsc = table.replaceAll('"', '""');
    return `SELECT * FROM "${sEsc}"."${tEsc}" LIMIT 100;\n`;
  }
  if (dbType === "sqlite") {
    const tEsc = table.replaceAll('"', '""');
    return `SELECT * FROM "${tEsc}" LIMIT 100;\n`;
  }
  const escaped = table.replaceAll("`", "``");
  return `SELECT * FROM \`${escaped}\` LIMIT 100;\n`;
}

export function Sidebar() {
  const { t } = useI18n();
  const sidebarWidth = useWorkbenchStore((s) => s.sidebarWidth);
  const setSidebarWidth = useWorkbenchStore((s) => s.setSidebarWidth);
  const connections = useWorkbenchStore((s) => s.connections);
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
  const openErDiagramTab = useWorkbenchStore((s) => s.openErDiagramTab);
  const openMockDataModal = useWorkbenchStore((s) => s.openMockDataModal);
  const openTableTab = useWorkbenchStore((s) => s.openTableTab);
  const openDdlTab = useWorkbenchStore((s) => s.openDdlTab);
  const openCreateTableTab = useWorkbenchStore((s) => s.openCreateTableTab);
  const openDesignTableTab = useWorkbenchStore((s) => s.openDesignTableTab);
  const openExportModal = useWorkbenchStore((s) => s.openExportModal);
  const openImportModal = useWorkbenchStore((s) => s.openImportModal);
  const openNcxModal = useWorkbenchStore((s) => s.openNcxModal);
  const openProcesslistModal = useWorkbenchStore((s) => s.openProcesslistModal);
  const runTableMaintenanceAction = useWorkbenchStore((s) => s.runTableMaintenanceAction);

  const [filter, setFilter] = useState("");
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [loadingNodes, setLoadingNodes] = useState<Record<string, boolean>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );
  const [pendingDialog, setPendingDialog] = useState<PendingDialog | null>(null);
  const cleanupResizeRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      cleanupResizeRef.current?.();
      cleanupResizeRef.current = null;
    };
  }, []);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return connections;
    return connections.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.host.toLowerCase().includes(q) ||
        c.db_type.toLowerCase().includes(q),
    );
  }, [connections, filter]);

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
    const items: ContextMenuItem[] = [
      isConnected
        ? {
            label: t("sidebar.ctxDisconnect"),
            onClick: () => {
              void disconnectAction(conn.id);
              setExpanded((prev) => ({ ...prev, [connKey]: false }));
            },
          }
        : {
            label: t("sidebar.ctxConnect"),
            onClick: () => {
              void withLoading(connKey, async () => {
                const ok = await connectAction(conn.id);
                if (ok) setExpanded((prev) => ({ ...prev, [connKey]: true }));
              });
            },
          },
      ...(isConnected
        ? [
            {
              label: t("sidebar.actionRefresh"),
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
              onClick: () => openRedisTab(conn.id, 0, "console"),
            },
            ...(isConnected
              ? [
                  {
                    label: t("sidebar.ctxRedisInfo"),
                    onClick: () => openRedisTab(conn.id, 0, "info"),
                  },
                ]
              : []),
          ]
        : [
            {
              label: t("sidebar.actionNewQuery"),
              onClick: () => openQueryTab({ connectionId: conn.id }),
            },
          ]),
      ...(isConnected && conn.db_type !== "sqlite"
        ? [
            {
              label: t("sidebar.actionProcesslist"),
              onClick: () => openProcesslistModal(conn.id),
            },
          ]
        : []),
      {
        label: t("sidebar.actionEdit"),
        dividerBefore: true,
        onClick: () => openEditConnectionModal(conn),
      },
      {
        label: t("sidebar.actionDelete"),
        danger: true,
        onClick: () => setPendingDialog({ kind: "delete_conn", connId: conn.id, name: conn.name }),
      },
    ];
    setCtxMenu({ x: e.clientX, y: e.clientY, items });
  };

  const openRedisDbContextMenu = (e: React.MouseEvent, connId: string, dbIndex: number) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        {
          label: t("sidebar.ctxRedisBrowser"),
          onClick: () => openRedisTab(connId, dbIndex, "browser"),
        },
        {
          label: t("sidebar.ctxRedisConsole"),
          onClick: () => openRedisTab(connId, dbIndex, "console"),
        },
        {
          label: t("sidebar.actionRefresh"),
          dividerBefore: true,
          onClick: () => {
            void loadRedisDatabases(connId);
          },
        },
        {
          label: t("sidebar.ctxFlushDb"),
          danger: true,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "redis_flush", connId, db: dbIndex }),
        },
      ],
    });
  };

  const openDbContextMenu = (
    e: React.MouseEvent,
    connId: string,
    db: string,
    isPostgres: boolean,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const cacheKey = dbCacheKey(connId, db, schema);
    const nodeKey = schema ? `sch:${cacheKey}` : `db:${cacheKey}`;
    setCtxMenu({
      x: e.clientX,
      y: e.clientY,
      items: [
        ...(isPostgres && !schema
          ? [
              {
                label: t("sidebar.actionNewQuery"),
                onClick: () => openQueryTab({ connectionId: connId, database: db }),
              },
              {
                label: t("sidebar.actionRefresh"),
                dividerBefore: true,
                onClick: () => {
                  void withLoading(nodeKey, async () => {
                    await loadSchemas(connId, db);
                  });
                },
              },
            ]
          : [
              {
                label: t("sidebar.ctxNewTable"),
                onClick: () => openCreateTableTab(connId, db, schema),
              },
              {
                label: t("sidebar.actionNewQuery"),
                onClick: () => openQueryTab({ connectionId: connId, database: db, schema }),
              },
              {
                label: t("sidebar.ctxExportSqlDump"),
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
                onClick: () =>
                  openSchemaDiffTab({
                    connectionId: connId,
                    database: db,
                    schema,
                  }),
              },
              {
                label: t("sidebar.ctxErDiagram"),
                onClick: () => openErDiagramTab(connId, db, schema),
              },
              {
                label: t("sidebar.actionRefresh"),
                dividerBefore: true,
                onClick: () => {
                  void withLoading(nodeKey, async () => {
                    await loadDatabaseObjects(connId, db, schema);
                  });
                },
              },
            ]),
      ],
    });
  };

  const openTableContextMenu = (
    e: React.MouseEvent,
    connId: string,
    dbType: string,
    db: string,
    table: string,
    isView: boolean,
    schema?: string,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const items: ContextMenuItem[] = [
      {
        label: t("sidebar.ctxOpenData"),
        onClick: () => {
          void openTableTab(connId, db, table, schema);
        },
      },
      ...(!isView
        ? [
            {
              label: t("sidebar.ctxDesignTable"),
              onClick: () => {
                void openDesignTableTab(connId, db, table, schema);
              },
            },
          ]
        : []),
      {
        label: t("sidebar.actionShowDdl"),
        onClick: () => {
          void openDdlTab(connId, db, table, schema);
        },
      },
      {
        label: t("sidebar.actionNewQuery"),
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
        label: t("sidebar.ctxExportData"),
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
      ...(!isView
        ? [
            {
              label: t("sidebar.ctxImportData"),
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
              onClick: () =>
                openMockDataModal({
                  connectionId: connId,
                  database: db,
                  schema,
                  table,
                }),
            },
          ]
        : []),
    ];

    if (!isView) {
      items.push(
        {
          label: t("sidebar.ctxDuplicate"),
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "duplicate", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxRename"),
          onClick: () => setPendingDialog({ kind: "rename", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxTruncate"),
          danger: true,
          dividerBefore: true,
          onClick: () => setPendingDialog({ kind: "truncate", connId, db, schema, table }),
        },
        {
          label: t("sidebar.ctxDropTable"),
          danger: true,
          onClick: () => setPendingDialog({ kind: "drop_table", connId, db, schema, table }),
        },
      );
    } else {
      items.push({
        label: t("sidebar.ctxDropView"),
        danger: true,
        dividerBefore: true,
        onClick: () => setPendingDialog({ kind: "drop_view", connId, db, schema, table }),
      });
    }

    setCtxMenu({ x: e.clientX, y: e.clientY, items });
  };

  const renderObjectFolders = (
    connId: string,
    dbType: string,
    db: string,
    schema?: string,
  ) => {
    const scopeKey = dbCacheKey(connId, db, schema);
    const objs = objectsByDb[scopeKey];
    if (!objs) return null;
    const isPostgres = dbType === "postgres";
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
          onContextMenu={(e) => openDbContextMenu(e, connId, db, isPostgres, schema)}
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
                        void openTableTab(connId, db, tbl.name, schema);
                      }}
                      onContextMenu={(e) =>
                        openTableContextMenu(e, connId, dbType, db, tbl.name, false, schema)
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
                              <div key={col.name} className="flex items-center gap-1.5 px-1.5 py-0.5">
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
                              <div key={idx.name} className="flex items-center gap-1.5 px-1.5 py-0.5">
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
                    className="dbcat-row-hover flex cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 font-mono text-xs"
                    onClick={() => {
                      void openTableTab(connId, db, v.name, schema);
                    }}
                    onContextMenu={(e) =>
                      openTableContextMenu(e, connId, dbType, db, v.name, true, schema)
                    }
                  >
                    <Eye className="h-3 w-3 shrink-0 opacity-70" />
                    <span className="truncate">{v.name}</span>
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
                {objs.routines.map((r) => (
                  <li
                    key={`${r.routine_type}:${r.name}`}
                    className="flex items-center gap-1.5 px-1.5 py-0.5 font-mono text-xs"
                  >
                    <span className="truncate">{r.name}</span>
                    <span className="ml-auto text-[10px]" style={{ color: "var(--text-muted)" }}>
                      {r.routine_type}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}
      </div>
    );
  };

  const iconBtnClass =
    "dbcat-icon-btn flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100";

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
            onClick={openNcxModal}
            title={t("sidebar.importNcx")}
            className="flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-75 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <FolderInput className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={openNewConnectionModal}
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

      <div className="flex-1 overflow-y-auto px-1.5 pb-3 text-[13px]">
        {filtered.length === 0 ? (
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
              onClick={openNewConnectionModal}
              className="mt-3 flex cursor-pointer items-center gap-1 rounded px-3 py-1 text-xs font-medium"
              style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("sidebar.newConnection")}
            </button>
          </div>
        ) : (
          <ul className="space-y-0.5">
            {filtered.map((conn) => {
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
                            onContextMenu={(e) => openRedisDbContextMenu(e, conn.id, rdb.index)}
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
                        const isPostgres = conn.db_type === "postgres";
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
                              onContextMenu={(e) => openDbContextMenu(e, conn.id, db, isPostgres)}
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
                                          openDbContextMenu(e, conn.id, db, true, sch)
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
                                        renderObjectFolders(conn.id, conn.db_type, db, sch)}
                                    </li>
                                  );
                                })}
                              </ul>
                            )}

                            {isDbOpen &&
                              !isPostgres &&
                              renderObjectFolders(conn.id, conn.db_type, db)}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </li>
              );
            })}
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
