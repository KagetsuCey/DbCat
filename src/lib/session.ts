import type { FilterOp, TableFilter, TableSort } from "@/lib/ipc";
import type { BottomPanelTab, WorkbenchTab } from "@/store/workbench";

const VALID_FILTER_OPS = new Set<FilterOp>([
  "eq",
  "neq",
  "gt",
  "gte",
  "lt",
  "lte",
  "contains",
  "starts_with",
  "is_null",
  "is_not_null",
]);

export const SESSION_SETTING_KEY = "workspace.session";
export const SESSION_VERSION = 1;
const MAX_SESSION_BYTES = 480_000;
const MAX_SINGLE_SQL_CHARS = 120_000;

export interface PersistedObjectMeta {
  objectType: "view" | "procedure" | "function" | "trigger" | "table";
  name: string;
}

export type PersistedTab =
  | { id: string; type: "welcome" }
  | {
      id: string;
      type: "query";
      queryIndex: number;
      titleOverride?: string;
      connectionId?: string;
      database?: string;
      schema?: string;
      sql: string;
      maxRows: number;
      filePath?: string;
      objectMeta?: PersistedObjectMeta;
    }
  | {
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
    }
  | {
      id: string;
      type: "redis";
      connectionId: string;
      dbIndex: number;
      initialView?: "browser" | "console" | "info";
    }
  | {
      id: string;
      type: "mongo";
      connectionId: string;
      database: string;
      collection?: string;
      initialView?: "documents" | "aggregate" | "console";
    }
  | {
      id: string;
      type: "schema_diff";
      initialSource?: {
        connectionId: string;
        database: string;
        schema?: string;
      };
    }
  | {
      id: string;
      type: "data_diff";
      initialSource?: {
        connectionId: string;
        database: string;
        schema?: string;
        table?: string;
      };
    }
  | {
      id: string;
      type: "er_diagram";
      connectionId: string;
      database: string;
      schema?: string;
    }
  | {
      id: string;
      type: "monitor";
      connectionId: string;
      initialView?: "overview" | "locks" | "slow_queries";
    };

export interface PersistedWorkspaceSession {
  version: number;
  activeTabId: string;
  queryCounter: number;
  sidebarCollapsed: boolean;
  sidebarWidth: number;
  bottomPanelOpen: boolean;
  bottomPanelHeight: number;
  bottomPanelTab: BottomPanelTab;
  collapsedGroupIds: string[];
  tabs: PersistedTab[];
}

export interface SessionSnapshotInput {
  tabs: WorkbenchTab[];
  activeTabId: string;
  queryCounter: number;
  sidebarCollapsed: boolean;
  sidebarWidth: number;
  bottomPanelOpen: boolean;
  bottomPanelHeight: number;
  bottomPanelTab: BottomPanelTab;
  collapsedGroupIds: string[];
}

function clamp(num: number, min: number, max: number, fallback: number): number {
  return typeof num === "number" && Number.isFinite(num)
    ? Math.max(min, Math.min(max, Math.round(num)))
    : fallback;
}

export function buildPersistedSession(input: SessionSnapshotInput): PersistedWorkspaceSession {
  const tabs: PersistedTab[] = [];
  for (const tab of input.tabs) {
    if (tab.type === "welcome") {
      tabs.push({ id: tab.id, type: "welcome" });
    } else if (tab.type === "query") {
      tabs.push({
        id: tab.id,
        type: "query",
        queryIndex: tab.queryIndex,
        titleOverride: tab.titleOverride,
        connectionId: tab.connectionId,
        database: tab.database,
        schema: tab.schema,
        sql: tab.sql.length > MAX_SINGLE_SQL_CHARS ? tab.sql.slice(0, MAX_SINGLE_SQL_CHARS) : tab.sql,
        maxRows: clamp(tab.maxRows, 100, 10000, 1000),
        filePath: tab.filePath,
        objectMeta: tab.objectMeta,
      });
    } else if (tab.type === "table") {
      tabs.push({
        id: tab.id,
        type: "table",
        connectionId: tab.connectionId,
        database: tab.database,
        schema: tab.schema,
        table: tab.table,
        page: Math.max(1, tab.page),
        pageSize: clamp(tab.pageSize, 50, 1000, 200),
        filters: tab.filters,
        sort: tab.sort,
      });
    } else if (tab.type === "redis") {
      tabs.push({
        id: tab.id,
        type: "redis",
        connectionId: tab.connectionId,
        dbIndex: Math.max(0, tab.dbIndex),
        initialView: tab.initialView,
      });
    } else if (tab.type === "mongo") {
      tabs.push({
        id: tab.id,
        type: "mongo",
        connectionId: tab.connectionId,
        database: tab.database,
        collection: tab.collection,
        initialView: tab.initialView,
      });
    } else if (tab.type === "schema_diff") {
      tabs.push({
        id: tab.id,
        type: "schema_diff",
        initialSource: tab.initialSource,
      });
    } else if (tab.type === "data_diff") {
      tabs.push({
        id: tab.id,
        type: "data_diff",
        initialSource: tab.initialSource,
      });
    } else if (tab.type === "er_diagram") {
      tabs.push({
        id: tab.id,
        type: "er_diagram",
        connectionId: tab.connectionId,
        database: tab.database,
        schema: tab.schema,
      });
    } else if (tab.type === "monitor") {
      tabs.push({
        id: tab.id,
        type: "monitor",
        connectionId: tab.connectionId,
        initialView: tab.initialView,
      });
    }
    // Transient `designer` tabs are intentionally skipped to prevent stale DDL drafts.
  }

  return {
    version: SESSION_VERSION,
    activeTabId: input.activeTabId,
    queryCounter: Math.max(1, input.queryCounter),
    sidebarCollapsed: Boolean(input.sidebarCollapsed),
    sidebarWidth: clamp(input.sidebarWidth, 220, 540, 290),
    bottomPanelOpen: Boolean(input.bottomPanelOpen),
    bottomPanelHeight: clamp(input.bottomPanelHeight, 120, 460, 200),
    bottomPanelTab: input.bottomPanelTab === "history" ? "history" : "logs",
    collapsedGroupIds: Array.from(new Set(input.collapsedGroupIds)),
    tabs,
  };
}

export function serializeSession(input: SessionSnapshotInput): string {
  const session = buildPersistedSession(input);
  let json = JSON.stringify(session);
  if (new TextEncoder().encode(json).length <= MAX_SESSION_BYTES) {
    return json;
  }

  // Gracefully trim query drafts from largest down so metadata & active tabs survive.
  const queryTabs = session.tabs
    .filter((t): t is Extract<PersistedTab, { type: "query" }> => t.type === "query")
    .sort((a, b) => b.sql.length - a.sql.length);

  for (const qt of queryTabs) {
    qt.sql = qt.sql.slice(0, 8_000);
    json = JSON.stringify(session);
    if (new TextEncoder().encode(json).length <= MAX_SESSION_BYTES) {
      return json;
    }
  }
  for (const qt of queryTabs) {
    qt.sql = "";
    json = JSON.stringify(session);
    if (new TextEncoder().encode(json).length <= MAX_SESSION_BYTES) {
      return json;
    }
  }
  // Last resort: keep only the active tab or welcome
  session.tabs = session.tabs.filter((t) => t.id === session.activeTabId).slice(0, 1);
  if (session.tabs.length === 0) {
    session.tabs = [{ id: "welcome", type: "welcome" }];
    session.activeTabId = "welcome";
  }
  json = JSON.stringify(session);
  if (new TextEncoder().encode(json).length <= MAX_SESSION_BYTES) {
    return json;
  }
  return JSON.stringify({
    ...session,
    collapsedGroupIds: [],
    tabs: [{ id: "welcome", type: "welcome" }],
    activeTabId: "welcome",
  });
}

export interface RestoredSessionState {
  tabs: WorkbenchTab[];
  activeTabId: string;
  queryCounter: number;
  sidebarCollapsed: boolean;
  sidebarWidth: number;
  bottomPanelOpen: boolean;
  bottomPanelHeight: number;
  bottomPanelTab: BottomPanelTab;
  collapsedGroupIds: string[];
}

export function sanitizeSession(
  rawJson: string | undefined,
  validConnectionIds: Set<string>,
  validGroupIds: Set<string>,
): RestoredSessionState | null {
  if (!rawJson || !rawJson.trim()) return null;
  let parsed: Partial<PersistedWorkspaceSession>;
  try {
    parsed = JSON.parse(rawJson) as Partial<PersistedWorkspaceSession>;
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || parsed.version !== SESSION_VERSION) {
    return null;
  }

  const restoredTabs: WorkbenchTab[] = [];
  const seenIds = new Set<string>();
  let maxQueryIndex = 0;

  const rawTabs = Array.isArray(parsed.tabs) ? parsed.tabs : [];
  for (const item of rawTabs) {
    if (!item || typeof item !== "object" || typeof item.id !== "string" || !item.id) continue;
    if (seenIds.has(item.id)) continue;

    if (item.type === "welcome") {
      seenIds.add(item.id);
      restoredTabs.push({ id: item.id, type: "welcome" });
    } else if (item.type === "query") {
      const connValid =
        typeof item.connectionId === "string" && validConnectionIds.has(item.connectionId);
      const qIdx =
        typeof item.queryIndex === "number" && item.queryIndex >= 1
          ? Math.floor(item.queryIndex)
          : maxQueryIndex + 1;
      maxQueryIndex = Math.max(maxQueryIndex, qIdx);
      seenIds.add(item.id);
      const restoredFilePath =
        typeof item.filePath === "string" && item.filePath.trim() ? item.filePath.trim() : undefined;
      const restoredSql = typeof item.sql === "string" ? item.sql : "";
      restoredTabs.push({
        id: item.id,
        type: "query",
        queryIndex: qIdx,
        titleOverride: typeof item.titleOverride === "string" ? item.titleOverride : undefined,
        connectionId: connValid ? item.connectionId : undefined,
        database: connValid && typeof item.database === "string" ? item.database : undefined,
        schema: connValid && typeof item.schema === "string" ? item.schema : undefined,
        sql: restoredSql,
        maxRows: clamp(item.maxRows ?? 1000, 100, 10000, 1000),
        isRunning: false,
        activeResultIndex: 0,
        filePath: restoredFilePath,
        savedSql: restoredFilePath ? restoredSql : undefined,
        objectMeta:
          connValid &&
          item.objectMeta &&
          typeof item.objectMeta.name === "string" &&
          ["view", "procedure", "function", "trigger", "table"].includes(
            item.objectMeta.objectType,
          )
            ? item.objectMeta
            : undefined,
      });
    } else if (item.type === "table") {
      if (
        typeof item.connectionId !== "string" ||
        !validConnectionIds.has(item.connectionId) ||
        typeof item.database !== "string" ||
        !item.database ||
        typeof item.table !== "string" ||
        !item.table
      ) {
        continue;
      }
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "table",
        connectionId: item.connectionId,
        database: item.database,
        schema: typeof item.schema === "string" ? item.schema : undefined,
        table: item.table,
        page: Math.max(1, typeof item.page === "number" ? Math.floor(item.page) : 1),
        pageSize: clamp(item.pageSize ?? 200, 50, 1000, 200),
        filters: Array.isArray(item.filters)
          ? item.filters.filter(
              (f): f is TableFilter =>
                Boolean(f) &&
                typeof f === "object" &&
                typeof f.column === "string" &&
                f.column.length > 0 &&
                VALID_FILTER_OPS.has(f.op) &&
                (f.value === undefined || f.value === null || typeof f.value === "string"),
            )
          : [],
        sort:
          item.sort &&
          typeof item.sort.column === "string" &&
          (item.sort.direction === "asc" || item.sort.direction === "desc")
            ? item.sort
            : null,
        isLoading: false,
      });
    } else if (item.type === "redis") {
      if (typeof item.connectionId !== "string" || !validConnectionIds.has(item.connectionId)) {
        continue;
      }
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "redis",
        connectionId: item.connectionId,
        dbIndex: Math.max(0, typeof item.dbIndex === "number" ? Math.floor(item.dbIndex) : 0),
        initialView:
          item.initialView === "console" || item.initialView === "info"
            ? item.initialView
            : "browser",
      });
    } else if (item.type === "mongo") {
      if (
        typeof item.connectionId !== "string" ||
        !validConnectionIds.has(item.connectionId) ||
        typeof item.database !== "string" ||
        !item.database
      ) {
        continue;
      }
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "mongo",
        connectionId: item.connectionId,
        database: item.database,
        collection: typeof item.collection === "string" && item.collection ? item.collection : undefined,
        initialView:
          item.initialView === "aggregate" || item.initialView === "console"
            ? item.initialView
            : "documents",
      });
    } else if (item.type === "schema_diff") {
      const src = item.initialSource;
      const srcValid =
        src &&
        typeof src.connectionId === "string" &&
        validConnectionIds.has(src.connectionId) &&
        typeof src.database === "string" &&
        src.database.length > 0;
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "schema_diff",
        initialSource: srcValid
          ? {
              connectionId: src.connectionId,
              database: src.database,
              schema: typeof src.schema === "string" ? src.schema : undefined,
            }
          : undefined,
      });
    } else if (item.type === "data_diff") {
      const src = item.initialSource;
      const srcValid =
        src &&
        typeof src.connectionId === "string" &&
        validConnectionIds.has(src.connectionId) &&
        typeof src.database === "string" &&
        src.database.length > 0;
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "data_diff",
        initialSource: srcValid
          ? {
              connectionId: src.connectionId,
              database: src.database,
              schema: typeof src.schema === "string" ? src.schema : undefined,
              table: typeof src.table === "string" ? src.table : undefined,
            }
          : undefined,
      });
    } else if (item.type === "er_diagram") {
      if (
        typeof item.connectionId !== "string" ||
        !validConnectionIds.has(item.connectionId) ||
        typeof item.database !== "string" ||
        !item.database
      ) {
        continue;
      }
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "er_diagram",
        connectionId: item.connectionId,
        database: item.database,
        schema: typeof item.schema === "string" ? item.schema : undefined,
      });
    } else if (item.type === "monitor") {
      if (
        typeof item.connectionId !== "string" ||
        !validConnectionIds.has(item.connectionId)
      ) {
        continue;
      }
      seenIds.add(item.id);
      restoredTabs.push({
        id: item.id,
        type: "monitor",
        connectionId: item.connectionId,
        initialView:
          item.initialView === "locks" || item.initialView === "slow_queries"
            ? item.initialView
            : "overview",
      });
    }
  }

  const finalTabs: WorkbenchTab[] =
    restoredTabs.length > 0 ? restoredTabs : [{ id: "welcome", type: "welcome" }];
  const activeTabId =
    typeof parsed.activeTabId === "string" && finalTabs.some((t) => t.id === parsed.activeTabId)
      ? parsed.activeTabId
      : finalTabs[0].id;

  const savedCounter =
    typeof parsed.queryCounter === "number" && Number.isFinite(parsed.queryCounter)
      ? Math.floor(parsed.queryCounter)
      : 1;

  return {
    tabs: finalTabs,
    activeTabId,
    queryCounter: Math.max(savedCounter, maxQueryIndex + 1, 1),
    sidebarCollapsed: Boolean(parsed.sidebarCollapsed),
    sidebarWidth: clamp(parsed.sidebarWidth ?? 290, 220, 540, 290),
    bottomPanelOpen: parsed.bottomPanelOpen !== false,
    bottomPanelHeight: clamp(parsed.bottomPanelHeight ?? 200, 120, 460, 200),
    bottomPanelTab: parsed.bottomPanelTab === "history" ? "history" : "logs",
    collapsedGroupIds: Array.isArray(parsed.collapsedGroupIds)
      ? parsed.collapsedGroupIds.filter((gid) => typeof gid === "string" && validGroupIds.has(gid))
      : [],
  };
}
