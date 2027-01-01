# DbCat Development Roadmap

## Phase 0 — Portable Foundation & Workbench Skeleton (Completed)
- [x] Portable-first storage layout (`exe/data/` in release, `.dbcat-data/` in debug).
- [x] WebView2 cache isolation via `WebviewWindowBuilder::data_directory`.
- [x] Local `ChaCha20-Poly1305` credential vault (`data/vault.key`) with `zeroize` hardening.
- [x] Bundled SQLite metadata store (`data/dbcat.db`) with atomic schema migrations.
- [x] Desktop workbench shell (TopBar, resizable Sidebar, Tab Workspace, resizable Bottom Panel, StatusBar, Dark/Light themes, OS-aware shortcuts).
- [x] Zero-dependency bilingual UI (`zh-CN` / `en-US`) persisted in `dbcat.db`.
- [x] Cross-platform CI matrix (Windows, macOS, Linux), toolchain-agnostic non-polluting `start-dev.bat`, strict CSP, and local Docker test stack.

## Phase 1 — MVP: MySQL / MariaDB Core Loop (Completed)
- [x] Connection CRUD, real-time Test Connection, TLS modes, timeout, environment color tags, read-only guard (verified against MariaDB 12.3.4 & MySQL 9.7.4).
- [x] Pure-Rust MySQL / MariaDB driver (`mysql_async` + `rustls`/`ring`, isolated per-connection pools).
- [x] Lazy-loading object explorer tree (connections → databases → tables / views / routines → columns / indexes) and Show DDL.
- [x] CodeMirror 6 SQL editor (multi-tab, MySQL/MariaDB highlighting, schema-aware autocomplete, `Mod+Enter` run all / run selection).
- [x] TanStack Virtual read-only data grid (pagination, column resizing, precision-safe formatting, `NULL`/JSON/text cell inspector, copy TSV/CSV/JSON).
- [x] Query cancellation (`KILL QUERY`) and persistent query history drawer.
- [x] Connection folders/grouping UI and triggers listing (completed in Workspace Core UX).

## Phase 2 — Inline Editing & Table Designer (Completed)
- [x] Editable data grid with dirty-cell highlighting, `+ Add Row` (preserves server defaults/`AUTO_INCREMENT`), delete staging, `NULL` toggle, discard, SQL preview modal, and atomic transactional batch commit/rollback.
- [x] Visual multi-condition Filter Bar (with escaped `LIKE` wildcards) and clickable column sorting (`ASC` / `DESC`).
- [x] Visual Table Designer (Columns / Indexes / Foreign Keys / live SQL Preview) with hardened `CREATE / ALTER TABLE` DDL validation and diff generation.
- [x] Sidebar right-click context menus (New Table, Open Data, Design Table, Show DDL, Duplicate, Rename, Truncate, Drop Table/View) with confirmation dialogs.
- [x] Lazy-loaded SQL formatter (`sql-formatter`, `Mod+Shift+F`) and code-split `CodeMirror 6` / `TableDesigner` chunks.
- [x] Live E2E verified against MariaDB 12.3.4 & MySQL 9.7.4.

## Phase 3 — Productivity & Security Essentials

### Milestone 3A — Security, Tunneling & Proxy Essentials (Completed)
- [x] Per-connection HTTP / HTTPS / SOCKS5 proxy support (pure Rust, CRLF-hardened, `zeroize` credentials).
- [x] Pure-Rust SSH tunneling (`russh 0.67`, password or private key + passphrase) with **SSH over Proxy** chaining.
- [x] Custom SSL/TLS CA certificate file picker (`tauri-plugin-dialog`) and validation (`SslOpts::with_root_certs`).
- [x] Destructive-SQL confirmation guard (blocks `DELETE`/`UPDATE` without top-level `WHERE`, CTE writes, `/*!...*/` executable comments, `DROP`, `TRUNCATE`, `ALTER TABLE ... DROP`).
- [x] Optional Master Password vault mode (`Argon2id` wrapping `ChaCha20-Poly1305` DEK, async non-blocking unlock/update, IPC lock enforcement).
- [x] Pre-release SQLite Schema v2 clean reset (`encrypted_ssh_secret`, `encrypted_proxy_password`, `sql_snippets`).

### Milestone 3B — Streaming Import/Export & Navicat Migration (Completed)
- [x] Streaming Import/Export wizards (CSV, JSON/NDJSON, Excel `.xlsx`, SQL Dump) with real-time progress events, cancellation, column mapping preview, and full BIGINT/DECIMAL/binary precision.
- [x] Navicat `.ncx` connection import (pure-Rust AES-128-CBC / Blowfish decryption strictly in backend; zero plaintext secrets over IPC).

### Milestone 3C — Developer Productivity & Diagnostics (Completed)
- [x] SQL snippets library UI (`sql_snippets` CRUD, tag/title/SQL search, Insert into Query / Open in New Tab).
- [x] `Mod+K` global object search & command palette (connections, databases, tables/views, snippets, workbench actions).
- [x] `EXPLAIN` execution plan viewer (tabular + `FORMAT=JSON` views, color-coded access types, full-scan/filesort/temporary warnings).
- [x] Processlist monitor (`SHOW FULL PROCESSLIST`, Hide Sleep, auto-refresh intervals, Kill Query / Kill Session with read-only guard).

## Phase 4 — Multi-Database Expansion & Advanced Tools

### Milestone 4A — Multi-Engine Architecture, PostgreSQL & SQLite (Completed)
- [x] Multi-engine `ActiveConnection` (`DriverBackend::Mysql | Postgres | Sqlite`) and unified `CancelHandle` (`KILL QUERY` + PostgreSQL `CancelToken`).
- [x] Bundled SQLite driver (`rusqlite`) with file open/create picker, `SQLITE_OPEN_READ_ONLY` guard, tables/views/triggers/DDL, browse/filter/sort, transactional inline editing, Table Designer (direct `ALTER` + table-rebuild fallback), maintenance, `EXPLAIN QUERY PLAN`, and CSV/JSON/NDJSON/XLSX/SQL import & export.
- [x] Pure-Rust PostgreSQL driver (`tokio-postgres` + `tokio-postgres-rustls`/`ring` with SNI override over tunnels), per-database client cache + dedicated sessions, 3-level `Database → Schema → Objects` tree, exact binary `NUMERIC` decoding, cast-safe filters/mutations, Table Designer `CREATE`/`ALTER`, maintenance, dollar-quoted SQL splitting & `EXPLAIN ANALYZE` read-only protection, `EXPLAIN (FORMAT TEXT/JSON)`, `pg_stat_activity` Processlist + `pg_cancel_backend`/`pg_terminate_backend`, and CSV/JSON/NDJSON/XLSX/SQL import & export.
- [x] Navicat `.ncx` import enabled for `PGSQL`/`POSTGRESQL` and `SQLITE` (`DatabaseFileName`).
- [x] CodeMirror 6 & `sql-formatter` dialects wired for PostgreSQL & SQLite; schema selector & 3-level tree across Sidebar, TabWorkspace, TableDesigner, Export/Import modals, and CommandPalette.

### Milestone 4B — Redis Support (Completed)
- [x] Zero-extra-crate pure-Rust async RESP2 client (`redis.rs`) with plain/TLS (`rustls`/`ring`, SNI override over tunnels), ACL & legacy `AUTH`, and SSH/Proxy tunneling reuse.
- [x] Logical DB listing (`CONFIG GET databases` + `INFO keyspace` key counts), pipelined `SCAN`/`TYPE`/`TTL` key browser with Tree (`:` grouping) / Flat views, pattern & type filtering, and `Load More` pagination.
- [x] Rich type editors for `String` (Raw / Pretty JSON / Hex), `Hash`, `List`, `Set`, `ZSet`, and `Stream`, plus New Key modal, inline Rename, TTL/Persist, Delete, and `FLUSHDB`.
- [x] Interactive Redis Command Console (shell-like tokenizer, Up/Down history, read-only allowlist, streaming/pub-sub rejection, destructive command confirmation including `DEBUG`/`SLAVEOF`/`REPLICAOF`).
- [x] Server Info dashboard (`INFO` KPI cards + collapsible sections) and `CLIENT LIST` / `CLIENT KILL ID` integration in ProcesslistMonitor.
- [x] Navicat `.ncx` import enabled for `REDIS`.

### Milestone 4C — Schema Diff & Migration SQL Generator (Completed)
- [x] Pure-Rust schema diff engine (`schema_diff.rs`) supporting MySQL/MariaDB (cross-compatible), PostgreSQL (cross-schema & cross-DB, including FK constraint diffs), and SQLite.
- [x] Table and view comparison with `include_drops`, `include_views`, `ignore_comments`, and `ignore_table_options` toggles.
- [x] Lazy-loaded `SchemaDiffTab` UI with Source/Target selectors, Swap, diff filter/selection, combined Migration SQL preview, Copy SQL, Open in Query Tab, and Apply to Target with read-only & destructive confirmation guards.

### Milestone 4D — ER Diagram Viewer & Mock Data Generator (Completed)
- [x] Zero-extra-dependency pure-Rust ER diagram metadata builder (`er_diagram.rs`) with PK/FK/unique detection, `1:1`/`1:N` cardinality inference, bounded concurrent schema loading, and validated SVG/PNG export writer.
- [x] Lazy-loaded pure SVG interactive `ErDiagramTab` (topological layered auto-layout, draggable cards, pan/zoom/fit, table filter panel, relation highlight, double-click open table, standalone SVG & 2x Canvas PNG export).
- [x] Zero-extra-dependency mock data generator (`mock_data.rs`) with `SplitMix64` PRNG, auto rule inference (`skip`/`sequence`/`uuid`/`int_range`/`float_range`/`bool`/`name`/`email`/`phone`/`word`/`sentence`/`text_template`/`date_range`/`date_time_range`/`enum_values`/`foreign_key_sample`/`static`), `varchar(N)` length clamping, FK sampling, `NULL` ratio, read-only guard, and batched parameterized streaming inserts reusing `TransferManager` progress & cancellation.
- [x] Lazy-loaded `MockDataModal` wired from table toolbar & Sidebar context menu, with editable column rules, 5-row live preview, progress bar, cancel button, and auto table refresh.

### Data Diff & Sync (Completed)
- [x] Cross-engine row-level data diff & sync engine (`data_diff.rs`) supporting MySQL, MariaDB, PostgreSQL, and SQLite (same-engine & cross-engine) with auto PK/unique key inspection, custom key & ignored column configuration, duplicate-key & binary/BLOB guards, normalized numeric/boolean/JSON/datetime comparison, cooperative cancellation & progress events, minimal column `UPDATE` diffs, and atomic transactional sync reusing read-only & `DESTRUCTIVE_DATA_SYNC` confirmation guards.
- [x] Lazy-loaded `DataDiffTab` UI wired from `TopBar`, `Sidebar` (DB/schema/table context menus), and `CommandPalette`, featuring cell-level diff highlights, side-by-side row inspector, filter/search/selection, capped SQL preview, Copy SQL, Open in Query, and AI Review.

### Milestone P2A — ClickHouse Support (Completed)
- [x] Zero-extra-crate pure-Rust async HTTP/HTTPS ClickHouse driver (`clickhouse.rs`) with plain/TLS (`rustls`/`ring`, custom CA & SNI override over tunnels), `X-ClickHouse-User`/`X-ClickHouse-Key` auth headers, chunked response reader (64 MB cap), and precision-safe `JSONCompact` decoding (`UInt64`/`Int128`/`Decimal`/`Nullable`/`LowCardinality`/`Array`/`Map`/`DateTime`).
- [x] Databases (`CREATE`/`DROP` with protected DB guards), tables/views/SQL UDFs, columns/indexes (`PRIMARY KEY`/`ORDER BY`/`PARTITION BY`/skipping indices), `SHOW CREATE`, filtered/sorted pagination, read-only SQL execution (`readonly=1` + keyword guard), query cancellation (`KILL QUERY`), `EXPLAIN PLAN`, `system.processes`, and table maintenance (duplicate/rename/truncate/drop).
- [x] Integrated across `ConnectionModal` (6-engine selector), `DbEngineIcon`, `Sidebar`, `TabWorkspace`, `mcp.rs`, `ai.rs` schema context, and Navicat `.ncx` import.

### Milestone P2B — SQL Server (MSSQL) Support (Completed)
- [x] Zero-extra-crate pure-Rust async TDS 7.4 driver (`mssql.rs`) with Pre-Login `TdsTlsAdapter` supporting all 4 MSSQL encryption modes (`ENCRYPT_OFF` login-only TLS, `ENCRYPT_ON`, `ENCRYPT_NOT_SUP`, `ENCRYPT_REQ`), custom CA & SNI override over tunnels, `LOGIN7` password obfuscation, and full token stream decoding (`DECIMAL`/`NUMERIC`, `GUID`, `DATE`/`TIME`/`DATETIME2`/`DATETIMEOFFSET`, PLP `MAX`, `NBCROW`).
- [x] 3-level `Database → Schema → Objects` tree, `[ident]` quoting, `GO` batch splitting, `OBJECT_DEFINITION`, `OFFSET/FETCH` pagination, read-only T-SQL guard, `KILL <spid>` cancellation, `SHOWPLAN_TEXT` explain plans, `sys.dm_exec_sessions` processlist, table maintenance, Navicat `.ncx` (`MSSQL`/`SQLSERVER`) import, MCP & AI schema-context integration, and CodeMirror `MSSQL` + `tsql` formatter dialects.

### Milestone P2C — MongoDB Support (Completed)
- [x] Zero-extra-crate pure-Rust async `OP_MSG` (`2013`) + BSON + `SCRAM-SHA-256` driver (`mongo.rs`, reusing `ring 0.17` from `Cargo.lock`) with IEEE 754-2008 BID `Decimal128`, Extended JSON round-trip, `authSource=admin` + database fallback, TLS/CA/SNI support, and protected DB guards (`admin`/`local`/`config`).
- [x] Lazy-loaded `MongoBrowserTab` (Documents JSON/Table toggle + Insert/Edit/Delete + Filter/Sort/Projection/Pagination, Aggregation pipeline runner with read-only `$out`/`$merge` block, Command Console with read-only allowlist & destructive confirmation), `currentOp`/`killOp` processlist integration, Navicat `.ncx` (`MONGODB`/`MONGO`) import, MCP & AI metadata-only schema sampling integration.

### Upcoming Milestones
- All Phase P2 engines (ClickHouse, SQL Server, MongoDB) completed.

## Phase 6 — Deep Engine Parity, Workbench Pro & Automation

### Milestone P3 — New Engine Deep Capabilities (Completed)
- [x] **SQL Server (MSSQL)**: Transactional inline row editing (`preview_mutations_sql` / `apply_mutations` with `XACT_ABORT` rollback), `get_table_design` with FK metadata for ER Diagrams, streaming table & query export (CSV/JSON/NDJSON/XLSX/SQL).
- [x] **ClickHouse**: Streaming table & query export (CSV/JSON/NDJSON/XLSX/SQL), `system.parts` partition & compression storage statistics viewer (`clickhouse_table_stats`).
- [x] **MongoDB**: Visual index management (`createIndexes` / `dropIndexes` protecting `_id_`), JSON/NDJSON collection import & export, AI filter/aggregation generation (`generate_mongo_query`), and read-only MCP `mongo_inspect` tool (`find`/`count`/`aggregate`/`list_indexes`).

### Milestone P4 — SQL Editor & Result Grid Pro (Completed)
- [x] Run Current Statement (execute only the statement under cursor via `Mod+Shift+Enter` or toolbar button, respecting quotes, comments, dollar quotes, compound `BEGIN ... END` blocks, and MSSQL `GO` batches).
- [x] Single-record vertical Form View (`RecordFormView`, Navicat-style row inspection & inline editing with `NULL` toggle, field search, and prev/next navigation).
- [x] Local result-grid filter/search & dialect-aware copy-as-SQL (`INSERT` / `UPDATE` / `IN (...)` across MySQL/MariaDB/PostgreSQL/SQLite/ClickHouse/MSSQL).
- [x] Zero-dependency lightweight SVG Chart View (`ResultChartView`: Bar / Line / Pie charts with auto numeric column detection, duplicate-label sum aggregation, Top-N cap, and interactive hover tooltips) directly inside query results.

### Milestone P5 — Data Operations & Administration (Completed)
- [x] Saved Task Profiles / Batch Jobs (`task_profiles` & `task_runs` tables, reusable `export_table`/`export_query`/`export_sql_dump`/`schema_diff`/`data_diff` profiles, multi-select batch execution, run history capped at 50/profile, and "Save as Task Profile" shortcut from `ExportModal`).
- [x] Users & Privileges management UI (`driver/users.rs` + `UsersPrivilegesModal` for MySQL / MariaDB / PostgreSQL / SQL Server with masked SQL preview, strict privilege allowlists, protected system account guards, and read-only enforcement).
- [x] Sanitized / master-password-encrypted Workspace Config Export/Import bundle (`workspace_bundle.rs` + `WorkspaceBundleModal` using Argon2id + ChaCha20-Poly1305, strict settings allowlist excluding AI/MCP tokens & session drafts, preview, and `skip`/`overwrite` conflict resolution preserving local secrets on sanitized imports).

### Milestone P6 — AI Copilot & MCP Expansion (Completed)
- [x] Multi-turn conversational AI sidebar (`AiCopilotSidebar`, `AiTaskKind::Chat`, rolling 20-turn history normalized across OpenAI/Ollama/Anthropic/Gemini) with ClickHouse dialect instructions & index (`PRIMARY KEY`/`ORDER BY`/`PARTITION BY`/skipping) metadata context.
- [x] Extended MCP read-only inspection tools: `list_table_indexes` and `get_object_definition` (bringing total exposed MCP tools to **13**).

## Phase 5 — AI-Native Capabilities & MCP

### Milestone 5A — Local MCP Server (Completed)
- [x] Zero-extra-crate pure-Rust loopback Streamable HTTP (`2025-03-26`) JSON-RPC 2.0 MCP Server (`mcp.rs`) bound strictly to `127.0.0.1:<port>`.
- [x] Dual authentication: **OAuth 2.1 + PKCE (`S256`) + Dynamic Client Registration** (browser consent page with CSRF & `Origin` protection, RFC 9728 / RFC 8414 discovery, loopback & desktop IDE redirect URI allowlist, encrypted grant persistence & instant revocation) and static `Bearer` token.
- [x] Security hardening: `Origin` CSRF rejection on `/mcp`, `Host` DNS-rebinding validation on all endpoints, constant-time token comparison, `LocalVault` lock check, connection allowlist, forced read-only toggle (default ON), and unconditional destructive SQL blocking.
- [x] 11 exposed MCP tools: `list_connections`, `list_databases`, `list_schemas`, `list_objects`, `get_table_schema`, `execute_sql`, `explain_sql`, `compare_schemas`, `get_er_diagram`, `redis_inspect`, `mongo_inspect`.
- [x] Lazy-loaded `McpModal` UI with Start/Stop, config persistence, auto-start on launch, token reveal/copy/rotate, **OAuth 2.1 URL-only / Claude Code / Bearer** client snippets, authorized OAuth client revocation, and live call audit logs.

### Milestone 5B — AI Provider Foundation (Completed)
- [x] Zero-extra-crate pure-Rust HTTP/HTTPS streaming AI client (`ai.rs`) supporting **OpenAI-compatible** (OpenAI / DeepSeek / Qwen / OpenRouter / vLLM / LM Studio), **Ollama** (local NDJSON), **Anthropic Claude**, and **Google Gemini** (`?alt=sse`).
- [x] Proxy reuse (`connect_via_proxy`), chunked + `Content-Length` streaming, 4 MB cap, cooperative cancellation via `TransferManager`, and `LocalVault`-encrypted secret storage (`ai.secrets_enc`, stripped from `get_settings`).
- [x] Lazy-loaded `AiSettingsModal` with presets, keep/replace/clear API key, proxy toggle, and live Test Connection.

### Milestone 5C — Schema-Aware Text-to-SQL & Inline Editor Assistant (Completed)
- [x] Privacy-first `collect_schema_context` sending **metadata only** (tables/columns/PK/FK/indexes/comments, ranked by keyword relevance, capped at 24 tables / 12 KB — **zero business row data**).
- [x] Lazy-loaded `AiAssistantModal` with live `"ai-stream"` output, SQL block extraction, Copy SQL, Replace Editor, Append, and Open in Query actions, plus Redis command generation mode.

### Milestone 5D — Error Diagnostics, `EXPLAIN` Optimization & Migration Review (Completed)
- [x] `QueryTabView` error banner **AI Fix Error** button sending SQL + error details + schema context.
- [x] `ExplainPanel` **AI Analyze** button diagnosing execution plans & warnings with index/rewrite suggestions.
- [x] `SchemaDiffTab` **AI Review** button auditing migration SQL for locking, data-loss, and rollback risks.

## UI Polish & Brand Identity (`U1–U4`) (Completed)
- [x] **U1 — Brand Logo & Native Icons**: Option A geometric tech cat × database cylinder vector mark (`public/logo.svg`, `DbCatLogo` component, favicon) and regenerated native `src-tauri/icons/` (`32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, multi-size `icon.ico`).
- [x] **U2 — Multi-Engine Vector Icon System**: Custom colored vector glyphs (`DbEngineIcon` & `DbEnginePill`) for MySQL, MariaDB, PostgreSQL, SQLite, and Redis wired across `Sidebar`, `ConnectionModal` (5-card engine selector), `TabWorkspace`, `StatusBar`, and `CommandPalette`.
- [x] **U3 — Design System, Accent Presets & Toast**: 5 dark/light-calibrated accent presets (`sky` / `indigo` / `emerald` / `amber` / `rose`) persisted in `data/dbcat.db`, `--accent-fg` contrast tokens applied across all components, blurred/animated modals & popovers (`prefers-reduced-motion` aware), theme-aware row/button hover helpers, and `ToastContainer` feedback cleared on vault lock.
- [x] **U4 — Workbench Polish & Native Window Icon Fix**: Refined `TopBar` (grouped dividers + accent swatch popover), `WelcomeView` (brand hero, Quick Connect cards, 5-engine chips), `Sidebar` (color-tag rails, live connection badges, filter clear button), `TabBar` (color dots + quick new-query button), `StatusBar` (active connection/DB chip, connected count, clickable MCP/Vault badges), `VaultUnlockScreen` logo, explicit `default_window_icon()` binding in `src-tauri/src/lib.rs`, `icons/` `rerun-if-changed` directives in `src-tauri/build.rs`, and full `zh-CN`/`en-US` parity.
- [x] **Context Menu & Database DDL Upgrade**: Real `CREATE/DROP DATABASE` (MySQL/MariaDB/PostgreSQL) and `CREATE/DROP SCHEMA` (PostgreSQL, `RESTRICT`/`CASCADE`) backend commands with read-only, injection, protected system DB/schema, and exact-name drop confirmation guards; upgraded `ContextMenu` (icons + keyboard navigation) and `ActionDialog` (select dropdown + match confirmation); full right-click menus across `Sidebar` (connections, blank area, DBs, schemas, tables, views, columns, indexes, routines, Redis DBs, `SELECT COUNT(*)`, distinct stats, AI Assistant, copy helpers), `TabBar` (duplicate/copy SQL/close others/right/all + middle-click close), `RedisBrowserTab` (inspect/copy key/copy type-aware command/delete), and `BottomPanel` (history/log actions).
- [x] **Workspace & Navicat Core Experience Completion**:
  - **Connection Groups / Folders**: `connection_groups` CRUD + `move_connection_to_group` IPC (`ON DELETE SET NULL` + explicit ungrouping preserving connections), Navicat `.ncx` group preservation (`GroupName`/`Group`/`FolderName` attributes & nested `<Group>`/`<Folder>`), collapsible `Sidebar` folder tree, group & connection right-click menus, and group selector in `ConnectionModal`.
  - **Session Persistence & Draft Recovery**: Debounced non-sensitive `workspace.session` persistence inside portable SQLite `app_settings` (tabs, unsaved SQL drafts, `connectionId`/`database`/`schema`, `activeTabId`, sidebar/bottom panel states, collapsed folders; strictly zero credentials/tokens/results, stripped while vault is locked), auto-restore on launch/unlock with stale-reference filtering and lazy table data loading.
  - **Object Definition Viewer / Editor**: Cross-engine `get_object_definition` (MySQL/MariaDB views/procedures/functions/triggers with `BEGIN ... END` compound splitting, PostgreSQL views/matviews/functions/procedures/triggers, SQLite views/triggers) wired to `Sidebar` double-click & context menu with read-only notice/guard and destructive SQL confirmation.
  - **SQL Parameterized Variable Prompt**: Pure lexical scanner (`src/lib/sqlParams.ts`) detecting `:param` and `${var}` strictly outside strings, comments, PostgreSQL `::type` casts, and dollar-quoted `$$...$$` / `$tag$...$tag$` blocks, launching `SqlParamsModal` with typed dialect-safe single-pass escaping (`string`/`number`/`boolean`/`NULL`) and per-tab input memory.

## Phase 7 — Productivity Pro, Engine Parity & Server Diagnostics

### Milestone P7A — Productivity Pro (Completed)
- [x] **Local `.sql` Script File Workspace**: Native open/save/save-as IPC (`read_sql_file` / `write_sql_file`), dirty indicator (`●`), `Mod+O` / `Mod+S` shortcuts, BOM stripping, portable data-dir write guard, and `filePath` session persistence.
- [x] **Cross-Database Object & Source Full-Text Search**: `search_database_objects` (`driver/db_search.rs`) across MySQL/MariaDB, PostgreSQL, SQLite, ClickHouse, and MSSQL with Rust-side keyword matching (zero `LIKE` injection) and lazy `DatabaseSearchModal` (`Mod+Shift+H`).
- [x] **Direct Cross-Engine Data Transfer Wizard**: `transfer_data_direct` (`driver/data_transfer.rs`) streaming table or custom single read-only SQL rows directly between any two SQL connections with auto `CREATE TABLE`, optional `TRUNCATE`/`DELETE`, batched inserts, and cooperative progress/cancellation (`DataTransferModal`).
- [x] **Query Result Pinning & Result Set Diff**: Pin up to 8 live result sets per query tab (`Pin #N`), compare any 2 live or pinned result sets by row index or key column (`src/lib/resultDiff.ts`), and inspect highlighted cell-level diffs (`ResultDiffView`).

### Milestone P7B — Engine Parity & Security Visibility (Completed)
- [x] **MSSQL & ClickHouse Parity**: Complete visual Table Designer (`CREATE`/`ALTER` DDL generation, strict validation, engine-specific presets & `TableDesigner` UI) and Schema Diff parity (tables & views) for SQL Server and ClickHouse.
- [x] **Security & Vault Controls**: SSH `known_hosts` management UI in `SecurityModal` (`list/remove/clear_ssh_known_hosts`) and manual Vault Lock (`lock_vault` disconnecting active connections and zeroizing DEK) surfaced in `SecurityModal`, `TopBar`, `StatusBar`, and `CommandPalette`.

### Milestone P7C — Real-Time Server Diagnostics (Completed)
- [x] **Live Server Monitor**: Lightweight zero-dependency SVG real-time dashboards (`driver/monitor.rs` + lazy `ServerMonitorTab`: QPS/Ops/s, active/total/max connections, memory, cache hit ratio, network KB/s, uptime) for MySQL/MariaDB, PostgreSQL, Redis, ClickHouse, MSSQL, and MongoDB.
- [x] **Slow Query & Lock Analyzers**: Dedicated lock-wait / blocking session viewer (with 2-click read-only-guarded **Kill Blocker**) and slow-query digest inspector (with filter, **Open in Query**, and **AI Optimize**).

### Milestone P7D — Task Automation 2.0 (Completed)
- [x] **Scheduled Pipelines**: Pure-Rust 5-field cron & interval scheduler (`scheduler.rs`), additive `task_schedules` table, chained `"pipeline"` job profiles (depth/cycle guards + `stop_on_error`), configurable retention policies (`max_runs`/`max_days` + manual prune), global scheduler pause/resume toggle, and real-time `"task-run-event"` failure notifications.

### Milestone P7E — Additional Database Engines (Planned)
- [ ] **Next-Wave Engines**: Pure-Rust / embedded support roadmap for DuckDB, LibSQL, Oracle, and Elasticsearch.
