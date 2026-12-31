import { invoke } from "@tauri-apps/api/core";

export interface RuntimeInfo {
  app_version: string;
  data_dir: string;
  webview_dir: string;
  logs_dir: string;
  is_debug: boolean;
  platform: string;
  arch: string;
  encryption_mode: string;
  supported_drivers: string[];
}

export type TlsMode = "disabled" | "preferred" | "required";

export interface ConnectionOptions {
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  connect_timeout_secs: number;
}

export interface ConnectionSummary {
  id: string;
  group_id: string | null;
  name: string;
  db_type: "mysql" | "mariadb" | string;
  host: string;
  port: number;
  username: string;
  database_name: string | null;
  color_tag: string | null;
  read_only: boolean;
  has_password: boolean;
  options_json: string;
  created_at: string;
  updated_at: string;
}

export interface SaveConnectionInput {
  id?: string | null;
  group_id?: string | null;
  name: string;
  db_type: "mysql" | "mariadb";
  host: string;
  port: number;
  username: string;
  /** `undefined` / `null` keeps existing password on edit; `""` clears it; non-empty encrypts and saves. */
  password?: string | null;
  database_name?: string | null;
  color_tag?: string | null;
  read_only: boolean;
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  connect_timeout_secs: number;
}

export interface TestConnectionInput {
  id?: string | null;
  db_type: "mysql" | "mariadb";
  host: string;
  port: number;
  username: string;
  password?: string | null;
  database_name?: string | null;
  read_only: boolean;
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  connect_timeout_secs: number;
}

export interface PingResult {
  server_version: string;
  latency_ms: number;
}

export interface TableInfo {
  name: string;
  table_type: string;
  engine: string | null;
  table_rows: string | null;
  comment: string | null;
}

export interface RoutineInfo {
  name: string;
  routine_type: string;
}

export interface DatabaseObjects {
  tables: TableInfo[];
  views: TableInfo[];
  routines: RoutineInfo[];
}

export interface ColumnInfo {
  name: string;
  data_type: string;
  column_type: string;
  nullable: boolean;
  column_key: string;
  default_value: string | null;
  extra: string;
  comment: string;
}

export interface IndexInfo {
  name: string;
  columns: string[];
  non_unique: boolean;
  index_type: string;
}

export interface ColumnMeta {
  name: string;
  data_type: string;
  nullable: boolean;
  table: string;
}

export type CellValue =
  | { type: "null" }
  | { type: "bool"; value: boolean }
  | { type: "int"; value: string }
  | { type: "decimal"; value: string }
  | { type: "float"; value: number }
  | { type: "text"; value: string }
  | { type: "json"; value: string }
  | { type: "datetime"; value: string }
  | { type: "bytes"; value: string };

export interface QueryResultSet {
  statement_index: number;
  columns: ColumnMeta[];
  rows: CellValue[][];
  affected_rows: number;
  last_insert_id: string | null;
  duration_ms: number;
  truncated: boolean;
}

export interface QueryExecutionResponse {
  query_id: string;
  results: QueryResultSet[];
  total_duration_ms: number;
  executed_statements: number;
}

export interface TablePageResponse {
  database: string;
  table: string;
  page: number;
  page_size: number;
  has_more: boolean;
  total_rows: string | null;
  result: QueryResultSet;
}

export interface QueryHistoryItem {
  id: string;
  connection_id: string | null;
  database_name: string | null;
  sql_text: string;
  duration_ms: number | null;
  row_count: number | null;
  status: string;
  error_message: string | null;
  executed_at: string;
}

export interface IpcError {
  code: string;
  message: string;
}

export function formatIpcError(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const rec = err as { message?: unknown; code?: unknown };
    if (typeof rec.message === "string" && rec.message.length > 0) {
      return rec.message;
    }
  }
  if (err instanceof Error) return err.message;
  return String(err);
}

export function parseConnectionOptions(json: string): ConnectionOptions {
  try {
    const parsed = JSON.parse(json) as Partial<ConnectionOptions>;
    const tlsMode: TlsMode =
      parsed.tls_mode === "preferred" || parsed.tls_mode === "required"
        ? parsed.tls_mode
        : "disabled";
    return {
      tls_mode: tlsMode,
      accept_invalid_certs: Boolean(parsed.accept_invalid_certs),
      connect_timeout_secs:
        typeof parsed.connect_timeout_secs === "number" ? parsed.connect_timeout_secs : 10,
    };
  } catch {
    return {
      tls_mode: "disabled",
      accept_invalid_certs: false,
      connect_timeout_secs: 10,
    };
  }
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>)
  );
}

function requireTauri(): void {
  if (!isTauriRuntime()) {
    throw new Error("Database actions require the DbCat desktop runtime (start-dev.bat).");
  }
}

const BROWSER_FALLBACK_RUNTIME: RuntimeInfo = {
  app_version: "0.1.0",
  data_dir: ".dbcat-data (browser preview)",
  webview_dir: ".dbcat-data/webview (browser preview)",
  logs_dir: ".dbcat-data/logs (browser preview)",
  is_debug: true,
  platform: "web",
  arch: "browser",
  encryption_mode: "portable (ChaCha20-Poly1305)",
  supported_drivers: ["MySQL", "MariaDB"],
};

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (!isTauriRuntime()) return BROWSER_FALLBACK_RUNTIME;
  return invoke<RuntimeInfo>("get_runtime_info");
}

export async function getSettings(): Promise<Record<string, string>> {
  if (!isTauriRuntime()) {
    try {
      const result: Record<string, string> = {};
      const savedTheme = localStorage.getItem("dbcat:theme");
      const savedLocale = localStorage.getItem("dbcat:locale");
      if (savedTheme) result.theme = savedTheme;
      if (savedLocale) result.locale = savedLocale;
      return result;
    } catch {
      return {};
    }
  }
  return invoke<Record<string, string>>("get_settings");
}

export async function setSetting(key: string, value: string): Promise<void> {
  if (!isTauriRuntime()) {
    try {
      localStorage.setItem(`dbcat:${key}`, value);
    } catch {
      // ignore preview storage errors
    }
    return;
  }
  await invoke<void>("set_setting", { key, value });
}

export async function listConnections(): Promise<ConnectionSummary[]> {
  if (!isTauriRuntime()) return [];
  return invoke<ConnectionSummary[]>("list_connections");
}

export async function saveConnection(input: SaveConnectionInput): Promise<ConnectionSummary> {
  requireTauri();
  return invoke<ConnectionSummary>("save_connection", { input });
}

export async function deleteConnection(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_connection", { id });
}

export async function testConnection(input: TestConnectionInput): Promise<PingResult> {
  requireTauri();
  return invoke<PingResult>("test_connection", { input });
}

export async function connectConnection(id: string): Promise<PingResult> {
  requireTauri();
  return invoke<PingResult>("connect_connection", { id });
}

export async function disconnectConnection(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("disconnect_connection", { id });
}

export async function listDatabases(connectionId: string): Promise<VecString> {
  requireTauri();
  return invoke<string[]>("list_databases", { connectionId });
}

type VecString = string[];

export async function listDatabaseObjects(
  connectionId: string,
  database: string,
): Promise<DatabaseObjects> {
  requireTauri();
  return invoke<DatabaseObjects>("list_database_objects", { connectionId, database });
}

export async function listTableColumns(
  connectionId: string,
  database: string,
  table: string,
): Promise<ColumnInfo[]> {
  requireTauri();
  return invoke<ColumnInfo[]>("list_table_columns", { connectionId, database, table });
}

export async function listTableIndexes(
  connectionId: string,
  database: string,
  table: string,
): Promise<IndexInfo[]> {
  requireTauri();
  return invoke<IndexInfo[]>("list_table_indexes", { connectionId, database, table });
}

export async function getTableDdl(
  connectionId: string,
  database: string,
  table: string,
): Promise<string> {
  requireTauri();
  return invoke<string>("get_table_ddl", { connectionId, database, table });
}

export async function browseTable(
  connectionId: string,
  database: string,
  table: string,
  page: number,
  pageSize: number,
): Promise<TablePageResponse> {
  requireTauri();
  return invoke<TablePageResponse>("browse_table", {
    connectionId,
    database,
    table,
    page,
    pageSize,
  });
}

export async function executeSql(params: {
  connectionId: string;
  database?: string | null;
  sql: string;
  queryId: string;
  maxRows?: number;
}): Promise<QueryExecutionResponse> {
  requireTauri();
  return invoke<QueryExecutionResponse>("execute_sql", {
    connectionId: params.connectionId,
    database: params.database ?? null,
    sql: params.sql,
    queryId: params.queryId,
    maxRows: params.maxRows ?? 1000,
  });
}

export async function cancelQuery(queryId: string): Promise<boolean> {
  requireTauri();
  return invoke<boolean>("cancel_query", { queryId });
}

export async function listQueryHistory(
  connectionId?: string | null,
  limit = 100,
): Promise<QueryHistoryItem[]> {
  if (!isTauriRuntime()) return [];
  return invoke<QueryHistoryItem[]>("list_query_history", {
    connectionId: connectionId ?? null,
    limit,
  });
}

export async function clearQueryHistory(connectionId?: string | null): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>("clear_query_history", { connectionId: connectionId ?? null });
}
