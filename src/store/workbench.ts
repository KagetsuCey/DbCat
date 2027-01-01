import { create } from "zustand";
import { type Locale, type MessageKey, detectDefaultLocale, translate } from "@/i18n";
import {
  type AiProfileSummary,
  type AiTaskKind,
  type ColumnInfo,
  type ConnectionGroup,
  type ConnectionSummary,
  type DatabaseObjects,
  type DestructiveWarning,
  type ExplainPlanResponse,
  type IndexInfo,
  type QueryExecutionResponse,
  type QueryHistoryItem,
  type RedisDbInfo,
  type RuntimeInfo,
  type SqlSnippet,
  type TableDesignDraft,
  type TableFilter,
  type TableMaintenanceAction,
  type TablePageResponse,
  type TableSort,
  type VaultStatus,
  analyzeSqlRisks,
  applyTableDesign,
  browseTable,
  cancelQuery,
  clearQueryHistory,
  connectConnection,
  createDatabase,
  createSchema,
  deleteConnection,
  deleteConnectionGroup,
  disconnectConnection,
  dropDatabase,
  dropSchema,
  executeSql,
  explainSql,
  formatIpcError,
  getObjectDefinition,
  getRuntimeInfo,
  getMcpStatus,
  getSettings,
  listAiProfiles,
  getTableDdl,
  getTableDesign,
  getVaultStatus,
  listConnectionGroups,
  listConnections,
  listDatabaseObjects,
  listDatabases,
  listQueryHistory,
  listSchemas,
  listSnippets,
  listTableColumns,
  listTableIndexes,
  lockVault,
  moveConnectionToGroup,
  redisListDatabases,
  saveConnectionGroup,
  setSetting,
  tableMaintenance,
} from "@/lib/ipc";
import {
  type PersistedObjectMeta,
  SESSION_SETTING_KEY,
  sanitizeSession,
  serializeSession,
} from "@/lib/session";
import type { PinnedResultSet } from "@/lib/resultDiff";
import {
  type QueryResultSet,
} from "@/lib/ipc";
import type { SqlParamValue } from "@/lib/sqlParams";

export type ThemeMode = "dark" | "light";
export type AccentPreset = "sky" | "indigo" | "emerald" | "amber" | "rose";
export type BottomPanelTab = "logs" | "history";

export const ACCENT_PRESETS: { id: AccentPreset; darkHex: string; lightHex: string }[] = [
  { id: "sky", darkHex: "#38bdf8", lightHex: "#0284c7" },
  { id: "indigo", darkHex: "#818cf8", lightHex: "#4f46e5" },
  { id: "emerald", darkHex: "#34d399", lightHex: "#059669" },
  { id: "amber", darkHex: "#fbbf24", lightHex: "#d97706" },
  { id: "rose", darkHex: "#fb7185", lightHex: "#e11d48" },
];

export interface ToastItem {
  id: string;
  level: "success" | "info" | "warn" | "error";
  message: string;
}

const VALID_ACCENTS = new Set<string>(ACCENT_PRESETS.map((p) => p.id));
const toastTimers = new Map<string, ReturnType<typeof setTimeout>>();

function clearAllToastTimers() {
  for (const timer of toastTimers.values()) {
    clearTimeout(timer);
  }
  toastTimers.clear();
}

export interface WelcomeTab {
  id: string;
  type: "welcome";
}

export interface QueryTab {
  id: string;
  type: "query";
  queryIndex: number;
  titleOverride?: string;
  connectionId?: string;
  database?: string;
  schema?: string;
  sql: string;
  maxRows: number;
  isRunning: boolean;
  isExplaining?: boolean;
  activeQueryId?: string;
  response?: QueryExecutionResponse;
  explainPlan?: ExplainPlanResponse;
  error?: string;
  activeResultIndex: number;
  filePath?: string;
  savedSql?: string;
  pinnedResults?: PinnedResultSet[];
  objectMeta?: PersistedObjectMeta;
  paramValues?: Record<string, SqlParamValue>;
}

export interface TableTab {
  id: string;
  type: "table";
  connectionId: string;
  database: string;
  schema?: string;
  table: string;
  page: number;
  pageSize: number;
  filters: TableFilter[];
  sort: TableSort | null;
  isLoading: boolean;
  pageData?: TablePageResponse;
  error?: string;
}

export interface DesignerTab {
  id: string;
  type: "designer";
  mode: "create" | "alter";
  connectionId: string;
  database: string;
  schema?: string;
  tableName?: string;
  original: TableDesignDraft | null;
  draft: TableDesignDraft;
  isLoading: boolean;
  isSaving: boolean;
  error?: string;
  savedNotice?: boolean;
}

export interface RedisTab {
  id: string;
  type: "redis";
  connectionId: string;
  dbIndex: number;
  initialView?: "browser" | "console" | "info";
}

export interface MongoTab {
  id: string;
  type: "mongo";
  connectionId: string;
  database: string;
  collection?: string;
  initialView?: "documents" | "aggregate" | "console";
}

export interface SchemaDiffTab {
  id: string;
  type: "schema_diff";
  initialSource?: {
    connectionId: string;
    database: string;
    schema?: string;
  };
}

export interface DataDiffTab {
  id: string;
  type: "data_diff";
  initialSource?: {
    connectionId: string;
    database: string;
    schema?: string;
    table?: string;
  };
}

export interface ErDiagramTab {
  id: string;
  type: "er_diagram";
  connectionId: string;
  database: string;
  schema?: string;
}

export interface MonitorTab {
  id: string;
  type: "monitor";
  connectionId: string;
  initialView?: "overview" | "locks" | "slow_queries";
}

export interface MockDataModalTarget {
  connectionId: string;
  database: string;
  schema?: string;
  table: string;
}

export interface DbSearchModalTarget {
  connectionId?: string;
  database?: string;
  schema?: string;
}

export interface DataTransferModalTarget {
  sourceConnectionId?: string;
  sourceDatabase?: string;
  sourceSchema?: string;
  sourceTable?: string;
  sourceSql?: string;
}

export interface AiAssistantContext {
  task: AiTaskKind;
  queryTabId?: string;
  connectionId?: string;
  database?: string;
  schema?: string;
  dbType?: string;
  sql?: string;
  errorMessage?: string;
  explainText?: string;
  defaultPrompt?: string;
}

export type WorkbenchTab =
  | WelcomeTab
  | QueryTab
  | TableTab
  | DesignerTab
  | RedisTab
  | MongoTab
  | SchemaDiffTab
  | DataDiffTab
  | ErDiagramTab
  | MonitorTab;

export interface LogEntry {
  id: string;
  timestamp: string;
  level: "info" | "warn" | "error";
  key?: MessageKey;
  params?: Record<string, string | number>;
  message?: string;
}

interface ConnectionModalState {
  open: boolean;
  editing: ConnectionSummary | null;
  defaultGroupId?: string | null;
}

export type ExportModalTarget =
  | {
      kind: "table";
      connectionId: string;
      database: string;
      schema?: string;
      table: string;
      filters?: TableFilter[];
      sort?: TableSort | null;
    }
  | {
      kind: "query";
      connectionId: string;
      database?: string;
      schema?: string;
      sql: string;
    }
  | {
      kind: "database";
      connectionId: string;
      database: string;
      schema?: string;
      tables: string[];
    };

export type ImportModalTarget =
  | {
      kind: "table";
      connectionId: string;
      database: string;
      schema?: string;
      table: string;
    }
  | {
      kind: "sql_file";
      connectionId: string;
      database?: string;
      schema?: string;
    };

export function dbCacheKey(connId: string, db: string, schema?: string): string {
  return schema ? `${connId}::${db}::${schema}` : `${connId}::${db}`;
}

export function tableCacheKey(connId: string, db: string, table: string, schema?: string): string {
  return schema ? `${connId}::${db}::${schema}::${table}` : `${connId}::${db}::${table}`;
}

function nowTime(): string {
  return new Date().toTimeString().slice(0, 8);
}

function makeQueryId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return crypto.randomUUID();
  }
  return `q-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

function applyThemeAttr(theme: ThemeMode) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", theme);
  }
}

function applyAccentAttr(accent: AccentPreset) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-accent", accent);
  }
}

function applyLocaleAttr(locale: Locale) {
  if (typeof document !== "undefined") {
    document.documentElement.lang = locale;
  }
}

function createEmptyTableDraft(dbType?: string): TableDesignDraft {
  if (dbType === "postgres") {
    return {
      name: "new_table",
      engine: "PostgreSQL",
      charset: "UTF8",
      collation: "default",
      comment: "",
      columns: [
        {
          original_name: null,
          name: "id",
          column_type: "bigint",
          nullable: false,
          primary_key: true,
          auto_increment: true,
          default_value: null,
          comment: "",
        },
      ],
      indexes: [],
      foreign_keys: [],
    };
  }
  if (dbType === "mssql") {
    return {
      name: "new_table",
      engine: "SQL Server",
      charset: "",
      collation: "",
      comment: "",
      columns: [
        {
          original_name: null,
          name: "id",
          column_type: "INT",
          nullable: false,
          primary_key: true,
          auto_increment: true,
          default_value: null,
          comment: "",
        },
      ],
      indexes: [],
      foreign_keys: [],
    };
  }
  if (dbType === "clickhouse") {
    return {
      name: "new_table",
      engine: "MergeTree()",
      charset: "",
      collation: "",
      comment: "",
      columns: [
        {
          original_name: null,
          name: "id",
          column_type: "UInt64",
          nullable: false,
          primary_key: true,
          auto_increment: false,
          default_value: null,
          comment: "",
        },
      ],
      indexes: [],
      foreign_keys: [],
    };
  }
  if (dbType === "sqlite") {
    return {
      name: "new_table",
      engine: "SQLite",
      charset: "UTF-8",
      collation: "BINARY",
      comment: "",
      columns: [
        {
          original_name: null,
          name: "id",
          column_type: "INTEGER",
          nullable: false,
          primary_key: true,
          auto_increment: true,
          default_value: null,
          comment: "",
        },
      ],
      indexes: [],
      foreign_keys: [],
    };
  }
  return {
    name: "new_table",
    engine: "InnoDB",
    charset: "utf8mb4",
    collation: "utf8mb4_unicode_ci",
    comment: "",
    columns: [
      {
        original_name: null,
        name: "id",
        column_type: "BIGINT",
        nullable: false,
        primary_key: true,
        auto_increment: true,
        default_value: null,
        comment: "",
      },
    ],
    indexes: [],
    foreign_keys: [],
  };
}

const initialLocale = detectDefaultLocale();
applyLocaleAttr(initialLocale);

let hydrateInFlight = false;

interface PendingDestructiveState {
  tabId: string;
  sql: string;
  connectionName: string;
  colorTag: string | null;
  warnings: DestructiveWarning[];
}

interface WorkbenchState {
  theme: ThemeMode;
  accent: AccentPreset;
  locale: Locale;
  toasts: ToastItem[];
  sidebarWidth: number;
  sidebarCollapsed: boolean;
  bottomPanelHeight: number;
  bottomPanelOpen: boolean;
  bottomPanelTab: BottomPanelTab;
  tabs: WorkbenchTab[];
  activeTabId: string;
  runtimeInfo: RuntimeInfo | null;
  vaultStatus: VaultStatus | null;
  securityModalOpen: boolean;
  taskProfilesModalOpen: boolean;
  taskProfileDraft: { kind: "export_table" | "export_query" | "export_sql_dump" | "schema_diff" | "data_diff" | "pipeline"; name?: string; config?: Record<string, unknown> } | null;
  usersModalConnectionId: string | null;
  workspaceBundleModalOpen: boolean;
  pendingDestructive: PendingDestructiveState | null;
  connectionGroups: ConnectionGroup[];
  collapsedGroupIds: string[];
  connections: ConnectionSummary[];
  sessionRestored: boolean;
  connectedIds: Record<string, { serverVersion: string }>;
  databasesByConn: Record<string, string[]>;
  redisDbsByConn: Record<string, RedisDbInfo[]>;
  schemasByDb: Record<string, string[]>;
  objectsByDb: Record<string, DatabaseObjects>;
  columnsByTable: Record<string, ColumnInfo[]>;
  indexesByTable: Record<string, IndexInfo[]>;
  connectionModal: ConnectionModalState;
  exportModal: ExportModalTarget | null;
  importModal: ImportModalTarget | null;
  mockDataModal: MockDataModalTarget | null;
  dbSearchModal: DbSearchModalTarget | null;
  dataTransferModal: DataTransferModalTarget | null;
  mcpModalOpen: boolean;
  mcpRunning: boolean;
  aiSettingsModalOpen: boolean;
  aiSidebarOpen: boolean;
  aiAssistantModal: AiAssistantContext | null;
  aiProfiles: AiProfileSummary[];
  ncxModalOpen: boolean;
  snippets: SqlSnippet[];
  snippetsModalOpen: boolean;
  snippetsInitialSql: string | null;
  commandPaletteOpen: boolean;
  processlistConnId: string | null;
  queryHistory: QueryHistoryItem[];
  logs: LogEntry[];
  queryCounter: number;
  hydrated: boolean;

  hydrate: () => Promise<void>;
  loadUnlockedData: () => Promise<void>;
  refreshVaultStatus: () => Promise<void>;
  lockVaultAction: () => Promise<void>;
  openSecurityModal: () => void;
  closeSecurityModal: () => void;
  openTaskProfilesModal: (draft?: { kind: "export_table" | "export_query" | "export_sql_dump" | "schema_diff" | "data_diff" | "pipeline"; name?: string; config?: Record<string, unknown> } | null) => void;
  closeTaskProfilesModal: () => void;
  openUsersModal: (connectionId: string) => void;
  closeUsersModal: () => void;
  openWorkspaceBundleModal: () => void;
  closeWorkspaceBundleModal: () => void;
  openDbSearchModal: (target?: DbSearchModalTarget) => void;
  closeDbSearchModal: () => void;
  openDataTransferModal: (target?: DataTransferModalTarget) => void;
  closeDataTransferModal: () => void;
  cancelPendingDestructive: () => void;
  confirmPendingDestructive: () => Promise<void>;
  setTheme: (theme: ThemeMode) => Promise<void>;
  toggleTheme: () => Promise<void>;
  setAccent: (accent: AccentPreset) => Promise<void>;
  pushToast: (level: ToastItem["level"], message: string, durationMs?: number) => void;
  dismissToast: (id: string) => void;
  setLocale: (locale: Locale) => Promise<void>;
  toggleLocale: () => Promise<void>;
  setSidebarWidth: (width: number) => void;
  toggleSidebar: () => void;
  setBottomPanelHeight: (height: number) => void;
  toggleBottomPanel: () => void;
  setBottomPanelTab: (tab: BottomPanelTab) => void;

  openNewConnectionModal: (defaultGroupId?: string | null) => void;
  openEditConnectionModal: (conn: ConnectionSummary) => void;
  closeConnectionModal: () => void;
  refreshConnectionGroups: () => Promise<void>;
  saveConnectionGroupAction: (input: {
    id?: string | null;
    name: string;
  }) => Promise<ConnectionGroup | null>;
  deleteConnectionGroupAction: (id: string) => Promise<void>;
  moveConnectionToGroupAction: (connectionId: string, groupId: string | null) => Promise<void>;
  toggleGroupCollapsed: (groupId: string) => void;
  openExportModal: (target: ExportModalTarget) => void;
  closeExportModal: () => void;
  openImportModal: (target: ImportModalTarget) => void;
  closeImportModal: () => void;
  openMockDataModal: (target: MockDataModalTarget) => void;
  closeMockDataModal: () => void;
  openMcpModal: () => void;
  closeMcpModal: () => void;
  setMcpRunning: (running: boolean) => void;
  refreshMcpStatus: () => Promise<void>;
  openAiSettingsModal: () => void;
  closeAiSettingsModal: () => void;
  toggleAiSidebar: () => void;
  openAiSidebar: () => void;
  closeAiSidebar: () => void;
  openAiAssistantModal: (ctx: AiAssistantContext) => void;
  closeAiAssistantModal: () => void;
  setAiProfiles: (profiles: AiProfileSummary[]) => void;
  refreshAiProfiles: () => Promise<void>;
  openNcxModal: () => void;
  closeNcxModal: () => void;
  refreshSnippets: () => Promise<void>;
  openSnippetsModal: (initialSql?: string | null) => void;
  closeSnippetsModal: () => void;
  insertSqlIntoActiveQuery: (sql: string) => void;
  openCommandPalette: () => void;
  closeCommandPalette: () => void;
  openProcesslistModal: (connId?: string) => void;
  closeProcesslistModal: () => void;
  refreshConnections: () => Promise<void>;
  deleteConnectionAction: (id: string) => Promise<void>;
  connectAction: (id: string) => Promise<boolean>;
  disconnectAction: (id: string) => Promise<void>;
  loadDatabases: (connId: string) => Promise<string[]>;
  loadRedisDatabases: (connId: string) => Promise<RedisDbInfo[]>;
  loadSchemas: (connId: string, db: string) => Promise<string[]>;
  loadDatabaseObjects: (connId: string, db: string, schema?: string) => Promise<DatabaseObjects | null>;
  loadTableSchema: (connId: string, db: string, table: string, schema?: string) => Promise<void>;
  createDatabaseAction: (
    connId: string,
    name: string,
    charset?: string | null,
    collation?: string | null,
  ) => Promise<boolean>;
  dropDatabaseAction: (connId: string, db: string) => Promise<boolean>;
  createSchemaAction: (connId: string, db: string, schema: string) => Promise<boolean>;
  dropSchemaAction: (
    connId: string,
    db: string,
    schema: string,
    cascade: boolean,
  ) => Promise<boolean>;

  openRedisTab: (
    connectionId: string,
    dbIndex: number,
    initialView?: "browser" | "console" | "info",
  ) => void;
  openMongoTab: (
    connectionId: string,
    database: string,
    collection?: string,
    initialView?: "documents" | "aggregate" | "console",
  ) => void;
  openSchemaDiffTab: (initialSource?: {
    connectionId: string;
    database: string;
    schema?: string;
  }) => void;
  openDataDiffTab: (initialSource?: {
    connectionId: string;
    database: string;
    schema?: string;
    table?: string;
  }) => void;
  openErDiagramTab: (connectionId: string, database: string, schema?: string) => void;
  openMonitorTab: (
    connectionId?: string,
    initialView?: "overview" | "locks" | "slow_queries",
  ) => void;
  openQueryTab: (opts?: {
    connectionId?: string;
    database?: string;
    schema?: string;
    initialSql?: string;
    titleOverride?: string;
    filePath?: string;
    savedSql?: string;
    objectMeta?: PersistedObjectMeta;
  }) => void;
  openSqlFileTab: (path: string, content: string) => void;
  markQueryTabSaved: (tabId: string, path: string, savedSql: string) => void;
  pinQueryResult: (tabId: string, result: QueryResultSet, sql?: string) => void;
  unpinQueryResult: (tabId: string, pinId: string) => void;
  openObjectDefinitionTab: (
    connectionId: string,
    database: string,
    objectType: "view" | "procedure" | "function" | "trigger" | "table",
    name: string,
    schema?: string,
  ) => Promise<void>;
  setQueryTabParamValues: (tabId: string, values: Record<string, SqlParamValue>) => void;
  openTableTab: (connectionId: string, database: string, table: string, schema?: string) => Promise<void>;
  loadTablePage: (
    tabId: string,
    page?: number,
    pageSize?: number,
    filtersOverride?: TableFilter[],
    sortOverride?: TableSort | null,
  ) => Promise<void>;
  setTableFilters: (tabId: string, filters: TableFilter[]) => Promise<void>;
  toggleTableSort: (tabId: string, column: string) => Promise<void>;
  openCreateTableTab: (connectionId: string, database: string, schema?: string) => void;
  openDesignTableTab: (connectionId: string, database: string, table: string, schema?: string) => Promise<void>;
  updateDesignerDraft: (tabId: string, draft: TableDesignDraft) => void;
  saveDesignerTab: (tabId: string) => Promise<void>;
  runTableMaintenanceAction: (
    connectionId: string,
    database: string,
    table: string,
    action: TableMaintenanceAction,
    schema?: string,
  ) => Promise<boolean>;

  openDdlTab: (connectionId: string, database: string, table: string, schema?: string) => Promise<void>;
  closeTab: (id: string) => void;
  closeOtherTabs: (keepId: string) => void;
  closeTabsToRight: (id: string) => void;
  closeAllTabs: () => void;
  duplicateTab: (id: string) => void;
  setActiveTab: (id: string) => void;
  updateQueryTab: (
    id: string,
    patch: Partial<
      Pick<QueryTab, "connectionId" | "database" | "schema" | "sql" | "maxRows" | "activeResultIndex">
    >,
  ) => void;
  runQueryInTab: (
    tabId: string,
    sqlOverride?: string,
    confirmDestructive?: boolean,
  ) => Promise<void>;
  explainQueryInTab: (tabId: string, sqlOverride?: string) => Promise<void>;
  cancelQueryInTab: (tabId: string) => Promise<void>;

  refreshQueryHistory: () => Promise<void>;
  clearQueryHistoryAction: () => Promise<void>;
  addLog: (level: LogEntry["level"], message: string) => void;
  addLogKey: (
    level: LogEntry["level"],
    key: MessageKey,
    params?: Record<string, string | number>,
  ) => void;
  clearLogs: () => void;
}

export const useWorkbenchStore = create<WorkbenchState>((set, get) => ({
  theme: "dark",
  accent: "sky",
  locale: initialLocale,
  toasts: [],
  sidebarWidth: 290,
  sidebarCollapsed: false,
  bottomPanelHeight: 200,
  bottomPanelOpen: true,
  bottomPanelTab: "logs",
  tabs: [{ id: "welcome", type: "welcome" }],
  activeTabId: "welcome",
  runtimeInfo: null,
  vaultStatus: null,
  securityModalOpen: false,
  taskProfilesModalOpen: false,
  taskProfileDraft: null,
  usersModalConnectionId: null,
  workspaceBundleModalOpen: false,
  pendingDestructive: null,
  connectionGroups: [],
  collapsedGroupIds: [],
  connections: [],
  sessionRestored: false,
  connectedIds: {},
  databasesByConn: {},
  redisDbsByConn: {},
  schemasByDb: {},
  objectsByDb: {},
  columnsByTable: {},
  indexesByTable: {},
  connectionModal: { open: false, editing: null, defaultGroupId: null },
  exportModal: null,
  importModal: null,
  mockDataModal: null,
  dbSearchModal: null,
  dataTransferModal: null,
  mcpModalOpen: false,
  mcpRunning: false,
  aiSettingsModalOpen: false,
  aiSidebarOpen: false,
  aiAssistantModal: null,
  aiProfiles: [],
  ncxModalOpen: false,
  snippets: [],
  snippetsModalOpen: false,
  snippetsInitialSql: null,
  commandPaletteOpen: false,
  processlistConnId: null,
  queryHistory: [],
  logs: [
    {
      id: "boot-1",
      timestamp: nowTime(),
      level: "info",
      key: "logs.boot",
    },
  ],
  queryCounter: 1,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated || hydrateInFlight) return;
    hydrateInFlight = true;
    try {
      const [info, vaultStatus, settings] = await Promise.all([
        getRuntimeInfo(),
        getVaultStatus(),
        getSettings(),
      ]);

      const nextTheme: ThemeMode = settings.theme === "light" ? "light" : "dark";
      const nextAccent: AccentPreset =
        settings.accent && VALID_ACCENTS.has(settings.accent)
          ? (settings.accent as AccentPreset)
          : "sky";
      const nextLocale: Locale =
        settings.locale === "zh-CN" || settings.locale === "en-US"
          ? settings.locale
          : get().locale;

      applyThemeAttr(nextTheme);
      applyAccentAttr(nextAccent);
      applyLocaleAttr(nextLocale);

      const [connections, connectionGroups, history, snippets] = vaultStatus.is_locked
        ? [[], [], [], []]
        : await Promise.all([
            listConnections(),
            listConnectionGroups(),
            listQueryHistory(null, 100),
            listSnippets(),
          ]);

      const restored = vaultStatus.is_locked
        ? null
        : sanitizeSession(
            settings[SESSION_SETTING_KEY],
            new Set(connections.map((c) => c.id)),
            new Set(connectionGroups.map((g) => g.id)),
          );

      set((state) => ({
        runtimeInfo: info,
        vaultStatus,
        connections,
        connectionGroups,
        queryHistory: history,
        snippets,
        theme: nextTheme,
        accent: nextAccent,
        locale: nextLocale,
        hydrated: true,
        sessionRestored: !vaultStatus.is_locked,
        ...(restored
          ? {
              tabs: restored.tabs,
              activeTabId: restored.activeTabId,
              queryCounter: restored.queryCounter,
              sidebarCollapsed: restored.sidebarCollapsed,
              sidebarWidth: restored.sidebarWidth,
              bottomPanelOpen: restored.bottomPanelOpen,
              bottomPanelHeight: restored.bottomPanelHeight,
              bottomPanelTab: restored.bottomPanelTab,
              collapsedGroupIds: restored.collapsedGroupIds,
            }
          : {}),
        logs: [
          ...state.logs,
          {
            id: `hydrate-${Date.now()}`,
            timestamp: nowTime(),
            level: "info",
            key: "logs.dataDirReady",
            params: { dir: info.data_dir },
          },
          {
            id: `drivers-${Date.now()}`,
            timestamp: nowTime(),
            level: "info",
            key: "logs.driversRegistered",
            params: { drivers: info.supported_drivers.join(", ") },
          },
        ],
      }));
      if (!vaultStatus.is_locked) {
        lastPersistedSnapshotKey = makeSessionSignature(get());
        void get().refreshMcpStatus();
        void get().refreshAiProfiles();
      }
    } catch (err) {
      get().addLogKey("error", "logs.hydrateFailed", { error: formatIpcError(err) });
    } finally {
      hydrateInFlight = false;
    }
  },

  loadUnlockedData: async () => {
    try {
      const [settings, connections, connectionGroups, history, snippets] = await Promise.all([
        getSettings(),
        listConnections(),
        listConnectionGroups(),
        listQueryHistory(null, 100),
        listSnippets(),
      ]);
      const restored = sanitizeSession(
        settings[SESSION_SETTING_KEY],
        new Set(connections.map((c) => c.id)),
        new Set(connectionGroups.map((g) => g.id)),
      );
      set({
        connections,
        connectionGroups,
        queryHistory: history,
        snippets,
        sessionRestored: true,
        ...(restored
          ? {
              tabs: restored.tabs,
              activeTabId: restored.activeTabId,
              queryCounter: restored.queryCounter,
              sidebarCollapsed: restored.sidebarCollapsed,
              sidebarWidth: restored.sidebarWidth,
              bottomPanelOpen: restored.bottomPanelOpen,
              bottomPanelHeight: restored.bottomPanelHeight,
              bottomPanelTab: restored.bottomPanelTab,
              collapsedGroupIds: restored.collapsedGroupIds,
            }
          : {}),
      });
      lastPersistedSnapshotKey = makeSessionSignature(get());
      void get().refreshMcpStatus();
      void get().refreshAiProfiles();
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  refreshVaultStatus: async () => {
    try {
      const [vaultStatus, runtimeInfo] = await Promise.all([getVaultStatus(), getRuntimeInfo()]);
      if (vaultStatus.is_locked) {
        clearAllToastTimers();
        cancelSessionPersistTimer();
        set({
          vaultStatus,
          runtimeInfo,
          toasts: [],
          sessionRestored: false,
          connections: [],
          connectionGroups: [],
          connectedIds: {},
          databasesByConn: {},
          redisDbsByConn: {},
          schemasByDb: {},
          objectsByDb: {},
          columnsByTable: {},
          indexesByTable: {},
          tabs: [{ id: "welcome", type: "welcome" }],
          activeTabId: "welcome",
          snippets: [],
          queryHistory: [],
          aiProfiles: [],
          pendingDestructive: null,
          exportModal: null,
          importModal: null,
          mockDataModal: null,
          dbSearchModal: null,
          dataTransferModal: null,
          aiAssistantModal: null,
          processlistConnId: null,
          usersModalConnectionId: null,
        });
      } else {
        set({ vaultStatus, runtimeInfo });
      }
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  lockVaultAction: async () => {
    try {
      flushWorkspaceSession();
      await lockVault();
      await get().refreshVaultStatus();
    } catch (err) {
      get().pushToast("error", formatIpcError(err), 4500);
    }
  },

  openSecurityModal: () => set({ securityModalOpen: true }),
  closeSecurityModal: () => set({ securityModalOpen: false }),
  openTaskProfilesModal: (draft = null) =>
    set({ taskProfilesModalOpen: true, taskProfileDraft: draft }),
  closeTaskProfilesModal: () => set({ taskProfilesModalOpen: false, taskProfileDraft: null }),
  openUsersModal: (connectionId) => set({ usersModalConnectionId: connectionId }),
  closeUsersModal: () => set({ usersModalConnectionId: null }),
  openWorkspaceBundleModal: () => set({ workspaceBundleModalOpen: true }),
  closeWorkspaceBundleModal: () => set({ workspaceBundleModalOpen: false }),
  openDbSearchModal: (target = {}) => set({ dbSearchModal: target }),
  closeDbSearchModal: () => set({ dbSearchModal: null }),
  openDataTransferModal: (target = {}) => set({ dataTransferModal: target }),
  closeDataTransferModal: () => set({ dataTransferModal: null }),
  cancelPendingDestructive: () => set({ pendingDestructive: null }),
  confirmPendingDestructive: async () => {
    const pending = get().pendingDestructive;
    if (!pending) return;
    set({ pendingDestructive: null });
    await get().runQueryInTab(pending.tabId, pending.sql, true);
  },

  setTheme: async (theme) => {
    applyThemeAttr(theme);
    set({ theme });
    try {
      await setSetting("theme", theme);
    } catch (err) {
      get().addLogKey("warn", "logs.themePersistFailed", { error: formatIpcError(err) });
    }
  },

  toggleTheme: async () => {
    await get().setTheme(get().theme === "dark" ? "light" : "dark");
  },

  setAccent: async (accent) => {
    applyAccentAttr(accent);
    set({ accent });
    try {
      await setSetting("accent", accent);
    } catch (err) {
      get().addLogKey("warn", "logs.themePersistFailed", { error: formatIpcError(err) });
    }
  },

  pushToast: (level, message, durationMs = 3200) => {
    const id = `toast-${Date.now()}-${Math.random().toString(16).slice(2)}`;
    set((state) => {
      const next = [...state.toasts, { id, level, message }];
      if (next.length > 4) {
        const evicted = next.splice(0, next.length - 4);
        for (const item of evicted) {
          const t = toastTimers.get(item.id);
          if (t) {
            clearTimeout(t);
            toastTimers.delete(item.id);
          }
        }
      }
      return { toasts: next };
    });
    if (durationMs > 0) {
      const timer = setTimeout(() => {
        toastTimers.delete(id);
        set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) }));
      }, durationMs);
      toastTimers.set(id, timer);
    }
  },

  dismissToast: (id) => {
    const timer = toastTimers.get(id);
    if (timer) {
      clearTimeout(timer);
      toastTimers.delete(id);
    }
    set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) }));
  },

  setLocale: async (locale) => {
    applyLocaleAttr(locale);
    set({ locale });
    try {
      await setSetting("locale", locale);
    } catch (err) {
      get().addLogKey("warn", "logs.localePersistFailed", { error: formatIpcError(err) });
    }
  },

  toggleLocale: async () => {
    await get().setLocale(get().locale === "zh-CN" ? "en-US" : "zh-CN");
  },

  setSidebarWidth: (width) => set({ sidebarWidth: Math.max(220, Math.min(540, width)) }),
  toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
  setBottomPanelHeight: (height) => set({ bottomPanelHeight: Math.max(120, Math.min(460, height)) }),
  toggleBottomPanel: () => set((s) => ({ bottomPanelOpen: !s.bottomPanelOpen })),
  setBottomPanelTab: (tab) => {
    set({ bottomPanelTab: tab, bottomPanelOpen: true });
    if (tab === "history") void get().refreshQueryHistory();
  },

  openNewConnectionModal: (defaultGroupId = null) =>
    set({ connectionModal: { open: true, editing: null, defaultGroupId } }),
  openEditConnectionModal: (conn) =>
    set({ connectionModal: { open: true, editing: conn, defaultGroupId: conn.group_id } }),
  closeConnectionModal: () =>
    set({ connectionModal: { open: false, editing: null, defaultGroupId: null } }),

  refreshConnectionGroups: async () => {
    try {
      const connectionGroups = await listConnectionGroups();
      set({ connectionGroups });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  saveConnectionGroupAction: async (input) => {
    const trimmed = input.name.trim();
    if (!trimmed) return null;
    try {
      const saved = await saveConnectionGroup({ id: input.id ?? null, name: trimmed });
      await get().refreshConnectionGroups();
      get().pushToast(
        "success",
        translate(
          get().locale,
          input.id ? "toast.groupRenamed" : "toast.groupCreated",
          { name: saved.name },
        ),
      );
      return saved;
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4200);
      return null;
    }
  },

  deleteConnectionGroupAction: async (id) => {
    const grp = get().connectionGroups.find((g) => g.id === id);
    try {
      await deleteConnectionGroup(id);
      set((state) => ({
        connectionGroups: state.connectionGroups.filter((g) => g.id !== id),
        collapsedGroupIds: state.collapsedGroupIds.filter((gid) => gid !== id),
        connections: state.connections.map((c) =>
          c.group_id === id ? { ...c, group_id: null } : c,
        ),
      }));
      get().pushToast(
        "info",
        translate(get().locale, "toast.groupDeleted", { name: grp?.name ?? id }),
      );
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4200);
    }
  },

  moveConnectionToGroupAction: async (connectionId, groupId) => {
    try {
      const updated = await moveConnectionToGroup(connectionId, groupId);
      set((state) => ({
        connections: state.connections.map((c) => (c.id === connectionId ? updated : c)),
      }));
      const targetGroup = groupId
        ? get().connectionGroups.find((g) => g.id === groupId)?.name
        : undefined;
      get().pushToast(
        "success",
        targetGroup
          ? translate(get().locale, "toast.connMovedToGroup", {
              name: updated.name,
              group: targetGroup,
            })
          : translate(get().locale, "toast.connRemovedFromGroup", { name: updated.name }),
      );
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4200);
    }
  },

  toggleGroupCollapsed: (groupId) => {
    set((state) => {
      const exists = state.collapsedGroupIds.includes(groupId);
      return {
        collapsedGroupIds: exists
          ? state.collapsedGroupIds.filter((id) => id !== groupId)
          : [...state.collapsedGroupIds, groupId],
      };
    });
  },
  openExportModal: (target) => set({ exportModal: target }),
  closeExportModal: () => set({ exportModal: null }),
  openImportModal: (target) => set({ importModal: target }),
  closeImportModal: () => set({ importModal: null }),
  openMockDataModal: (target) => set({ mockDataModal: target }),
  closeMockDataModal: () => set({ mockDataModal: null }),
  openMcpModal: () => set({ mcpModalOpen: true }),
  closeMcpModal: () => set({ mcpModalOpen: false }),
  setMcpRunning: (running) => set({ mcpRunning: running }),
  refreshMcpStatus: async () => {
    try {
      const st = await getMcpStatus();
      set({ mcpRunning: st.running });
    } catch {
      set({ mcpRunning: false });
    }
  },
  openAiSettingsModal: () => set({ aiSettingsModalOpen: true }),
  closeAiSettingsModal: () => set({ aiSettingsModalOpen: false }),
  toggleAiSidebar: () => set((s) => ({ aiSidebarOpen: !s.aiSidebarOpen })),
  openAiSidebar: () => set({ aiSidebarOpen: true }),
  closeAiSidebar: () => set({ aiSidebarOpen: false }),
  openAiAssistantModal: (ctx) => set({ aiAssistantModal: ctx }),
  closeAiAssistantModal: () => set({ aiAssistantModal: null }),
  setAiProfiles: (profiles) => set({ aiProfiles: profiles }),
  refreshAiProfiles: async () => {
    try {
      const list = await listAiProfiles();
      set({ aiProfiles: list });
    } catch {
      // ignore when locked
    }
  },
  openNcxModal: () => set({ ncxModalOpen: true }),
  closeNcxModal: () => set({ ncxModalOpen: false }),

  refreshSnippets: async () => {
    try {
      const snippets = await listSnippets();
      set({ snippets });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  openSnippetsModal: (initialSql = null) =>
    set({ snippetsModalOpen: true, snippetsInitialSql: initialSql }),
  closeSnippetsModal: () => set({ snippetsModalOpen: false, snippetsInitialSql: null }),

  insertSqlIntoActiveQuery: (sql) => {
    const active = get().tabs.find((t): t is QueryTab => t.id === get().activeTabId && t.type === "query");
    if (active) {
      const sep = active.sql.trim().length > 0 ? "\n\n" : "";
      get().updateQueryTab(active.id, { sql: `${active.sql}${sep}${sql}` });
    } else {
      get().openQueryTab({ initialSql: sql });
    }
  },

  openCommandPalette: () => set({ commandPaletteOpen: true }),
  closeCommandPalette: () => set({ commandPaletteOpen: false }),

  openProcesslistModal: (connId) => {
    const serverConns = get().connections.filter((c) => c.db_type !== "sqlite");
    const connectedServer = Object.keys(get().connectedIds).find((id) =>
      serverConns.some((c) => c.id === id),
    );
    const requested = connId && serverConns.some((c) => c.id === connId) ? connId : undefined;
    const fallback = requested ?? connectedServer ?? serverConns[0]?.id ?? "";
    set({ processlistConnId: fallback });
  },
  closeProcesslistModal: () => set({ processlistConnId: null }),

  refreshConnections: async () => {
    try {
      const [connections, connectionGroups] = await Promise.all([
        listConnections(),
        listConnectionGroups(),
      ]);
      set({ connections, connectionGroups });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  deleteConnectionAction: async (id) => {
    const conn = get().connections.find((c) => c.id === id);
    try {
      await deleteConnection(id);
      set((state) => {
        const nextConnected = { ...state.connectedIds };
        delete nextConnected[id];
        const nextDbs = { ...state.databasesByConn };
        delete nextDbs[id];
        const nextRedisDbs = { ...state.redisDbsByConn };
        delete nextRedisDbs[id];
        const nextSchemas = Object.fromEntries(
          Object.entries(state.schemasByDb).filter(([k]) => !k.startsWith(`${id}::`)),
        );
        const nextObjs = Object.fromEntries(
          Object.entries(state.objectsByDb).filter(([k]) => !k.startsWith(`${id}::`)),
        );
        const nextCols = Object.fromEntries(
          Object.entries(state.columnsByTable).filter(([k]) => !k.startsWith(`${id}::`)),
        );
        const nextIdxs = Object.fromEntries(
          Object.entries(state.indexesByTable).filter(([k]) => !k.startsWith(`${id}::`)),
        );
        const prunedTabs: WorkbenchTab[] = state.tabs
          .filter((t) => {
            if (
              t.type === "table" ||
              t.type === "designer" ||
              t.type === "redis" ||
              t.type === "mongo" ||
              t.type === "er_diagram"
            ) {
              return t.connectionId !== id;
            }
            return true;
          })
          .map((t) => {
            if (t.type === "query" && t.connectionId === id) {
              return {
                ...t,
                connectionId: undefined,
                database: undefined,
                schema: undefined,
                objectMeta: undefined,
              };
            }
            if (
              (t.type === "schema_diff" || t.type === "data_diff") &&
              t.initialSource?.connectionId === id
            ) {
              return { ...t, initialSource: undefined };
            }
            return t;
          });
        const finalTabs: WorkbenchTab[] =
          prunedTabs.length > 0 ? prunedTabs : [{ id: "welcome", type: "welcome" }];
        const activeOk = finalTabs.some((t) => t.id === state.activeTabId);
        return {
          connections: state.connections.filter((c) => c.id !== id),
          connectedIds: nextConnected,
          databasesByConn: nextDbs,
          redisDbsByConn: nextRedisDbs,
          schemasByDb: nextSchemas,
          objectsByDb: nextObjs,
          columnsByTable: nextCols,
          indexesByTable: nextIdxs,
          tabs: finalTabs,
          activeTabId: activeOk ? state.activeTabId : finalTabs[0].id,
        };
      });
      get().addLogKey("info", "logs.connectionDeleted", { name: conn?.name ?? id });
      get().pushToast("info", translate(get().locale, "toast.connDeleted"));
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  connectAction: async (id) => {
    const conn = get().connections.find((c) => c.id === id);
    try {
      const ping = await connectConnection(id);
      set((state) => ({
        connectedIds: {
          ...state.connectedIds,
          [id]: { serverVersion: ping.server_version },
        },
      }));
      get().addLogKey("info", "logs.connected", {
        name: conn?.name ?? id,
        version: ping.server_version,
        ms: ping.latency_ms,
      });
      get().pushToast(
        "success",
        translate(get().locale, "toast.connected", { name: conn?.name ?? id }),
      );
      if (conn?.db_type === "redis") {
        await get().loadRedisDatabases(id);
      } else {
        await get().loadDatabases(id);
      }
      return true;
    } catch (err) {
      const errMsg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: errMsg });
      get().pushToast(
        "error",
        translate(get().locale, "toast.connectFailed", { error: errMsg }),
        4800,
      );
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  disconnectAction: async (id) => {
    const conn = get().connections.find((c) => c.id === id);
    try {
      await disconnectConnection(id);
      set((state) => {
        const nextConnected = { ...state.connectedIds };
        delete nextConnected[id];
        return { connectedIds: nextConnected };
      });
      get().addLogKey("info", "logs.disconnected", { name: conn?.name ?? id });
      get().pushToast(
        "info",
        translate(get().locale, "toast.disconnected", { name: conn?.name ?? id }),
      );
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  loadDatabases: async (connId) => {
    try {
      const dbs = await listDatabases(connId);
      set((state) => ({
        databasesByConn: { ...state.databasesByConn, [connId]: dbs },
      }));
      return dbs;
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      return [];
    }
  },

  loadRedisDatabases: async (connId) => {
    try {
      const infoList = await redisListDatabases(connId);
      set((state) => ({
        redisDbsByConn: { ...state.redisDbsByConn, [connId]: infoList },
        databasesByConn: {
          ...state.databasesByConn,
          [connId]: infoList.map((d) => d.name),
        },
      }));
      return infoList;
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      return [];
    }
  },

  loadSchemas: async (connId, db) => {
    try {
      const schemas = await listSchemas(connId, db);
      set((state) => ({
        schemasByDb: { ...state.schemasByDb, [dbCacheKey(connId, db)]: schemas },
      }));
      return schemas;
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      return [];
    }
  },

  loadDatabaseObjects: async (connId, db, schema) => {
    try {
      const objs = await listDatabaseObjects(connId, db, schema ?? null);
      set((state) => ({
        objectsByDb: { ...state.objectsByDb, [dbCacheKey(connId, db, schema)]: objs },
      }));
      return objs;
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      return null;
    }
  },

  loadTableSchema: async (connId, db, table, schema) => {
    try {
      const [cols, idxs] = await Promise.all([
        listTableColumns(connId, db, table, schema ?? null),
        listTableIndexes(connId, db, table, schema ?? null),
      ]);
      const key = tableCacheKey(connId, db, table, schema);
      set((state) => ({
        columnsByTable: { ...state.columnsByTable, [key]: cols },
        indexesByTable: { ...state.indexesByTable, [key]: idxs },
      }));
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  openRedisTab: (connectionId, dbIndex, initialView = "browser") => {
    const existing = get().tabs.find(
      (t): t is RedisTab =>
        t.type === "redis" && t.connectionId === connectionId && t.dbIndex === dbIndex,
    );
    if (existing) {
      set((state) => ({
        activeTabId: existing.id,
        tabs: state.tabs.map((t) =>
          t.id === existing.id && t.type === "redis" ? { ...t, initialView } : t,
        ),
      }));
      return;
    }
    const id = `redis-${connectionId}-db${dbIndex}`;
    const newTab: RedisTab = {
      id,
      type: "redis",
      connectionId,
      dbIndex,
      initialView,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openMongoTab: (connectionId, database, collection, initialView = "documents") => {
    const existing = get().tabs.find(
      (t): t is MongoTab =>
        t.type === "mongo" &&
        t.connectionId === connectionId &&
        t.database === database &&
        (t.collection ?? "") === (collection ?? ""),
    );
    if (existing) {
      set((state) => ({
        activeTabId: existing.id,
        tabs: state.tabs.map((t) =>
          t.id === existing.id && t.type === "mongo" ? { ...t, initialView } : t,
        ),
      }));
      return;
    }
    const id = `mongo-${connectionId}-${database}-${collection ?? "console"}-${Date.now()}`;
    const newTab: MongoTab = {
      id,
      type: "mongo",
      connectionId,
      database,
      collection,
      initialView,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openSchemaDiffTab: (initialSource) => {
    const id = `schema-diff-${Date.now()}`;
    const newTab: SchemaDiffTab = {
      id,
      type: "schema_diff",
      initialSource,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openDataDiffTab: (initialSource) => {
    const id = `data-diff-${Date.now()}`;
    const newTab: DataDiffTab = {
      id,
      type: "data_diff",
      initialSource,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openErDiagramTab: (connectionId, database, schema) => {
    const id = `er-${connectionId}-${database}-${schema ?? ""}`;
    const existing = get().tabs.find((t) => t.id === id);
    if (existing) {
      set({ activeTabId: existing.id });
      return;
    }
    const newTab: ErDiagramTab = {
      id,
      type: "er_diagram",
      connectionId,
      database,
      schema,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openMonitorTab: (connectionId, initialView = "overview") => {
    const targetConnId =
      connectionId ??
      Object.keys(get().connectedIds).find(
        (cid) => get().connections.find((c) => c.id === cid)?.db_type !== "sqlite",
      ) ??
      get().connections.find((c) => c.db_type !== "sqlite")?.id ??
      "";
    const existing = get().tabs.find(
      (t): t is MonitorTab =>
        t.type === "monitor" && (!targetConnId || t.connectionId === targetConnId),
    );
    if (existing) {
      set((state) => ({
        activeTabId: existing.id,
        tabs: state.tabs.map((t) =>
          t.id === existing.id && t.type === "monitor"
            ? { ...t, initialView }
            : t,
        ),
      }));
      return;
    }
    const id = `monitor-${targetConnId || Date.now()}`;
    const newTab: MonitorTab = {
      id,
      type: "monitor",
      connectionId: targetConnId,
      initialView,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openQueryTab: (opts) => {
    const requestedConnId = opts?.connectionId;
    if (requestedConnId) {
      const reqConn = get().connections.find((c) => c.id === requestedConnId);
      if (reqConn?.db_type === "redis") {
        get().openRedisTab(requestedConnId, 0, "console");
        return;
      }
      if (reqConn?.db_type === "mongodb") {
        get().openMongoTab(
          requestedConnId,
          opts?.database ?? reqConn.database_name ?? "admin",
          undefined,
          "console",
        );
        return;
      }
    }
    const n = get().queryCounter;
    const id = `query-${n}-${Date.now()}`;
    const defaultConnId =
      opts?.connectionId ??
      Object.keys(get().connectedIds).find((cid) => {
        const dt = get().connections.find((c) => c.id === cid)?.db_type;
        return dt !== "redis" && dt !== "mongodb";
      }) ??
      get().connections.find((c) => c.db_type !== "redis" && c.db_type !== "mongodb")?.id ??
      undefined;
    const conn = defaultConnId ? get().connections.find((c) => c.id === defaultConnId) : undefined;
    const defaultDb =
      opts?.database ??
      conn?.database_name ??
      (conn?.db_type === "sqlite" ? "main" : conn?.db_type === "mssql" ? "master" : undefined);
    const defaultSchema =
      opts?.schema ??
      (conn?.db_type === "postgres"
        ? "public"
        : conn?.db_type === "mssql"
          ? "dbo"
          : undefined);

    let defaultInitialSql = translate(get().locale, "query.initialSql");
    if (conn?.db_type === "postgres") {
      defaultInitialSql = "SELECT version() AS version, NOW() AS server_time;\n";
    } else if (conn?.db_type === "sqlite") {
      defaultInitialSql = "SELECT sqlite_version() AS version, datetime('now') AS utc_time;\n";
    } else if (conn?.db_type === "clickhouse") {
      defaultInitialSql = "SELECT version() AS version, now() AS server_time;\n";
    } else if (conn?.db_type === "mssql") {
      defaultInitialSql = "SELECT @@VERSION AS server_version, DB_NAME() AS current_db;\n";
    }

    const newTab: QueryTab = {
      id,
      type: "query",
      queryIndex: n,
      titleOverride: opts?.titleOverride,
      connectionId: defaultConnId,
      database: defaultDb,
      schema: defaultSchema,
      sql: opts?.initialSql ?? defaultInitialSql,
      maxRows: 1000,
      isRunning: false,
      activeResultIndex: 0,
      filePath: opts?.filePath,
      savedSql: opts?.savedSql,
      objectMeta: opts?.objectMeta,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
      queryCounter: n + 1,
    }));
  },

  openObjectDefinitionTab: async (connectionId, database, objectType, name, schema) => {
    try {
      const def = await getObjectDefinition(
        connectionId,
        database,
        objectType,
        name,
        schema ?? null,
      );
      get().openQueryTab({
        connectionId,
        database,
        schema,
        initialSql: `${def.ddl}\n`,
        titleOverride: `${name}.sql`,
        objectMeta: { objectType, name },
      });
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4500);
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
    }
  },

  setQueryTabParamValues: (tabId, values) => {
    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "query" ? { ...t, paramValues: values } : t,
      ),
    }));
  },

  openSqlFileTab: (path, content) => {
    const existing = get().tabs.find(
      (t): t is QueryTab => t.type === "query" && t.filePath === path,
    );
    if (existing) {
      set((state) => ({
        activeTabId: existing.id,
        tabs: state.tabs.map((t) =>
          t.id === existing.id && t.type === "query"
            ? { ...t, sql: content, savedSql: content }
            : t,
        ),
      }));
      return;
    }
    const baseName = path.split(/[\\/]/).pop() || path;
    get().openQueryTab({
      initialSql: content,
      titleOverride: baseName,
      filePath: path,
      savedSql: content,
    });
  },

  markQueryTabSaved: (tabId, path, savedSql) => {
    const baseName = path.split(/[\\/]/).pop() || path;
    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "query"
          ? { ...t, filePath: path, savedSql, titleOverride: baseName }
          : t,
      ),
    }));
  },

  pinQueryResult: (tabId, result, sql) => {
    set((state) => ({
      tabs: state.tabs.map((t) => {
        if (t.id !== tabId || t.type !== "query") return t;
        const current = t.pinnedResults ?? [];
        if (current.length >= 8) {
          return t;
        }
        const nextNum =
          current.reduce((max, p) => {
            const m = /#(\d+)$/.exec(p.label);
            return m ? Math.max(max, Number(m[1])) : max;
          }, 0) + 1;
        const nextPin: PinnedResultSet = {
          id: `pin-${Date.now()}-${nextNum}`,
          label: `Pin #${nextNum}`,
          pinnedAt: Date.now(),
          sql,
          result,
        };
        return { ...t, pinnedResults: [...current, nextPin] };
      }),
    }));
  },

  unpinQueryResult: (tabId, pinId) => {
    set((state) => ({
      tabs: state.tabs.map((t) => {
        if (t.id !== tabId || t.type !== "query") return t;
        return {
          ...t,
          pinnedResults: (t.pinnedResults ?? []).filter((p) => p.id !== pinId),
        };
      }),
    }));
  },

  openTableTab: async (connectionId, database, table, schema) => {
    const existing = get().tabs.find(
      (t): t is TableTab =>
        t.type === "table" &&
        t.connectionId === connectionId &&
        t.database === database &&
        (t.schema ?? "") === (schema ?? "") &&
        t.table === table,
    );
    if (existing) {
      set({ activeTabId: existing.id });
      if (!existing.pageData && !existing.isLoading) {
        await get().loadTablePage(existing.id, existing.page, existing.pageSize);
      }
      return;
    }

    const id = schema
      ? `table-${connectionId}-${database}-${schema}-${table}`
      : `table-${connectionId}-${database}-${table}`;
    const newTab: TableTab = {
      id,
      type: "table",
      connectionId,
      database,
      schema,
      table,
      page: 1,
      pageSize: 200,
      filters: [],
      sort: null,
      isLoading: true,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
    await get().loadTablePage(id, 1, 200, [], null);
  },

  loadTablePage: async (tabId, page, pageSize, filtersOverride, sortOverride) => {
    const current = get().tabs.find((t): t is TableTab => t.id === tabId && t.type === "table");
    if (!current) return;
    const nextPage = page ?? current.page;
    const nextSize = pageSize ?? current.pageSize;
    const nextFilters = filtersOverride !== undefined ? filtersOverride : current.filters;
    const nextSort = sortOverride !== undefined ? sortOverride : current.sort;

    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "table"
          ? {
              ...t,
              page: nextPage,
              pageSize: nextSize,
              filters: nextFilters,
              sort: nextSort,
              isLoading: true,
              error: undefined,
            }
          : t,
      ),
    }));

    const seq = (tableLoadSeqByTab.get(tabId) ?? 0) + 1;
    tableLoadSeqByTab.set(tabId, seq);

    try {
      const data = await browseTable(
        current.connectionId,
        current.database,
        current.table,
        nextPage,
        nextSize,
        nextFilters,
        nextSort,
        current.schema ?? null,
      );
      if (tableLoadSeqByTab.get(tabId) !== seq) return;
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "table"
            ? { ...t, pageData: data, isLoading: false, error: undefined }
            : t,
        ),
      }));
    } catch (err) {
      if (tableLoadSeqByTab.get(tabId) !== seq) return;
      const msg = formatIpcError(err);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "table" ? { ...t, isLoading: false, error: msg } : t,
        ),
      }));
      get().addLogKey("error", "logs.actionFailed", { error: msg });
    }
  },

  setTableFilters: async (tabId, filters) => {
    await get().loadTablePage(tabId, 1, undefined, filters, undefined);
  },

  toggleTableSort: async (tabId, column) => {
    const current = get().tabs.find((t): t is TableTab => t.id === tabId && t.type === "table");
    if (!current) return;
    let nextSort: TableSort | null;
    if (!current.sort || current.sort.column !== column) {
      nextSort = { column, direction: "asc" };
    } else if (current.sort.direction === "asc") {
      nextSort = { column, direction: "desc" };
    } else {
      nextSort = null;
    }
    await get().loadTablePage(tabId, 1, undefined, undefined, nextSort);
  },

  openCreateTableTab: (connectionId, database, schema) => {
    const conn = get().connections.find((c) => c.id === connectionId);
    const id = `designer-create-${connectionId}-${database}-${schema ?? ""}-${Date.now()}`;
    const draft = createEmptyTableDraft(conn?.db_type);
    const newTab: DesignerTab = {
      id,
      type: "designer",
      mode: "create",
      connectionId,
      database,
      schema,
      original: null,
      draft,
      isLoading: false,
      isSaving: false,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));
  },

  openDesignTableTab: async (connectionId, database, table, schema) => {
    const existing = get().tabs.find(
      (t): t is DesignerTab =>
        t.type === "designer" &&
        t.mode === "alter" &&
        t.connectionId === connectionId &&
        t.database === database &&
        (t.schema ?? "") === (schema ?? "") &&
        t.tableName === table,
    );
    if (existing) {
      set({ activeTabId: existing.id });
      return;
    }

    const conn = get().connections.find((c) => c.id === connectionId);
    const id = schema
      ? `designer-alter-${connectionId}-${database}-${schema}-${table}`
      : `designer-alter-${connectionId}-${database}-${table}`;
    const placeholder = createEmptyTableDraft(conn?.db_type);
    placeholder.name = table;
    const newTab: DesignerTab = {
      id,
      type: "designer",
      mode: "alter",
      connectionId,
      database,
      schema,
      tableName: table,
      original: null,
      draft: placeholder,
      isLoading: true,
      isSaving: false,
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
    }));

    try {
      const design = await getTableDesign(connectionId, database, table, schema ?? null);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === id && t.type === "designer"
            ? {
                ...t,
                original: structuredClone(design),
                draft: structuredClone(design),
                isLoading: false,
              }
            : t,
        ),
      }));
    } catch (err) {
      const msg = formatIpcError(err);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === id && t.type === "designer" ? { ...t, isLoading: false, error: msg } : t,
        ),
      }));
      get().addLogKey("error", "logs.actionFailed", { error: msg });
    }
  },

  updateDesignerDraft: (tabId, draft) => {
    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "designer"
          ? { ...t, draft, error: undefined, savedNotice: false }
          : t,
      ),
    }));
  },

  saveDesignerTab: async (tabId) => {
    const tab = get().tabs.find((t): t is DesignerTab => t.id === tabId && t.type === "designer");
    if (!tab || tab.isSaving) return;

    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "designer"
          ? { ...t, isSaving: true, error: undefined, savedNotice: false }
          : t,
      ),
    }));

    try {
      const executed = await applyTableDesign(
        tab.connectionId,
        tab.database,
        tab.original,
        tab.draft,
        tab.schema ?? null,
      );
      await get().loadDatabaseObjects(tab.connectionId, tab.database, tab.schema);
      const nextName = tab.draft.name.trim();
      const refreshed = await getTableDesign(
        tab.connectionId,
        tab.database,
        nextName,
        tab.schema ?? null,
      );
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "designer"
            ? {
                ...t,
                mode: "alter",
                tableName: nextName,
                original: structuredClone(refreshed),
                draft: structuredClone(refreshed),
                isSaving: false,
                savedNotice: true,
              }
            : t,
        ),
      }));
      void get().loadTableSchema(tab.connectionId, tab.database, nextName, tab.schema);
      get().addLogKey("info", "logs.schemaUpdated", {
        table: nextName,
        count: executed.length,
      });
      get().pushToast("success", translate(get().locale, "toast.tableSaved"));
    } catch (err) {
      const msg = formatIpcError(err);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "designer" ? { ...t, isSaving: false, error: msg } : t,
        ),
      }));
      get().addLogKey("error", "logs.actionFailed", { error: msg });
    }
  },

  runTableMaintenanceAction: async (connectionId, database, table, action, schema) => {
    try {
      await tableMaintenance(connectionId, database, table, action, schema ?? null);
      await get().loadDatabaseObjects(connectionId, database, schema);

      if (action.kind === "drop_table" || action.kind === "drop_view" || action.kind === "rename") {
        set((state) => {
          const nextTabs = state.tabs.filter(
            (t) =>
              !(
                (t.type === "table" &&
                  t.connectionId === connectionId &&
                  t.database === database &&
                  (t.schema ?? "") === (schema ?? "") &&
                  t.table === table) ||
                (t.type === "designer" &&
                  t.mode === "alter" &&
                  t.connectionId === connectionId &&
                  t.database === database &&
                  (t.schema ?? "") === (schema ?? "") &&
                  t.tableName === table)
              ),
          );
          const finalTabs: WorkbenchTab[] =
            nextTabs.length > 0 ? nextTabs : [{ id: "welcome", type: "welcome" }];
          const activeStillExists = finalTabs.some((t) => t.id === state.activeTabId);
          return {
            tabs: finalTabs,
            activeTabId: activeStillExists ? state.activeTabId : finalTabs[0].id,
          };
        });
      } else if (action.kind === "truncate") {
        const openTab = get().tabs.find(
          (t): t is TableTab =>
            t.type === "table" &&
            t.connectionId === connectionId &&
            t.database === database &&
            (t.schema ?? "") === (schema ?? "") &&
            t.table === table,
        );
        if (openTab) {
          void get().loadTablePage(openTab.id, 1);
        }
      }

      get().addLogKey("info", "logs.maintenanceDone", { table });
      get().pushToast("success", translate(get().locale, "toast.maintenanceDone"));
      return true;
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  createDatabaseAction: async (connId, name, charset, collation) => {
    const trimmed = name.trim();
    if (!trimmed) return false;
    try {
      await createDatabase(connId, trimmed, charset ?? null, collation ?? null);
      await get().loadDatabases(connId);
      get().addLogKey("info", "logs.dbCreated", { name: trimmed });
      get().pushToast("success", translate(get().locale, "toast.dbCreated", { name: trimmed }));
      return true;
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4800);
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  dropDatabaseAction: async (connId, db) => {
    try {
      await dropDatabase(connId, db);
      const exactPrefix = `${connId}::${db}`;
      const childPrefix = `${connId}::${db}::`;
      const keepKey = (k: string) => k !== exactPrefix && !k.startsWith(childPrefix);
      set((state) => {
        const nextTabs = state.tabs.filter((t) => {
          if (
            t.type === "query" ||
            t.type === "table" ||
            t.type === "designer" ||
            t.type === "mongo" ||
            t.type === "er_diagram"
          ) {
            return !(t.connectionId === connId && t.database === db);
          }
          return true;
        });
        const finalTabs: WorkbenchTab[] =
          nextTabs.length > 0 ? nextTabs : [{ id: "welcome", type: "welcome" }];
        const activeOk = finalTabs.some((t) => t.id === state.activeTabId);
        return {
          tabs: finalTabs,
          activeTabId: activeOk ? state.activeTabId : finalTabs[0].id,
          schemasByDb: Object.fromEntries(
            Object.entries(state.schemasByDb).filter(([k]) => keepKey(k)),
          ),
          objectsByDb: Object.fromEntries(
            Object.entries(state.objectsByDb).filter(([k]) => keepKey(k)),
          ),
          columnsByTable: Object.fromEntries(
            Object.entries(state.columnsByTable).filter(([k]) => keepKey(k)),
          ),
          indexesByTable: Object.fromEntries(
            Object.entries(state.indexesByTable).filter(([k]) => keepKey(k)),
          ),
        };
      });
      await get().loadDatabases(connId);
      get().addLogKey("info", "logs.dbDropped", { name: db });
      get().pushToast("info", translate(get().locale, "toast.dbDropped", { name: db }));
      return true;
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4800);
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  createSchemaAction: async (connId, db, schema) => {
    const trimmed = schema.trim();
    if (!trimmed) return false;
    try {
      await createSchema(connId, db, trimmed);
      await get().loadSchemas(connId, db);
      get().addLogKey("info", "logs.schemaCreated", { name: `${db}.${trimmed}` });
      get().pushToast(
        "success",
        translate(get().locale, "toast.schemaCreated", { name: trimmed }),
      );
      return true;
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4800);
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  dropSchemaAction: async (connId, db, schema, cascade) => {
    try {
      await dropSchema(connId, db, schema, cascade);
      const exactPrefix = `${connId}::${db}::${schema}`;
      const childPrefix = `${exactPrefix}::`;
      const keepKey = (k: string) => k !== exactPrefix && !k.startsWith(childPrefix);
      set((state) => {
        const nextTabs = state.tabs.filter((t) => {
          if (
            t.type === "query" ||
            t.type === "table" ||
            t.type === "designer" ||
            t.type === "er_diagram"
          ) {
            return !(
              t.connectionId === connId &&
              t.database === db &&
              (t.schema ?? "") === schema
            );
          }
          return true;
        });
        const finalTabs: WorkbenchTab[] =
          nextTabs.length > 0 ? nextTabs : [{ id: "welcome", type: "welcome" }];
        const activeOk = finalTabs.some((t) => t.id === state.activeTabId);
        return {
          tabs: finalTabs,
          activeTabId: activeOk ? state.activeTabId : finalTabs[0].id,
          objectsByDb: Object.fromEntries(
            Object.entries(state.objectsByDb).filter(([k]) => keepKey(k)),
          ),
          columnsByTable: Object.fromEntries(
            Object.entries(state.columnsByTable).filter(([k]) => keepKey(k)),
          ),
          indexesByTable: Object.fromEntries(
            Object.entries(state.indexesByTable).filter(([k]) => keepKey(k)),
          ),
        };
      });
      await get().loadSchemas(connId, db);
      get().addLogKey("info", "logs.schemaDropped", { name: `${db}.${schema}` });
      get().pushToast(
        "info",
        translate(get().locale, "toast.schemaDropped", { name: schema }),
      );
      return true;
    } catch (err) {
      const msg = formatIpcError(err);
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      get().pushToast("error", msg, 4800);
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
      return false;
    }
  },

  openDdlTab: async (connectionId, database, table, schema) => {
    try {
      const ddl = await getTableDdl(connectionId, database, table, schema ?? null);
      get().openQueryTab({
        connectionId,
        database,
        schema,
        initialSql: `${ddl}\n`,
        titleOverride: `${table}.sql`,
      });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
      set({ bottomPanelOpen: true, bottomPanelTab: "logs" });
    }
  },

  closeTab: (id) => {
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === id);
      if (idx === -1) return state;
      const nextTabs = state.tabs.filter((t) => t.id !== id);
      if (nextTabs.length === 0) {
        return { tabs: [{ id: "welcome", type: "welcome" }], activeTabId: "welcome" };
      }
      let nextActive = state.activeTabId;
      if (state.activeTabId === id) {
        nextActive = nextTabs[Math.max(0, idx - 1)].id;
      }
      return { tabs: nextTabs, activeTabId: nextActive };
    });
  },

  closeOtherTabs: (keepId) => {
    set((state) => {
      const keep = state.tabs.find((t) => t.id === keepId);
      if (!keep) return state;
      return { tabs: [keep], activeTabId: keep.id };
    });
  },

  closeTabsToRight: (id) => {
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === id);
      if (idx === -1 || idx === state.tabs.length - 1) return state;
      const nextTabs = state.tabs.slice(0, idx + 1);
      const activeOk = nextTabs.some((t) => t.id === state.activeTabId);
      return { tabs: nextTabs, activeTabId: activeOk ? state.activeTabId : id };
    });
  },

  closeAllTabs: () => {
    set({ tabs: [{ id: "welcome", type: "welcome" }], activeTabId: "welcome" });
  },

  duplicateTab: (id) => {
    const src = get().tabs.find((t) => t.id === id);
    if (!src || src.type !== "query") return;
    get().openQueryTab({
      connectionId: src.connectionId,
      database: src.database,
      schema: src.schema,
      initialSql: src.sql,
    });
  },

  setActiveTab: (id) => set({ activeTabId: id }),

  updateQueryTab: (id, patch) => {
    set((state) => ({
      tabs: state.tabs.map((t) => (t.id === id && t.type === "query" ? { ...t, ...patch } : t)),
    }));
  },

  runQueryInTab: async (tabId, sqlOverride, confirmDestructive = false) => {
    const tab = get().tabs.find((t): t is QueryTab => t.id === tabId && t.type === "query");
    if (!tab || tab.isRunning) return;
    if (!tab.connectionId) {
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query"
            ? { ...t, error: translate(state.locale, "query.noConnectionHint") }
            : t,
        ),
      }));
      return;
    }

    const sqlToRun = (sqlOverride ?? tab.sql).trim();
    if (!sqlToRun) return;

    if (!confirmDestructive) {
      try {
        const conn = get().connections.find((c) => c.id === tab.connectionId);
        const warnings = await analyzeSqlRisks(sqlToRun, conn?.db_type ?? null);
        if (warnings.length > 0) {
          set({
            pendingDestructive: {
              tabId,
              sql: sqlToRun,
              connectionName: conn?.name ?? tab.connectionId,
              colorTag: conn?.color_tag ?? null,
              warnings,
            },
          });
          return;
        }
      } catch {
        // backend enforces confirmation too
      }
    }

    const queryId = makeQueryId();
    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "query"
          ? {
              ...t,
              isRunning: true,
              activeQueryId: queryId,
              error: undefined,
              activeResultIndex: 0,
            }
          : t,
      ),
    }));

    try {
      const response = await executeSql({
        connectionId: tab.connectionId,
        database: tab.database || null,
        schema: tab.schema || null,
        sql: sqlToRun,
        queryId,
        maxRows: tab.maxRows,
        confirmDestructive,
      });
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query"
            ? { ...t, isRunning: false, activeQueryId: undefined, response, error: undefined }
            : t,
        ),
      }));
      void get().refreshQueryHistory();
    } catch (err) {
      const msg = formatIpcError(err);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query"
            ? { ...t, isRunning: false, activeQueryId: undefined, error: msg }
            : t,
        ),
      }));
      get().addLogKey("error", "logs.actionFailed", { error: msg });
      void get().refreshQueryHistory();
    }
  },

  explainQueryInTab: async (tabId, sqlOverride) => {
    const tab = get().tabs.find((t): t is QueryTab => t.id === tabId && t.type === "query");
    if (!tab || tab.isRunning || tab.isExplaining) return;
    if (!tab.connectionId) {
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query"
            ? { ...t, error: translate(state.locale, "query.noConnectionHint") }
            : t,
        ),
      }));
      return;
    }
    const sqlToRun = (sqlOverride ?? tab.sql).trim();
    if (!sqlToRun) return;

    set((state) => ({
      tabs: state.tabs.map((t) =>
        t.id === tabId && t.type === "query"
          ? { ...t, isExplaining: true, error: undefined }
          : t,
      ),
    }));
    try {
      const plan = await explainSql(
        tab.connectionId,
        tab.database || null,
        sqlToRun,
        tab.schema || null,
      );
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query"
            ? { ...t, isExplaining: false, explainPlan: plan, activeResultIndex: -2 }
            : t,
        ),
      }));
    } catch (err) {
      const msg = formatIpcError(err);
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.id === tabId && t.type === "query" ? { ...t, isExplaining: false, error: msg } : t,
        ),
      }));
      get().addLogKey("error", "logs.actionFailed", { error: msg });
    }
  },

  cancelQueryInTab: async (tabId) => {
    const tab = get().tabs.find((t): t is QueryTab => t.id === tabId && t.type === "query");
    if (!tab?.activeQueryId) return;
    try {
      await cancelQuery(tab.activeQueryId);
      get().addLogKey("warn", "logs.queryCancelled");
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  refreshQueryHistory: async () => {
    try {
      const queryHistory = await listQueryHistory(null, 100);
      set({ queryHistory });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  clearQueryHistoryAction: async () => {
    try {
      await clearQueryHistory(null);
      set({ queryHistory: [] });
    } catch (err) {
      get().addLogKey("error", "logs.actionFailed", { error: formatIpcError(err) });
    }
  },

  addLog: (level, message) => {
    set((state) => ({
      logs: [
        ...state.logs,
        { id: `log-${Date.now()}-${Math.random()}`, timestamp: nowTime(), level, message },
      ].slice(-500),
    }));
  },

  addLogKey: (level, key, params) => {
    set((state) => ({
      logs: [
        ...state.logs,
        { id: `log-${Date.now()}-${Math.random()}`, timestamp: nowTime(), level, key, params },
      ].slice(-500),
    }));
  },

  clearLogs: () => set({ logs: [] }),
}));

// ---------- Debounced Workspace Session Persistence (Zero Sensitive Data) ----------

let sessionPersistTimer: ReturnType<typeof setTimeout> | null = null;
let lastPersistedSnapshotKey = "";
const tableLoadSeqByTab = new Map<string, number>();

function cancelSessionPersistTimer() {
  if (sessionPersistTimer) {
    clearTimeout(sessionPersistTimer);
    sessionPersistTimer = null;
  }
}

function makeSessionSignature(state: WorkbenchState): string {
  return JSON.stringify({
    activeTabId: state.activeTabId,
    queryCounter: state.queryCounter,
    sidebarCollapsed: state.sidebarCollapsed,
    sidebarWidth: state.sidebarWidth,
    bottomPanelOpen: state.bottomPanelOpen,
    bottomPanelHeight: state.bottomPanelHeight,
    bottomPanelTab: state.bottomPanelTab,
    collapsedGroupIds: state.collapsedGroupIds,
    tabs: state.tabs.map((t) => {
      if (t.type === "query") {
        return {
          id: t.id,
          type: t.type,
          q: t.queryIndex,
          to: t.titleOverride,
          c: t.connectionId,
          d: t.database,
          s: t.schema,
          sql: t.sql,
          m: t.maxRows,
          om: t.objectMeta,
        };
      }
      if (t.type === "table") {
        return {
          id: t.id,
          type: t.type,
          c: t.connectionId,
          d: t.database,
          s: t.schema,
          t: t.table,
          p: t.page,
          ps: t.pageSize,
          f: t.filters,
          so: t.sort,
        };
      }
      if (t.type === "redis") {
        return { id: t.id, type: t.type, c: t.connectionId, db: t.dbIndex, v: t.initialView };
      }
      if (t.type === "mongo") {
        return {
          id: t.id,
          type: t.type,
          c: t.connectionId,
          d: t.database,
          col: t.collection,
          v: t.initialView,
        };
      }
      if (t.type === "schema_diff" || t.type === "data_diff") {
        return { id: t.id, type: t.type, src: t.initialSource };
      }
      if (t.type === "er_diagram") {
        return { id: t.id, type: t.type, c: t.connectionId, d: t.database, s: t.schema };
      }
      return { id: t.id, type: t.type };
    }),
  });
}

export function flushWorkspaceSession(): void {
  cancelSessionPersistTimer();
  const state = useWorkbenchStore.getState();
  if (!state.sessionRestored || state.vaultStatus?.is_locked) return;
  lastPersistedSnapshotKey = makeSessionSignature(state);
  const payload = serializeSession({
    tabs: state.tabs,
    activeTabId: state.activeTabId,
    queryCounter: state.queryCounter,
    sidebarCollapsed: state.sidebarCollapsed,
    sidebarWidth: state.sidebarWidth,
    bottomPanelOpen: state.bottomPanelOpen,
    bottomPanelHeight: state.bottomPanelHeight,
    bottomPanelTab: state.bottomPanelTab,
    collapsedGroupIds: state.collapsedGroupIds,
  });
  void setSetting(SESSION_SETTING_KEY, payload).catch(() => {});
}

useWorkbenchStore.subscribe((state) => {
  if (!state.sessionRestored || state.vaultStatus?.is_locked) return;
  cancelSessionPersistTimer();
  sessionPersistTimer = setTimeout(() => {
    sessionPersistTimer = null;
    const latest = useWorkbenchStore.getState();
    if (!latest.sessionRestored || latest.vaultStatus?.is_locked) return;
    const sig = makeSessionSignature(latest);
    if (sig === lastPersistedSnapshotKey) return;
    lastPersistedSnapshotKey = sig;
    flushWorkspaceSession();
  }, 450);
});
