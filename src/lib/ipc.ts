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

export interface VaultStatus {
  mode: "portable" | "master_password" | string;
  is_locked: boolean;
}

export type TlsMode = "disabled" | "preferred" | "required";
export type ProxyType = "http" | "https" | "socks5";
export type SshAuthType = "password" | "private_key";

export interface ProxyConfig {
  enabled: boolean;
  proxy_type: ProxyType;
  host: string;
  port: number;
  username?: string | null;
  accept_invalid_certs: boolean;
}

export interface SshConfig {
  enabled: boolean;
  host: string;
  port: number;
  username: string;
  auth_type: SshAuthType;
  private_key_path?: string | null;
}

export interface ConnectionOptions {
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  ca_cert_path?: string | null;
  connect_timeout_secs: number;
  ssh: SshConfig;
  proxy: ProxyConfig;
}

export type DbType =
  | "mysql"
  | "mariadb"
  | "postgres"
  | "sqlite"
  | "redis"
  | "clickhouse"
  | "mssql"
  | "mongodb";

export interface ConnectionGroup {
  id: string;
  name: string;
  sort_order: number;
  created_at: string;
}

export interface ObjectDefinitionResponse {
  object_type: string;
  name: string;
  ddl: string;
  editable: boolean;
  read_only: boolean;
}

export interface ConnectionSummary {
  id: string;
  group_id: string | null;
  name: string;
  db_type: DbType | string;
  host: string;
  port: number;
  username: string;
  database_name: string | null;
  color_tag: string | null;
  read_only: boolean;
  has_password: boolean;
  has_ssh_secret: boolean;
  has_proxy_password: boolean;
  options_json: string;
  created_at: string;
  updated_at: string;
}

export interface SaveConnectionInput {
  id?: string | null;
  group_id?: string | null;
  name: string;
  db_type: DbType;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  database_name?: string | null;
  color_tag?: string | null;
  read_only: boolean;
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  ca_cert_path?: string | null;
  connect_timeout_secs: number;
  ssh: SshConfig;
  ssh_secret?: string | null;
  proxy: ProxyConfig;
  proxy_password?: string | null;
}

export interface TestConnectionInput {
  id?: string | null;
  db_type: DbType;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  database_name?: string | null;
  read_only: boolean;
  tls_mode: TlsMode;
  accept_invalid_certs: boolean;
  ca_cert_path?: string | null;
  connect_timeout_secs: number;
  ssh: SshConfig;
  ssh_secret?: string | null;
  proxy: ProxyConfig;
  proxy_password?: string | null;
}

export interface PingResult {
  server_version: string;
  latency_ms: number;
}

export interface DestructiveWarning {
  statement_index: number;
  statement_preview: string;
  reason: string;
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

export type FilterOp =
  | "eq"
  | "neq"
  | "gt"
  | "gte"
  | "lt"
  | "lte"
  | "contains"
  | "starts_with"
  | "is_null"
  | "is_not_null";

export interface TableFilter {
  column: string;
  op: FilterOp;
  value?: string | null;
}

export type SortDirection = "asc" | "desc";

export interface TableSort {
  column: string;
  direction: SortDirection;
}

export interface TablePageResponse {
  database: string;
  schema?: string | null;
  table: string;
  page: number;
  page_size: number;
  has_more: boolean;
  total_rows: string | null;
  primary_key_columns: string[];
  result: QueryResultSet;
}

export interface ColumnValueInput {
  column: string;
  value?: string | null;
  is_null: boolean;
}

export type TableMutation =
  | { kind: "insert"; values: ColumnValueInput[] }
  | { kind: "update"; pk: ColumnValueInput[]; changes: ColumnValueInput[] }
  | { kind: "delete"; pk: ColumnValueInput[] };

export interface MutationResult {
  inserted: number;
  updated: number;
  deleted: number;
  duration_ms: number;
}

export interface ColumnDesign {
  original_name?: string | null;
  name: string;
  column_type: string;
  nullable: boolean;
  primary_key: boolean;
  auto_increment: boolean;
  default_value?: string | null;
  comment: string;
}

export interface IndexDesign {
  original_name?: string | null;
  name: string;
  columns: string[];
  unique: boolean;
  index_type: string;
}

export interface ForeignKeyDesign {
  original_name?: string | null;
  name: string;
  columns: string[];
  ref_table: string;
  ref_columns: string[];
  on_delete: string;
  on_update: string;
}

export interface TableDesignDraft {
  name: string;
  engine: string;
  charset: string;
  collation: string;
  comment: string;
  columns: ColumnDesign[];
  indexes: IndexDesign[];
  foreign_keys: ForeignKeyDesign[];
}

export type TableMaintenanceAction =
  | { kind: "truncate" }
  | { kind: "drop_table" }
  | { kind: "drop_view" }
  | { kind: "rename"; new_name: string }
  | { kind: "duplicate"; new_name: string; with_data: boolean };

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

export const DEFAULT_SSH_CONFIG: SshConfig = {
  enabled: false,
  host: "",
  port: 22,
  username: "",
  auth_type: "password",
  private_key_path: null,
};

export const DEFAULT_PROXY_CONFIG: ProxyConfig = {
  enabled: false,
  proxy_type: "http",
  host: "",
  port: 7890,
  username: null,
  accept_invalid_certs: false,
};

export function formatIpcError(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const rec = err as { message?: unknown };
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
    const ssh: Partial<SshConfig> = parsed.ssh ?? {};
    const proxy: Partial<ProxyConfig> = parsed.proxy ?? {};
    const proxyType: ProxyType =
      proxy.proxy_type === "https" || proxy.proxy_type === "socks5" ? proxy.proxy_type : "http";
    const authType: SshAuthType =
      ssh.auth_type === "private_key" ? "private_key" : "password";

    return {
      tls_mode: tlsMode,
      accept_invalid_certs: Boolean(parsed.accept_invalid_certs),
      ca_cert_path: parsed.ca_cert_path ?? null,
      connect_timeout_secs:
        typeof parsed.connect_timeout_secs === "number" ? parsed.connect_timeout_secs : 10,
      ssh: {
        enabled: Boolean(ssh.enabled),
        host: ssh.host ?? "",
        port: typeof ssh.port === "number" ? ssh.port : 22,
        username: ssh.username ?? "",
        auth_type: authType,
        private_key_path: ssh.private_key_path ?? null,
      },
      proxy: {
        enabled: Boolean(proxy.enabled),
        proxy_type: proxyType,
        host: proxy.host ?? "",
        port: typeof proxy.port === "number" ? proxy.port : 7890,
        username: proxy.username ?? null,
        accept_invalid_certs: Boolean(proxy.accept_invalid_certs),
      },
    };
  } catch {
    return {
      tls_mode: "disabled",
      accept_invalid_certs: false,
      ca_cert_path: null,
      connect_timeout_secs: 10,
      ssh: { ...DEFAULT_SSH_CONFIG },
      proxy: { ...DEFAULT_PROXY_CONFIG },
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
  supported_drivers: ["MySQL", "MariaDB", "PostgreSQL", "SQLite", "Redis"],
};

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (!isTauriRuntime()) return BROWSER_FALLBACK_RUNTIME;
  return invoke<RuntimeInfo>("get_runtime_info");
}

export async function getVaultStatus(): Promise<VaultStatus> {
  if (!isTauriRuntime()) return { mode: "portable", is_locked: false };
  return invoke<VaultStatus>("get_vault_status");
}

export async function unlockVault(password: string): Promise<void> {
  requireTauri();
  await invoke<void>("unlock_vault", { password });
}

export async function enableMasterPassword(newPassword: string): Promise<void> {
  requireTauri();
  await invoke<void>("enable_master_password", { newPassword });
}

export async function changeMasterPassword(
  currentPassword: string,
  newPassword: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("change_master_password", { currentPassword, newPassword });
}

export async function disableMasterPassword(currentPassword: string): Promise<void> {
  requireTauri();
  await invoke<void>("disable_master_password", { currentPassword });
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

export async function listConnectionGroups(): Promise<ConnectionGroup[]> {
  if (!isTauriRuntime()) return [];
  return invoke<ConnectionGroup[]>("list_connection_groups");
}

export async function saveConnectionGroup(input: {
  id?: string | null;
  name: string;
  sort_order?: number | null;
}): Promise<ConnectionGroup> {
  requireTauri();
  return invoke<ConnectionGroup>("save_connection_group", {
    input: {
      id: input.id ?? null,
      name: input.name,
      sort_order: input.sort_order ?? null,
    },
  });
}

export async function deleteConnectionGroup(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_connection_group", { id });
}

export async function moveConnectionToGroup(
  connectionId: string,
  groupId: string | null,
): Promise<ConnectionSummary> {
  requireTauri();
  return invoke<ConnectionSummary>("move_connection_to_group", {
    connectionId,
    groupId,
  });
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

export async function listDatabases(connectionId: string): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("list_databases", { connectionId });
}

export async function listSchemas(connectionId: string, database: string): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("list_schemas", { connectionId, database });
}

export async function listDatabaseObjects(
  connectionId: string,
  database: string,
  schema?: string | null,
): Promise<DatabaseObjects> {
  requireTauri();
  return invoke<DatabaseObjects>("list_database_objects", {
    connectionId,
    database,
    schema: schema ?? null,
  });
}

export async function listTableColumns(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<ColumnInfo[]> {
  requireTauri();
  return invoke<ColumnInfo[]>("list_table_columns", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function listTableIndexes(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<IndexInfo[]> {
  requireTauri();
  return invoke<IndexInfo[]>("list_table_indexes", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function getTableDdl(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<string> {
  requireTauri();
  return invoke<string>("get_table_ddl", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function getObjectDefinition(
  connectionId: string,
  database: string,
  objectType: string,
  name: string,
  schema?: string | null,
): Promise<ObjectDefinitionResponse> {
  requireTauri();
  return invoke<ObjectDefinitionResponse>("get_object_definition", {
    connectionId,
    database,
    objectType,
    name,
    schema: schema ?? null,
  });
}

export async function browseTable(
  connectionId: string,
  database: string,
  table: string,
  page: number,
  pageSize: number,
  filters?: TableFilter[],
  sort?: TableSort | null,
  schema?: string | null,
): Promise<TablePageResponse> {
  requireTauri();
  return invoke<TablePageResponse>("browse_table", {
    connectionId,
    database,
    table,
    page,
    pageSize,
    filters: filters && filters.length > 0 ? filters : null,
    sort: sort ?? null,
    schema: schema ?? null,
  });
}

export async function previewTableMutations(
  database: string,
  table: string,
  mutations: TableMutation[],
  schema?: string | null,
  dbType?: string | null,
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("preview_table_mutations", {
    database,
    table,
    mutations,
    schema: schema ?? null,
    dbType: dbType ?? null,
  });
}

export async function applyTableMutations(
  connectionId: string,
  database: string,
  table: string,
  mutations: TableMutation[],
  schema?: string | null,
): Promise<MutationResult> {
  requireTauri();
  return invoke<MutationResult>("apply_table_mutations", {
    connectionId,
    database,
    table,
    mutations,
    schema: schema ?? null,
  });
}

export async function getTableDesign(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<TableDesignDraft> {
  requireTauri();
  return invoke<TableDesignDraft>("get_table_design", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function previewTableDesignDdl(
  database: string,
  original: TableDesignDraft | null,
  draft: TableDesignDraft,
  schema?: string | null,
  dbType?: string | null,
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("preview_table_design_ddl", {
    database,
    original,
    draft,
    schema: schema ?? null,
    dbType: dbType ?? null,
  });
}

export async function applyTableDesign(
  connectionId: string,
  database: string,
  original: TableDesignDraft | null,
  draft: TableDesignDraft,
  schema?: string | null,
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("apply_table_design", {
    connectionId,
    database,
    original,
    draft,
    schema: schema ?? null,
  });
}

export async function tableMaintenance(
  connectionId: string,
  database: string,
  table: string,
  action: TableMaintenanceAction,
  schema?: string | null,
): Promise<string> {
  requireTauri();
  return invoke<string>("table_maintenance", {
    connectionId,
    database,
    table,
    action,
    schema: schema ?? null,
  });
}

export async function analyzeSqlRisks(
  sql: string,
  dbType?: string | null,
): Promise<DestructiveWarning[]> {
  if (!isTauriRuntime()) return [];
  return invoke<DestructiveWarning[]>("analyze_sql_risks", {
    sql,
    dbType: dbType ?? null,
  });
}

export async function executeSql(params: {
  connectionId: string;
  database?: string | null;
  schema?: string | null;
  sql: string;
  queryId: string;
  maxRows?: number;
  confirmDestructive?: boolean;
}): Promise<QueryExecutionResponse> {
  requireTauri();
  return invoke<QueryExecutionResponse>("execute_sql", {
    connectionId: params.connectionId,
    database: params.database ?? null,
    schema: params.schema ?? null,
    sql: params.sql,
    queryId: params.queryId,
    maxRows: params.maxRows ?? 1000,
    confirmDestructive: params.confirmDestructive ?? false,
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

// ---------- Milestone 3B: Streaming Import / Export & Navicat .ncx ----------

export type ExportFormat = "csv" | "json" | "ndjson" | "xlsx" | "sql";
export type ImportFormat = "csv" | "json" | "xlsx";
export type ImportMode = "insert" | "insert_ignore" | "replace";

export interface TransferProgress {
  task_id: string;
  direction: "export" | "import";
  processed_rows: number;
  total_rows: number | null;
  bytes_processed: number;
  current_item: string | null;
  done: boolean;
  cancelled: boolean;
  error: string | null;
}

export interface ExportOptions {
  format: ExportFormat;
  csv_delimiter?: string;
  include_header?: boolean;
  csv_bom?: boolean;
  null_string?: string;
  include_ddl?: boolean;
  include_data?: boolean;
  drop_table?: boolean;
  disable_fk_checks?: boolean;
  batch_size?: number;
  json_pretty?: boolean;
}

export interface TransferResult {
  processed_rows: number;
  bytes_written: number;
  cancelled: boolean;
  output_path: string;
  duration_ms: number;
}

export interface ImportPreview {
  columns: string[];
  sample_rows: string[][];
  sheet_names: string[];
  file_size_bytes: number;
}

export interface ColumnMapping {
  source_index: number;
  source_name: string;
  target_column: string;
}

export interface ImportTableInput {
  file_path: string;
  format: ImportFormat;
  csv_delimiter?: string;
  has_header?: boolean;
  sheet_name?: string | null;
  column_mappings: ColumnMapping[];
  mode?: ImportMode;
  batch_size?: number;
  empty_as_null?: boolean;
  truncate_before_import?: boolean;
  continue_on_error?: boolean;
}

export interface ImportResult {
  inserted_rows: number;
  failed_rows: number;
  cancelled: boolean;
  errors: string[];
  duration_ms: number;
}

export interface SqlImportResult {
  executed_statements: number;
  failed_statements: number;
  bytes_processed: number;
  cancelled: boolean;
  errors: string[];
  duration_ms: number;
}

export interface NcxConnectionPreview {
  index: number;
  name: string;
  group_name?: string | null;
  db_type: string | null;
  original_type: string;
  supported: boolean;
  host: string;
  port: number;
  username: string;
  has_password: boolean;
  password_decrypted: boolean;
  tls_enabled: boolean;
  ssh_enabled: boolean;
  ssh_host: string | null;
}

export async function onTransferProgress(
  handler: (progress: TransferProgress) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<TransferProgress>("transfer-progress", (event) => {
    handler(event.payload);
  });
}

export async function exportTable(params: {
  connectionId: string;
  database: string;
  schema?: string | null;
  table: string;
  filters?: TableFilter[] | null;
  sort?: TableSort | null;
  options: ExportOptions;
  outputPath: string;
  taskId: string;
}): Promise<TransferResult> {
  requireTauri();
  return invoke<TransferResult>("export_table", {
    connectionId: params.connectionId,
    database: params.database,
    schema: params.schema ?? null,
    table: params.table,
    filters: params.filters ?? null,
    sort: params.sort ?? null,
    options: params.options,
    outputPath: params.outputPath,
    taskId: params.taskId,
  });
}

export async function exportQuery(params: {
  connectionId: string;
  database?: string | null;
  schema?: string | null;
  sql: string;
  options: ExportOptions;
  outputPath: string;
  taskId: string;
}): Promise<TransferResult> {
  requireTauri();
  return invoke<TransferResult>("export_query", {
    connectionId: params.connectionId,
    database: params.database ?? null,
    schema: params.schema ?? null,
    sql: params.sql,
    options: params.options,
    outputPath: params.outputPath,
    taskId: params.taskId,
  });
}

export async function exportDatabaseSql(params: {
  connectionId: string;
  database: string;
  schema?: string | null;
  tables: string[];
  options: ExportOptions;
  outputPath: string;
  taskId: string;
}): Promise<TransferResult> {
  requireTauri();
  return invoke<TransferResult>("export_database_sql", {
    connectionId: params.connectionId,
    database: params.database,
    schema: params.schema ?? null,
    tables: params.tables,
    options: params.options,
    outputPath: params.outputPath,
    taskId: params.taskId,
  });
}

export async function previewImportFile(params: {
  filePath: string;
  format: ImportFormat;
  csvDelimiter?: string;
  hasHeader?: boolean;
  sheetName?: string | null;
}): Promise<ImportPreview> {
  requireTauri();
  return invoke<ImportPreview>("preview_import_file", {
    filePath: params.filePath,
    format: params.format,
    csvDelimiter: params.csvDelimiter ?? ",",
    hasHeader: params.hasHeader ?? true,
    sheetName: params.sheetName ?? null,
  });
}

export async function importTableData(params: {
  connectionId: string;
  database: string;
  schema?: string | null;
  table: string;
  input: ImportTableInput;
  taskId: string;
}): Promise<ImportResult> {
  requireTauri();
  return invoke<ImportResult>("import_table_data", {
    connectionId: params.connectionId,
    database: params.database,
    schema: params.schema ?? null,
    table: params.table,
    input: params.input,
    taskId: params.taskId,
  });
}

export async function importSqlFile(params: {
  connectionId: string;
  database?: string | null;
  schema?: string | null;
  filePath: string;
  continueOnError?: boolean;
  taskId: string;
}): Promise<SqlImportResult> {
  requireTauri();
  return invoke<SqlImportResult>("import_sql_file", {
    connectionId: params.connectionId,
    database: params.database ?? null,
    schema: params.schema ?? null,
    filePath: params.filePath,
    continueOnError: params.continueOnError ?? false,
    taskId: params.taskId,
  });
}

export async function cancelTransfer(taskId: string): Promise<boolean> {
  requireTauri();
  return invoke<boolean>("cancel_transfer", { taskId });
}

export async function previewNcxFile(filePath: string): Promise<NcxConnectionPreview[]> {
  requireTauri();
  return invoke<NcxConnectionPreview[]>("preview_ncx_file", { filePath });
}

export async function importNcxConnections(
  filePath: string,
  selectedIndices: number[],
): Promise<ConnectionSummary[]> {
  requireTauri();
  return invoke<ConnectionSummary[]>("import_ncx_connections", {
    filePath,
    selectedIndices,
  });
}

// ---------- Milestone 3C: Snippets, EXPLAIN & Processlist ----------

export interface SqlSnippet {
  id: string;
  title: string;
  description: string;
  sql_text: string;
  tags: string;
  created_at: string;
  updated_at: string;
}

export interface ExplainPlanResponse {
  tabular: QueryResultSet;
  json_plan: string | null;
  warnings: string[];
}

export interface ProcessInfo {
  id: number;
  user: string;
  host: string;
  db: string | null;
  command: string;
  time: number;
  state: string | null;
  info: string | null;
}

export async function listSnippets(): Promise<SqlSnippet[]> {
  if (!isTauriRuntime()) return [];
  return invoke<SqlSnippet[]>("list_snippets");
}

export async function saveSnippet(input: {
  id?: string | null;
  title: string;
  description?: string;
  sql_text: string;
  tags?: string;
}): Promise<SqlSnippet> {
  requireTauri();
  return invoke<SqlSnippet>("save_snippet", {
    input: {
      id: input.id ?? null,
      title: input.title,
      description: input.description ?? "",
      sql_text: input.sql_text,
      tags: input.tags ?? "",
    },
  });
}

export async function deleteSnippet(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_snippet", { id });
}

export async function explainSql(
  connectionId: string,
  database: string | null | undefined,
  sql: string,
  schema?: string | null,
): Promise<ExplainPlanResponse> {
  requireTauri();
  return invoke<ExplainPlanResponse>("explain_sql", {
    connectionId,
    database: database ?? null,
    sql,
    schema: schema ?? null,
  });
}

export async function listProcesslist(connectionId: string): Promise<ProcessInfo[]> {
  requireTauri();
  return invoke<ProcessInfo[]>("list_processlist", { connectionId });
}

export async function killSession(
  connectionId: string,
  processId: number,
  queryOnly: boolean,
): Promise<void> {
  requireTauri();
  await invoke<void>("kill_session", { connectionId, processId, queryOnly });
}

// ---------- Milestone 4B: Redis ----------

export interface RedisDbInfo {
  index: number;
  name: string;
  keys: number;
}

export interface RedisKeyEntry {
  key: string;
  key_type: string;
  ttl: number;
}

export interface RedisScanResult {
  cursor: string;
  keys: RedisKeyEntry[];
  db_size: number;
}

export interface RedisHashField {
  field: string;
  value: string;
}

export interface RedisZSetMember {
  member: string;
  score: number;
}

export interface RedisStreamEntry {
  id: string;
  fields: RedisHashField[];
}

export type RedisKeyValue =
  | { kind: "string"; value: string; is_binary: boolean; hex: string | null; byte_len: number }
  | { kind: "hash"; entries: RedisHashField[]; total: number }
  | { kind: "list"; items: string[]; total: number }
  | { kind: "set"; members: string[]; total: number }
  | { kind: "zset"; members: RedisZSetMember[]; total: number }
  | { kind: "stream"; entries: RedisStreamEntry[]; total: number }
  | { kind: "unsupported"; raw_type: string };

export interface RedisKeyDetail {
  key: string;
  key_type: string;
  ttl: number;
  encoding: string | null;
  memory_bytes: number | null;
  value: RedisKeyValue;
}

export interface RedisCreateKeyInput {
  key: string;
  key_type: string;
  string_value?: string | null;
  field?: string | null;
  score?: number | null;
  ttl_secs?: number | null;
}

export type RedisCollectionMutation =
  | { kind: "hash_set"; field: string; value: string }
  | { kind: "hash_delete"; field: string }
  | { kind: "list_push"; value: string; left: boolean }
  | { kind: "list_set"; index: number; value: string }
  | { kind: "list_remove"; value: string }
  | { kind: "set_add"; member: string }
  | { kind: "set_remove"; member: string }
  | { kind: "zset_add"; member: string; score: number }
  | { kind: "zset_remove"; member: string }
  | { kind: "stream_add"; fields: RedisHashField[] }
  | { kind: "stream_delete"; id: string };

export interface RedisCommandOutput {
  command: string;
  result_type: string;
  formatted: string;
  duration_ms: number;
}

export interface RedisServerInfo {
  version: string;
  mode: string;
  os: string;
  uptime_secs: number;
  connected_clients: number;
  used_memory_human: string;
  used_memory_peak_human: string;
  total_commands_processed: number;
  instantaneous_ops_per_sec: number;
  role: string;
  databases: RedisDbInfo[];
  raw_sections: Record<string, [string, string][]>;
}

export async function redisListDatabases(connectionId: string): Promise<RedisDbInfo[]> {
  requireTauri();
  return invoke<RedisDbInfo[]>("redis_list_databases", { connectionId });
}

export async function redisScanKeys(params: {
  connectionId: string;
  db: number;
  cursor: string;
  pattern: string;
  count?: number;
  typeFilter?: string | null;
}): Promise<RedisScanResult> {
  requireTauri();
  return invoke<RedisScanResult>("redis_scan_keys", {
    connectionId: params.connectionId,
    db: params.db,
    cursor: params.cursor,
    pattern: params.pattern,
    count: params.count ?? 200,
    typeFilter: params.typeFilter ?? null,
  });
}

export async function redisGetKey(
  connectionId: string,
  db: number,
  key: string,
  limit = 500,
): Promise<RedisKeyDetail> {
  requireTauri();
  return invoke<RedisKeyDetail>("redis_get_key", { connectionId, db, key, limit });
}

export async function redisSetString(
  connectionId: string,
  db: number,
  key: string,
  value: string,
  ttlSecs?: number | null,
): Promise<void> {
  requireTauri();
  await invoke<void>("redis_set_string", {
    connectionId,
    db,
    key,
    value,
    ttlSecs: ttlSecs ?? null,
  });
}

export async function redisCreateKey(
  connectionId: string,
  db: number,
  input: RedisCreateKeyInput,
): Promise<void> {
  requireTauri();
  await invoke<void>("redis_create_key", { connectionId, db, input });
}

export async function redisDeleteKeys(
  connectionId: string,
  db: number,
  keys: string[],
): Promise<number> {
  requireTauri();
  return invoke<number>("redis_delete_keys", { connectionId, db, keys });
}

export async function redisRenameKey(
  connectionId: string,
  db: number,
  oldKey: string,
  newKey: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("redis_rename_key", { connectionId, db, oldKey, newKey });
}

export async function redisUpdateTtl(
  connectionId: string,
  db: number,
  key: string,
  ttlSecs: number,
): Promise<void> {
  requireTauri();
  await invoke<void>("redis_update_ttl", { connectionId, db, key, ttlSecs });
}

export async function redisMutateCollection(
  connectionId: string,
  db: number,
  key: string,
  mutation: RedisCollectionMutation,
): Promise<void> {
  requireTauri();
  await invoke<void>("redis_mutate_collection", { connectionId, db, key, mutation });
}

export async function redisFlushDb(connectionId: string, db: number): Promise<void> {
  requireTauri();
  await invoke<void>("redis_flush_db", { connectionId, db });
}

// ---------- MongoDB Commands ----------

export interface MongoFindResponse {
  documents_json: string[];
  total_count: number | null;
  duration_ms: number;
  has_more: boolean;
}

export interface MongoCommandResponse {
  result_json: string;
  duration_ms: number;
}

export async function mongoFindDocuments(params: {
  connectionId: string;
  database: string;
  collection: string;
  filterJson?: string;
  sortJson?: string;
  projectionJson?: string;
  skip?: number;
  limit?: number;
}): Promise<MongoFindResponse> {
  requireTauri();
  return invoke<MongoFindResponse>("mongo_find_documents", {
    connectionId: params.connectionId,
    database: params.database,
    collection: params.collection,
    filterJson: params.filterJson ?? null,
    sortJson: params.sortJson ?? null,
    projectionJson: params.projectionJson ?? null,
    skip: params.skip ?? 0,
    limit: params.limit ?? 50,
  });
}

export async function mongoInsertDocument(
  connectionId: string,
  database: string,
  collection: string,
  docJson: string,
): Promise<string> {
  requireTauri();
  return invoke<string>("mongo_insert_document", { connectionId, database, collection, docJson });
}

export async function mongoUpdateDocument(
  connectionId: string,
  database: string,
  collection: string,
  idJson: string,
  replacementJson: string,
): Promise<number> {
  requireTauri();
  return invoke<number>("mongo_update_document", {
    connectionId,
    database,
    collection,
    idJson,
    replacementJson,
  });
}

export async function mongoDeleteDocuments(
  connectionId: string,
  database: string,
  collection: string,
  idsJson: string[],
): Promise<number> {
  requireTauri();
  return invoke<number>("mongo_delete_documents", {
    connectionId,
    database,
    collection,
    idsJson,
  });
}

export async function mongoCreateCollection(
  connectionId: string,
  database: string,
  collection: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("mongo_create_collection", { connectionId, database, collection });
}

export async function mongoDropCollection(
  connectionId: string,
  database: string,
  collection: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("mongo_drop_collection", { connectionId, database, collection });
}

export async function mongoAggregate(
  connectionId: string,
  database: string,
  collection: string,
  pipelineJson: string,
  maxDocs?: number,
): Promise<MongoCommandResponse> {
  requireTauri();
  return invoke<MongoCommandResponse>("mongo_aggregate", {
    connectionId,
    database,
    collection,
    pipelineJson,
    maxDocs: maxDocs ?? 50,
  });
}

export async function mongoRunCommand(
  connectionId: string,
  database: string,
  commandJson: string,
  confirmDestructive = false,
): Promise<MongoCommandResponse> {
  requireTauri();
  return invoke<MongoCommandResponse>("mongo_run_command", {
    connectionId,
    database,
    commandJson,
    confirmDestructive,
  });
}

// ---------- ClickHouse Stats & MongoDB Deep Capabilities ----------

export interface ClickHousePartStat {
  partition: string;
  parts: number;
  rows: number;
  bytes_on_disk: number;
  data_uncompressed_bytes: number;
}

export interface ClickHouseTableStats {
  database: string;
  table: string;
  engine: string;
  total_parts: number;
  total_rows: number;
  total_bytes_on_disk: number;
  total_uncompressed_bytes: number;
  compression_ratio: number;
  partitions: ClickHousePartStat[];
}

export interface MongoTransferResult {
  row_count: number;
  bytes_processed: number;
  duration_ms: number;
}

export async function clickhouseTableStats(
  connectionId: string,
  database: string,
  table: string,
): Promise<ClickHouseTableStats> {
  requireTauri();
  return invoke<ClickHouseTableStats>("clickhouse_table_stats", {
    connectionId,
    database,
    table,
  });
}

export async function mongoCreateIndex(
  connectionId: string,
  database: string,
  collection: string,
  keysJson: string,
  unique = false,
  name?: string | null,
): Promise<string> {
  requireTauri();
  return invoke<string>("mongo_create_index", {
    connectionId,
    database,
    collection,
    keysJson,
    unique,
    name: name ?? null,
  });
}

export async function mongoDropIndex(
  connectionId: string,
  database: string,
  collection: string,
  indexName: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("mongo_drop_index", {
    connectionId,
    database,
    collection,
    indexName,
  });
}

export async function mongoExportCollection(
  connectionId: string,
  database: string,
  collection: string,
  outputPath: string,
  format: "json" | "ndjson",
  filterJson?: string | null,
): Promise<MongoTransferResult> {
  requireTauri();
  return invoke<MongoTransferResult>("mongo_export_collection", {
    connectionId,
    database,
    collection,
    outputPath,
    format,
    filterJson: filterJson ?? null,
  });
}

export async function mongoImportCollection(
  connectionId: string,
  database: string,
  collection: string,
  inputPath: string,
  format: "json" | "ndjson",
): Promise<MongoTransferResult> {
  requireTauri();
  return invoke<MongoTransferResult>("mongo_import_collection", {
    connectionId,
    database,
    collection,
    inputPath,
    format,
  });
}

export async function redisExecuteCommand(
  connectionId: string,
  db: number,
  commandLine: string,
  confirmDestructive = false,
): Promise<RedisCommandOutput> {
  requireTauri();
  return invoke<RedisCommandOutput>("redis_execute_command", {
    connectionId,
    db,
    commandLine,
    confirmDestructive,
  });
}

export async function redisGetServerInfo(connectionId: string): Promise<RedisServerInfo> {
  requireTauri();
  return invoke<RedisServerInfo>("redis_get_server_info", { connectionId });
}

// ---------- Milestone 4C: Schema Diff & Migration SQL ----------

export interface SchemaEndpoint {
  connection_id: string;
  database: string;
  schema?: string | null;
}

export interface SchemaDiffOptions {
  include_drops: boolean;
  include_views: boolean;
  ignore_comments: boolean;
  ignore_table_options: boolean;
}

export type DiffObjectKind = "table" | "view";
export type DiffAction = "create" | "alter" | "drop";

export interface SchemaDiffItem {
  id: string;
  kind: DiffObjectKind;
  action: DiffAction;
  name: string;
  statements: string[];
  changes: string[];
  destructive: boolean;
}

export interface SchemaDiffResult {
  source_engine: string;
  target_engine: string;
  items: SchemaDiffItem[];
  identical_tables: number;
  identical_views: number;
  duration_ms: number;
}

export interface SchemaDiffApplyResult {
  executed_statements: number;
  duration_ms: number;
}

export async function compareSchemas(
  source: SchemaEndpoint,
  target: SchemaEndpoint,
  options?: SchemaDiffOptions,
): Promise<SchemaDiffResult> {
  requireTauri();
  return invoke<SchemaDiffResult>("compare_schemas", {
    source,
    target,
    options: options ?? null,
  });
}

export async function applySchemaDiff(
  target: SchemaEndpoint,
  statements: string[],
  confirmDestructive = false,
): Promise<SchemaDiffApplyResult> {
  requireTauri();
  return invoke<SchemaDiffApplyResult>("apply_schema_diff", {
    target,
    statements,
    confirmDestructive,
  });
}

// ---------- Milestone 4D: ER Diagram & Mock Data Generator ----------

export interface ErColumn {
  name: string;
  column_type: string;
  nullable: boolean;
  primary_key: boolean;
  foreign_key: boolean;
  unique: boolean;
}

export interface ErTableNode {
  name: string;
  comment: string;
  columns: ErColumn[];
}

export interface ErRelation {
  id: string;
  name: string;
  source_table: string;
  source_columns: string[];
  target_table: string;
  target_columns: string[];
  cardinality: string;
  on_delete: string;
  on_update: string;
}

export interface ErDiagramResponse {
  engine: string;
  database: string;
  schema: string | null;
  tables: ErTableNode[];
  relations: ErRelation[];
  duration_ms: number;
}

export type MockRuleKind =
  | { kind: "skip" }
  | { kind: "sequence"; start: number; step: number }
  | { kind: "uuid" }
  | { kind: "int_range"; min: number; max: number }
  | { kind: "float_range"; min: number; max: number; decimals: number }
  | { kind: "bool" }
  | { kind: "name" }
  | { kind: "email" }
  | { kind: "phone" }
  | { kind: "word" }
  | { kind: "sentence" }
  | { kind: "text_template"; template: string }
  | { kind: "date_range"; start: string; end: string }
  | { kind: "date_time_range"; start: string; end: string }
  | { kind: "enum_values"; values: string[] }
  | { kind: "foreign_key_sample"; ref_table: string; ref_column: string }
  | { kind: "static"; value: string };

export interface MockColumnConfig {
  column: string;
  column_type: string;
  nullable: boolean;
  rule: MockRuleKind;
  null_ratio: number;
}

export interface MockGenerateInput {
  columns: MockColumnConfig[];
  row_count: number;
  batch_size?: number | null;
  seed?: number | null;
}

export interface MockPreviewResponse {
  columns: string[];
  rows: (string | null)[][];
}

export interface MockGenerateResult {
  inserted_rows: number;
  cancelled: boolean;
  duration_ms: number;
}

export async function getErDiagram(
  connectionId: string,
  database: string,
  schema?: string | null,
): Promise<ErDiagramResponse> {
  requireTauri();
  return invoke<ErDiagramResponse>("get_er_diagram", {
    connectionId,
    database,
    schema: schema ?? null,
  });
}

export async function saveErExportFile(
  filePath: string,
  format: "svg" | "png",
  contentBase64: string,
): Promise<number> {
  requireTauri();
  return invoke<number>("save_er_export_file", {
    filePath,
    format,
    contentBase64,
  });
}

export async function inferMockRules(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<MockColumnConfig[]> {
  requireTauri();
  return invoke<MockColumnConfig[]>("infer_mock_rules", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function previewMockData(
  connectionId: string,
  database: string,
  table: string,
  input: MockGenerateInput,
  schema?: string | null,
): Promise<MockPreviewResponse> {
  requireTauri();
  return invoke<MockPreviewResponse>("preview_mock_data", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
    input,
  });
}

export async function generateMockData(params: {
  connectionId: string;
  database: string;
  table: string;
  schema?: string | null;
  input: MockGenerateInput;
  taskId: string;
}): Promise<MockGenerateResult> {
  requireTauri();
  return invoke<MockGenerateResult>("generate_mock_data", {
    connectionId: params.connectionId,
    database: params.database,
    table: params.table,
    schema: params.schema ?? null,
    input: params.input,
    taskId: params.taskId,
  });
}

// ---------- Milestone 5A: Local MCP Server ----------

export interface McpConfig {
  port: number;
  auto_start: boolean;
  read_only: boolean;
  max_rows: number;
  allowed_connection_ids: string[];
}

export interface McpStatus {
  running: boolean;
  endpoint_url: string;
  config: McpConfig;
  has_token: boolean;
  token_preview: string;
  oauth_pairing_code?: string | null;
  request_count: number;
  last_error: string | null;
}

export interface McpAuditEntry {
  id: number;
  timestamp: string;
  method: string;
  tool: string | null;
  connection_id: string | null;
  summary: string;
  ok: boolean;
  duration_ms: number;
  error: string | null;
}

export async function getMcpStatus(): Promise<McpStatus> {
  requireTauri();
  return invoke<McpStatus>("get_mcp_status");
}

export async function getMcpToken(): Promise<string> {
  requireTauri();
  return invoke<string>("get_mcp_token");
}

export async function updateMcpConfig(config: McpConfig): Promise<McpStatus> {
  requireTauri();
  return invoke<McpStatus>("update_mcp_config", { config });
}

export async function startMcpServer(): Promise<McpStatus> {
  requireTauri();
  return invoke<McpStatus>("start_mcp_server");
}

export async function stopMcpServer(): Promise<McpStatus> {
  requireTauri();
  return invoke<McpStatus>("stop_mcp_server");
}

export async function rotateMcpToken(): Promise<string> {
  requireTauri();
  return invoke<string>("rotate_mcp_token");
}

export async function listMcpAuditLogs(): Promise<McpAuditEntry[]> {
  if (!isTauriRuntime()) return [];
  return invoke<McpAuditEntry[]>("list_mcp_audit_logs");
}

export async function clearMcpAuditLogs(): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>("clear_mcp_audit_logs");
}

export interface McpOAuthGrantSummary {
  id: string;
  client_id: string;
  client_name: string;
  read_only: boolean;
  created_at: string;
  last_used_at: string | null;
}

export async function listMcpOAuthGrants(): Promise<McpOAuthGrantSummary[]> {
  if (!isTauriRuntime()) return [];
  return invoke<McpOAuthGrantSummary[]>("list_mcp_oauth_grants");
}

export async function revokeMcpOAuthGrant(id: string): Promise<boolean> {
  requireTauri();
  return invoke<boolean>("revoke_mcp_oauth_grant", { id });
}

export async function revokeAllMcpOAuthGrants(): Promise<void> {
  requireTauri();
  await invoke<void>("revoke_all_mcp_oauth_grants");
}

// ---------- Phase 5B–5D: Built-in AI Assistant ----------

export type AiProviderKind = "openai_compatible" | "ollama" | "anthropic" | "gemini";

export type AiTaskKind =
  | "chat"
  | "generate_sql"
  | "explain_or_rewrite"
  | "fix_sql_error"
  | "analyze_explain"
  | "review_migration"
  | "generate_redis_cmd"
  | "generate_mongo_query";

export interface AiChatMessage {
  role: "user" | "assistant";
  content: string;
}

export interface AiProfileSummary {
  id: string;
  name: string;
  provider: AiProviderKind;
  base_url: string;
  model: string;
  temperature: number;
  max_tokens: number;
  timeout_secs: number;
  is_default: boolean;
  proxy: ProxyConfig;
  accept_invalid_certs: boolean;
  has_api_key: boolean;
  has_proxy_password: boolean;
}

export interface SaveAiProfileInput {
  id?: string | null;
  name: string;
  provider: AiProviderKind;
  base_url: string;
  model: string;
  temperature: number;
  max_tokens: number;
  timeout_secs: number;
  is_default: boolean;
  proxy: ProxyConfig;
  accept_invalid_certs: boolean;
  api_key?: string | null;
  proxy_password?: string | null;
}

export interface AiAssistRequest {
  profile_id?: string | null;
  task: AiTaskKind;
  prompt: string;
  history?: AiChatMessage[];
  locale?: string | null;
  connection_id?: string | null;
  database?: string | null;
  schema?: string | null;
  db_type?: string | null;
  sql?: string | null;
  error_message?: string | null;
  explain_text?: string | null;
}

export interface AiStreamChunk {
  task_id: string;
  delta: string;
  done: boolean;
  error: string | null;
}

export interface AiAssistResponse {
  full_text: string;
  extracted_sql: string | null;
  included_tables: string[];
  cancelled: boolean;
  duration_ms: number;
}

export interface AiTestResult {
  reply: string;
  latency_ms: number;
}

export async function onAiStream(handler: (chunk: AiStreamChunk) => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<AiStreamChunk>("ai-stream", (event) => handler(event.payload));
}

export async function listAiProfiles(): Promise<AiProfileSummary[]> {
  if (!isTauriRuntime()) return [];
  return invoke<AiProfileSummary[]>("list_ai_profiles");
}

export async function saveAiProfile(input: SaveAiProfileInput): Promise<AiProfileSummary> {
  requireTauri();
  return invoke<AiProfileSummary>("save_ai_profile", { input });
}

export async function deleteAiProfile(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_ai_profile", { id });
}

export async function testAiProfile(profileId: string): Promise<AiTestResult> {
  requireTauri();
  return invoke<AiTestResult>("test_ai_profile", { profileId });
}

export async function runAiAssist(
  request: AiAssistRequest,
  taskId: string,
): Promise<AiAssistResponse> {
  requireTauri();
  return invoke<AiAssistResponse>("run_ai_assist", { request, taskId });
}

// ---------- Database & Schema DDL ----------

export async function createDatabase(
  connectionId: string,
  name: string,
  charset?: string | null,
  collation?: string | null,
): Promise<void> {
  requireTauri();
  await invoke<void>("create_database", {
    connectionId,
    name,
    charset: charset ?? null,
    collation: collation ?? null,
  });
}

export async function dropDatabase(connectionId: string, database: string): Promise<void> {
  requireTauri();
  await invoke<void>("drop_database", { connectionId, database });
}

export async function createSchema(
  connectionId: string,
  database: string,
  schema: string,
): Promise<void> {
  requireTauri();
  await invoke<void>("create_schema", { connectionId, database, schema });
}

export async function dropSchema(
  connectionId: string,
  database: string,
  schema: string,
  cascade: boolean,
): Promise<void> {
  requireTauri();
  await invoke<void>("drop_schema", { connectionId, database, schema, cascade });
}

// ---------- Data Diff & Data Sync ----------

export interface DataEndpoint {
  connection_id: string;
  database: string;
  schema?: string | null;
  table: string;
}

export interface DataDiffOptions {
  key_columns?: string[];
  ignore_columns?: string[];
  include_inserts: boolean;
  include_updates: boolean;
  include_deletes: boolean;
  ignore_whitespace: boolean;
  max_rows_per_side: number;
  max_diff_rows?: number;
}

export type DataRowDiffKind = "insert" | "update" | "delete";

export interface DataDiffRow {
  id: string;
  kind: DataRowDiffKind;
  key_display: string;
  key_values: ColumnValueInput[];
  source_values: CellValue[] | null;
  target_values: CellValue[] | null;
  changed_indices: number[];
  mutation: TableMutation;
}

export interface DataDiffResult {
  source_engine: string;
  target_engine: string;
  key_columns: string[];
  compare_columns: string[];
  source_only_columns: string[];
  target_only_columns: string[];
  source_row_count: number;
  target_row_count: number;
  source_truncated: boolean;
  target_truncated: boolean;
  diff_rows_truncated: boolean;
  insert_count: number;
  update_count: number;
  delete_count: number;
  identical_count: number;
  rows: DataDiffRow[];
  duration_ms: number;
}

export interface DataSyncApplyResult {
  inserted: number;
  updated: number;
  deleted: number;
  duration_ms: number;
}

export interface TableKeySuggestion {
  columns: string[];
  primary_key: string[];
  unique_keys: string[][];
}

export async function inspectTableKeys(
  connectionId: string,
  database: string,
  table: string,
  schema?: string | null,
): Promise<TableKeySuggestion> {
  requireTauri();
  return invoke<TableKeySuggestion>("inspect_table_keys", {
    connectionId,
    database,
    table,
    schema: schema ?? null,
  });
}

export async function compareTableData(
  source: DataEndpoint,
  target: DataEndpoint,
  options: DataDiffOptions,
  taskId: string,
): Promise<DataDiffResult> {
  requireTauri();
  return invoke<DataDiffResult>("compare_table_data", {
    source,
    target,
    options,
    taskId,
  });
}

export async function previewDataSyncSql(
  target: DataEndpoint,
  mutations: TableMutation[],
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("preview_data_sync_sql", {
    target,
    mutations,
  });
}

export async function applyDataSync(
  target: DataEndpoint,
  mutations: TableMutation[],
  confirmDestructive?: boolean,
): Promise<DataSyncApplyResult> {
  requireTauri();
  return invoke<DataSyncApplyResult>("apply_data_sync", {
    target,
    mutations,
    confirmDestructive: confirmDestructive ?? false,
  });
}

// ---------- Phase 6 P5: Task Profiles, Users & Privileges, Workspace Bundle ----------

export type TaskProfileKind =
  | "export_table"
  | "export_query"
  | "export_sql_dump"
  | "schema_diff"
  | "data_diff"
  | "pipeline";

export interface TaskProfile {
  id: string;
  name: string;
  kind: TaskProfileKind;
  description: string;
  config_json: string;
  created_at: string;
  updated_at: string;
  last_run_at: string | null;
  last_status: string | null;
}

export interface TaskRun {
  id: string;
  profile_id: string;
  status: string;
  summary: string;
  error_message: string | null;
  duration_ms: number;
  executed_at: string;
}

export async function listTaskProfiles(): Promise<TaskProfile[]> {
  if (!isTauriRuntime()) return [];
  return invoke<TaskProfile[]>("list_task_profiles");
}

export async function saveTaskProfile(input: {
  id?: string | null;
  name: string;
  kind: TaskProfileKind;
  description?: string;
  config_json: string;
}): Promise<TaskProfile> {
  requireTauri();
  return invoke<TaskProfile>("save_task_profile", {
    id: input.id ?? null,
    name: input.name,
    kind: input.kind,
    description: input.description ?? null,
    configJson: input.config_json,
  });
}

export async function deleteTaskProfile(id: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_task_profile", { id });
}

export async function listTaskRuns(profileId?: string | null, limit = 50): Promise<TaskRun[]> {
  if (!isTauriRuntime()) return [];
  return invoke<TaskRun[]>("list_task_runs", {
    profileId: profileId ?? null,
    limit,
  });
}

export async function clearTaskRuns(profileId?: string | null): Promise<void> {
  requireTauri();
  await invoke<void>("clear_task_runs", { profileId: profileId ?? null });
}

export async function runTaskProfile(profileId: string, taskId?: string | null): Promise<TaskRun> {
  requireTauri();
  return invoke<TaskRun>("run_task_profile", {
    profileId,
    taskId: taskId ?? null,
  });
}

export interface TaskSchedule {
  id: string;
  profile_id: string;
  enabled: boolean;
  schedule_kind: "interval" | "cron";
  interval_secs?: number | null;
  cron_expr?: string | null;
  retention_max_runs: number;
  retention_max_days: number;
  notify_on_failure: boolean;
  last_triggered_at?: string | null;
  next_run_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface TaskRunEvent {
  profile_id: string;
  profile_name: string;
  status: string;
  summary: string;
  error_message?: string | null;
  duration_ms: number;
  scheduled: boolean;
  notify_on_failure: boolean;
}

export interface SchedulerStatus {
  enabled: boolean;
  active_schedules: number;
  running_profiles: string[];
}

export async function listTaskSchedules(): Promise<TaskSchedule[]> {
  if (!isTauriRuntime()) return [];
  return invoke<TaskSchedule[]>("list_task_schedules");
}

export async function saveTaskSchedule(input: {
  profile_id: string;
  enabled: boolean;
  schedule_kind: "interval" | "cron";
  interval_secs?: number | null;
  cron_expr?: string | null;
  retention_max_runs: number;
  retention_max_days: number;
  notify_on_failure: boolean;
}): Promise<TaskSchedule> {
  requireTauri();
  return invoke<TaskSchedule>("save_task_schedule", {
    profileId: input.profile_id,
    enabled: input.enabled,
    scheduleKind: input.schedule_kind,
    intervalSecs: input.interval_secs ?? null,
    cronExpr: input.cron_expr ?? null,
    retentionMaxRuns: input.retention_max_runs,
    retentionMaxDays: input.retention_max_days,
    notifyOnFailure: input.notify_on_failure,
  });
}

export async function deleteTaskSchedule(profileId: string): Promise<void> {
  requireTauri();
  await invoke<void>("delete_task_schedule", { profileId });
}

export async function previewCronSchedule(cronExpr: string): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("preview_cron_schedule", { cronExpr });
}

export async function getSchedulerStatus(): Promise<SchedulerStatus> {
  if (!isTauriRuntime()) {
    return { enabled: true, active_schedules: 0, running_profiles: [] };
  }
  return invoke<SchedulerStatus>("get_scheduler_status");
}

export async function setSchedulerEnabled(enabled: boolean): Promise<SchedulerStatus> {
  requireTauri();
  return invoke<SchedulerStatus>("set_scheduler_enabled", { enabled });
}

export async function applyTaskRetention(
  profileId: string,
  maxRuns: number,
  maxDays: number,
): Promise<number> {
  requireTauri();
  return invoke<number>("apply_task_retention", {
    profileId,
    maxRuns,
    maxDays,
  });
}

export interface DbUserInfo {
  name: string;
  host: string | null;
  is_superuser: boolean;
  can_login: boolean;
  is_locked: boolean;
  auth_plugin: string | null;
  roles: string[];
  summary: string;
}

export interface DbUserGrant {
  scope: string;
  privileges: string[];
  grant_option: boolean;
  raw_sql: string;
}

export type UserManagementAction =
  | {
      kind: "create_user";
      username: string;
      host?: string | null;
      password?: string | null;
      is_superuser?: boolean;
      can_login?: boolean;
      default_database?: string | null;
    }
  | {
      kind: "alter_password";
      username: string;
      host?: string | null;
      password: string;
    }
  | {
      kind: "drop_user";
      username: string;
      host?: string | null;
    }
  | {
      kind: "change_privileges";
      username: string;
      host?: string | null;
      mode: "grant" | "revoke";
      privileges: string[];
      database?: string | null;
      schema?: string | null;
      table?: string | null;
      with_grant_option?: boolean;
    };

export async function listDbUsers(connectionId: string): Promise<DbUserInfo[]> {
  requireTauri();
  return invoke<DbUserInfo[]>("list_db_users", { connectionId });
}

export async function listDbUserGrants(
  connectionId: string,
  username: string,
  host?: string | null,
  database?: string | null,
): Promise<DbUserGrant[]> {
  requireTauri();
  return invoke<DbUserGrant[]>("list_db_user_grants", {
    connectionId,
    username,
    host: host ?? null,
    database: database ?? null,
  });
}

export async function previewUserManagementSql(
  connectionId: string,
  action: UserManagementAction,
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("preview_user_management_sql", { connectionId, action });
}

export async function applyUserManagement(
  connectionId: string,
  action: UserManagementAction,
): Promise<string[]> {
  requireTauri();
  return invoke<string[]>("apply_user_management", { connectionId, action });
}

export interface WorkspaceBundleExportOptions {
  output_path: string;
  mode: "sanitized" | "encrypted";
  passphrase?: string | null;
  include_connections: boolean;
  include_snippets: boolean;
  include_task_profiles: boolean;
  include_settings: boolean;
}

export interface WorkspaceBundleExportResult {
  output_path: string;
  mode: string;
  bytes_written: number;
  groups_count: number;
  connections_count: number;
  snippets_count: number;
  task_profiles_count: number;
  settings_count: number;
}

export interface WorkspaceBundlePreview {
  mode: string;
  exported_at: string;
  groups_count: number;
  connections_count: number;
  snippets_count: number;
  task_profiles_count: number;
  settings_count: number;
  includes_secrets: boolean;
}

export interface WorkspaceBundleImportOptions {
  input_path: string;
  passphrase?: string | null;
  conflict_strategy: "skip" | "overwrite";
}

export interface WorkspaceBundleImportResult {
  groups_imported: number;
  connections_imported: number;
  snippets_imported: number;
  task_profiles_imported: number;
  settings_imported: number;
  skipped: number;
}

export async function exportWorkspaceBundle(
  options: WorkspaceBundleExportOptions,
): Promise<WorkspaceBundleExportResult> {
  requireTauri();
  return invoke<WorkspaceBundleExportResult>("export_workspace_bundle", { options });
}

export async function previewWorkspaceBundle(
  inputPath: string,
  passphrase?: string | null,
): Promise<WorkspaceBundlePreview> {
  requireTauri();
  return invoke<WorkspaceBundlePreview>("preview_workspace_bundle", {
    inputPath,
    passphrase: passphrase ?? null,
  });
}

export async function importWorkspaceBundle(
  options: WorkspaceBundleImportOptions,
): Promise<WorkspaceBundleImportResult> {
  requireTauri();
  return invoke<WorkspaceBundleImportResult>("import_workspace_bundle", { options });
}

export interface SqlFileContent {
  path: string;
  content: string;
  size_bytes: number;
}

export async function readSqlFile(path: string): Promise<SqlFileContent> {
  requireTauri();
  return invoke<SqlFileContent>("read_sql_file", { path });
}

export async function writeSqlFile(path: string, content: string): Promise<number> {
  requireTauri();
  return invoke<number>("write_sql_file", { path, content });
}

export interface DbSearchOptions {
  database?: string | null;
  schema?: string | null;
  query: string;
  search_tables?: boolean;
  search_views?: boolean;
  search_columns?: boolean;
  search_routines?: boolean;
  search_triggers?: boolean;
  case_sensitive?: boolean;
  max_results?: number;
}

export interface DbSearchHit {
  database: string;
  schema?: string | null;
  object_type: "table" | "view" | "column" | "procedure" | "function" | "trigger" | string;
  object_name: string;
  parent_name?: string | null;
  matched_in: "name" | "definition" | "comment" | string;
  snippet: string;
}

export interface DbSearchResult {
  hits: DbSearchHit[];
  truncated: boolean;
  duration_ms: number;
  scanned_objects: number;
}

export async function searchDatabaseObjects(
  connectionId: string,
  options: DbSearchOptions,
): Promise<DbSearchResult> {
  requireTauri();
  return invoke<DbSearchResult>("search_database_objects", { connectionId, options });
}

export interface DataTransferRequest {
  source_connection_id: string;
  source_database?: string | null;
  source_schema?: string | null;
  source_table?: string | null;
  source_sql?: string | null;
  target_connection_id: string;
  target_database?: string | null;
  target_schema?: string | null;
  target_table: string;
  create_table: boolean;
  truncate_target: boolean;
  batch_size?: number;
  max_rows?: number;
  task_id: string;
}

export interface DataTransferResult {
  transferred_rows: number;
  batches: number;
  table_created: boolean;
  truncated_target: boolean;
  source_truncated: boolean;
  duration_ms: number;
  cancelled: boolean;
}

export async function transferDataDirect(
  request: DataTransferRequest,
): Promise<DataTransferResult> {
  requireTauri();
  return invoke<DataTransferResult>("transfer_data_direct", { request });
}

export interface SshKnownHost {
  endpoint: string;
  fingerprint: string;
}

export async function lockVault(): Promise<void> {
  requireTauri();
  return invoke<void>("lock_vault");
}

export async function listSshKnownHosts(): Promise<SshKnownHost[]> {
  requireTauri();
  return invoke<SshKnownHost[]>("list_ssh_known_hosts");
}

export async function removeSshKnownHost(endpoint: string): Promise<boolean> {
  requireTauri();
  return invoke<boolean>("remove_ssh_known_host", { endpoint });
}

export async function clearSshKnownHosts(): Promise<number> {
  requireTauri();
  return invoke<number>("clear_ssh_known_hosts");
}

export interface MetricKv {
  label: string;
  value: string;
}

export interface ServerMetricsSnapshot {
  timestamp_ms: number;
  engine: string;
  uptime_secs?: number | null;
  connections_active: number;
  connections_total: number;
  connections_max?: number | null;
  queries_total?: number | null;
  instant_ops_per_sec?: number | null;
  memory_used_bytes?: number | null;
  cache_hit_ratio?: number | null;
  bytes_in_total?: number | null;
  bytes_out_total?: number | null;
  extra_kpis: MetricKv[];
}

export interface LockWaitInfo {
  waiting_pid: string;
  waiting_user: string;
  waiting_query: string;
  blocking_pid: string;
  blocking_user: string;
  blocking_query: string;
  wait_duration_ms: number;
  lock_type: string;
  object_name?: string | null;
}

export interface SlowQueryEntry {
  digest: string;
  database?: string | null;
  calls: number;
  total_time_ms: number;
  avg_time_ms: number;
  max_time_ms?: number | null;
  rows_examined?: number | null;
}

export interface ServerDiagnosticsReport {
  locks: LockWaitInfo[];
  slow_queries: SlowQueryEntry[];
  locks_note?: string | null;
  slow_queries_note?: string | null;
}

export async function getServerMetrics(connectionId: string): Promise<ServerMetricsSnapshot> {
  requireTauri();
  return invoke<ServerMetricsSnapshot>("get_server_metrics", { connectionId });
}

export async function getServerDiagnostics(
  connectionId: string,
  limit?: number,
): Promise<ServerDiagnosticsReport> {
  requireTauri();
  return invoke<ServerDiagnosticsReport>("get_server_diagnostics", {
    connectionId,
    limit: limit ?? 50,
  });
}
