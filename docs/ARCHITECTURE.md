# DbCat Architecture

DbCat is a lightweight, cross-platform, **portable-first** desktop database tool built with **Tauri v2 (Rust)** and **React 19 (TypeScript)**.

## 1. Tech Stack

- **Desktop Runtime**: Tauri v2 with strict local CSP (`src-tauri/tauri.conf.json`).
- **Backend Language**: Rust (edition 2021), `tokio` async runtime, bundled SQLite via `rusqlite`.
- **Database Drivers (Phase 1–4D)**:
  - **MySQL / MariaDB**: `mysql_async 0.37` with `default-rustls-ring` + `client_ed25519` (pure Rust TLS — zero OpenSSL dependency).
  - **PostgreSQL**: `tokio-postgres 0.7` (`with-chrono-0_4`, `with-serde_json-1`, `with-uuid-1`) + `tokio-postgres-rustls 0.14` (`ring`, SNI override over tunnels), per-database cached `Arc<Client>` + dedicated sessions for transactions/queries/EXPLAIN.
  - **SQLite**: Already-bundled `rusqlite 0.44` executed off-thread via `tokio::task::spawn_blocking`, enforcing `SQLITE_OPEN_READ_ONLY` when read-only.
  - **Redis**: Zero-extra-crate pure-Rust async RESP2 client (`redis.rs`) over `tokio::net::TcpStream` + `tokio-rustls` (`ring`, SNI override over tunnels), supporting plain/TLS, ACL/legacy `AUTH`, pipelined `SCAN`/`TYPE`/`TTL`, all 6 core data types (`string`/`hash`/`list`/`set`/`zset`/`stream`), read-only & destructive command guards, `INFO`, and `CLIENT LIST`/`CLIENT KILL`.
  - **ClickHouse**: Zero-extra-crate pure-Rust async HTTP/HTTPS client (`clickhouse.rs`) over `tokio::net::TcpStream` + `tokio-rustls` (`ring`, custom CA & SNI override over tunnels), using `X-ClickHouse-User`/`X-ClickHouse-Key` headers (never in URL), `JSONCompact` with `output_format_json_quote_64bit_integers=1` precision-safe decoding (`UInt64`/`Int128`/`Decimal`/`Nullable`/`LowCardinality`/`Array`/`Map`/`DateTime`), chunked response streaming (64 MB cap), `readonly=1` + keyword guard, query cancellation (`KILL QUERY`), `EXPLAIN PLAN`, `system.processes`, `system.parts` storage/partition stats (`clickhouse_table_stats`), streaming table & query export, table maintenance, MCP & AI schema-context integration.
  - **SQL Server (MSSQL)**: Zero-extra-crate pure-Rust async TDS 7.4 client (`mssql.rs`) over `tokio::net::TcpStream` + `tokio-rustls` (`ring`, `TdsTlsAdapter` wrapping TLS handshake in Pre-Login `0x12` packets across all 4 MSSQL encryption modes incl. login-only TLS downgrade, custom CA & SNI override over tunnels), `LOGIN7` password obfuscation with `zeroize`, `SQL_BATCH`, full tabular token stream decoder (`DECIMAL`/`NUMERIC` exact scaled `u128`, mixed-endian `GUID`, `DATE`/`TIME`/`DATETIME2`/`DATETIMEOFFSET`, PLP `MAX` types, `NBCROW`), 3-level `Database → Schema → Objects` tree, `[ident]` quoting, `GO` batch splitting, transactional inline editing (`XACT_ABORT` rollback), `get_table_design` FK metadata for ER Diagrams, streaming table & query export, `SET SHOWPLAN_TEXT ON` explain plans, `sys.dm_exec_sessions` processlist + `KILL <spid>`, table maintenance, MCP & AI metadata-only integration.
  - **MongoDB**: Zero-extra-crate pure-Rust async `OP_MSG` (`2013`) + BSON + `SCRAM-SHA-256` driver (`mongo.rs`, reusing `ring 0.17` already in `Cargo.lock`, plain/TLS with custom CA & SNI override), supporting IEEE 754-2008 BID `Decimal128`, Extended JSON round-trips, `authSource=admin` with DB fallback, collection/view listing, 20-doc schema sampling, index management (`createIndexes`/`dropIndexes` protecting `_id_`), JSON/NDJSON collection import & export, full document CRUD, aggregation pipelines (`$out`/`$merge` blocked in read-only), command console (read-only allowlist + destructive command confirmation), `currentOp`/`killOp`, lazy-loaded `MongoBrowserTab`, AI `generate_mongo_query`, and read-only MCP `mongo_inspect` tool.
  - **Tunneling & Proxy**: Pure-Rust `russh 0.67` SSH tunneling and HTTP/HTTPS/SOCKS5 proxy chaining (`tokio-rustls` + `ring`), shared across all network engines (MySQL/MariaDB, PostgreSQL, Redis, ClickHouse, SQL Server, and MongoDB).
- **Frontend**: React 19, TypeScript 7, Vite 8 (dev port `34210`), Tailwind CSS v4, Zustand, `lucide-react`.
- **Editor, Grid & Lazy Chunking**:
  - **CodeMirror 6** (`@codemirror/lang-sql`), **TableDesigner**, **`sql-formatter`**, **Export/Import/NCX modals**, **SnippetsModal**, **CommandPalette**, **ExplainPanel**, **ResultChartView**, **ProcesslistModal**, **RedisBrowserTab**, **MongoBrowserTab**, **SchemaDiffTab**, **DataDiffTab**, **ErDiagramTab**, **MockDataModal**, **McpModal**, **AiSettingsModal**, **AiAssistantModal**, **AiCopilotSidebar**, **TaskProfilesModal**, **UsersPrivilegesModal**, and **WorkspaceBundleModal** are lazy-loaded via dynamic imports / `React.lazy` so initial startup stays fast and lean.
  - **TanStack Virtual** (`@tanstack/react-virtual`) for constant-DOM virtualized data grids with sorting, inline editing, column resizing, cell inspection, vertical single-record **Form View** (`RecordFormView`), instant client-side row search/filtering, right-click row/cell actions (incl. dialect-aware **Copy as `INSERT` / `UPDATE` / `IN (...)`** via `src/lib/copyAsSql.ts`), and TSV/CSV/JSON copy.
  - **SQL Editor & Result Chart Pro (P4)**: Cursor-scoped **Run Current Statement** (`src/lib/sqlStatement.ts`, `Mod+Shift+Enter`, aware of strings, comments, dollar quotes, compound `BEGIN ... END` blocks, and MSSQL `GO` batches) and zero-dependency pure-SVG **ResultChartView** (Bar / Line / Pie charts with auto numeric detection, optional sum aggregation, Top-N cap, and theme-aware hover tooltips).
- **Brand Identity, Icons & Theme System (`U1–U4`)**: Custom pure-vector Option A geometric logo (`public/logo.svg`, `DbCatLogo`, and multi-size native icons in `src-tauri/icons/`), colored multi-engine vector icons (`DbEngineIcon` / `DbEnginePill` for MySQL, MariaDB, PostgreSQL, SQLite, Redis, ClickHouse, SQL Server, and MongoDB), 5 dark/light-calibrated accent presets (`data-accent`: `sky` / `indigo` / `emerald` / `amber` / `rose`, persisted inside `data/dbcat.db` with contrast-safe `--accent-fg`), backdrop-blurred modal transitions (`prefers-reduced-motion` aware), and non-blocking `ToastContainer` feedback cleared automatically on vault lock.
- **Custom Context Menus**: `GlobalContextMenu` replaces default browser/WebView2 right-click menus app-wide (including the unlock screen), providing focus-preserving Cut/Copy/Paste/Select All for editable controls (with Cut/Copy strictly disabled on `<input type="password">`) and delegating domain actions to `Sidebar` (connection groups, connections, blank area, databases, PostgreSQL schemas, tables, views, columns, indexes, routines/triggers, Redis DBs, including real `CREATE/DROP DATABASE` and `CREATE/DROP SCHEMA` with read-only & protected system guards), `TabWorkspace` (TabBar management + middle-click close), `RedisBrowserTab` (key inspect/copy/command/delete), `BottomPanel` (query history & logs), and `DataGrid`. The shared `ContextMenu` supports icons and keyboard navigation (`ArrowUp`/`ArrowDown`/`Enter`/`Escape`), and `ActionDialog` supports select dropdowns and exact-name confirmation for destructive database drops.
- **Workspace Core UX**: Collapsible `connection_groups` tree (`list/save/delete_connection_group`, `move_connection_to_group`, safe `ON DELETE SET NULL` group deletion that preserves connections, and `.ncx` group preservation via attribute or nested `<Group>`/`<Folder>` XML with UTF-8 byte-bounded name capping), debounced non-sensitive session & SQL draft persistence (`workspace.session` in `app_settings`, capped at 512 KB, stripped while vault is locked, `set_setting` rejects direct writes to internal encrypted keys, auto-restored on boot/unlock with deleted-connection & filter-op sanitization and lazy table loading), cross-engine `get_object_definition` (MySQL/MariaDB views/procedures/functions/triggers, PostgreSQL views/matviews/exact-`prokind` functions/procedures/triggers, SQLite views/triggers) opening syntax-highlighted editable SQL tabs with read-only protection and destructive confirmation, and lexical SQL parameter prompts (`src/lib/sqlParams.ts` + `SqlParamsModal`) detecting `:param` and `${var}` outside strings, comments, SQLite `[...]` identifiers, PG `::type` casts, and `$$...$$` dollar quotes with typed dialect-safe single-pass escaping (including signed numeric parenthesizing against `--` comment injection and MySQL `\Z` escaping) and per-tab memory.
- **CI & Localization**: Node 24-native GitHub Actions (`actions/checkout@v7`, `pnpm/action-setup@v6`, `actions/setup-node@v7`) across Windows/macOS/Linux; zero-dependency, type-safe bilingual i18n (`zh-CN` / `en-US`) persisted in `data/dbcat.db`.

## 2. Portable-First (Zero Host & Registry Pollution)

DbCat keeps **all** runtime state inside a single directory alongside the executable so users can back up, move, or delete the entire app cleanly without touching OS registries, credential managers, or `%LOCALAPPDATA%`.

```text
DbCat/
├── dbcat.exe
└── data/
    ├── dbcat.db        # Connections, groups, query history, UI preferences (SQLite WAL)
    ├── vault.key       # Local AEAD key (ChaCha20-Poly1305) — no OS keyring writes
    ├── webview/        # Redirected WebView2/WKWebView user data & cache directory
    ├── logs/           # Daily rolling logs (tracing-appender)
    └── tmp/            # Temporary import/export scratch files (cleared on startup)
```

### Data Directory Resolution Priority

1. CLI flag: `--data-dir <path>` or `--data-dir=<path>`
2. Environment variable: `DBCAT_DATA_DIR`
3. Debug builds (`cargo run` / `tauri dev`): `<repo>/.dbcat-data/` (gitignored so `cargo clean` never deletes dev data)
4. Release builds: `<exe_dir>/data/`

### WebView2 Cache Isolation

`src-tauri/tauri.conf.json` intentionally declares `"windows": []`. The `main` window is constructed programmatically inside Rust `setup()` using `WebviewWindowBuilder::data_directory(paths.webview_dir.clone())`, redirecting all WebView2 profile/cache/localStorage files inside `data/webview/`. `setup()` also explicitly binds `app.default_window_icon()` onto the programmatic window (ensuring titlebar/taskbar icons always match across Windows, macOS, and Linux), while `src-tauri/build.rs` emits `cargo:rerun-if-changed` directives for `icons/` so Cargo always re-embeds updated `.ico` resources into the executable.

### Windows Distribution & Toolchain-Agnostic Launcher

Release bundling defaults to portable distribution (`"bundle": { "active": false, "targets": [] }`) rather than MSI/NSIS installers that write uninstall keys to the Windows Registry. On Windows, `start-dev.bat` works across `rustup`, standalone installers, Scoop, and `vfox` (only injecting process-local `RUSTFLAGS` / `RUSTDOCFLAGS` if `rustc`'s active sysroot is missing `lib/rustlib/<host>/lib`, strictly inside `setlocal` / `endlocal`).

### Read-Only Install Directory Note (macOS / Linux)

When deployed inside a read-only mount (e.g., an unmounted macOS DMG or Linux `/usr/bin`), DbCat should detect write failure at startup and guide the user to either move the app to a writable folder or pass `--data-dir`.

## 3. Local Credential Encryption (`LocalVault`)

- **Cipher & KDF**: `ChaCha20-Poly1305` AEAD (pure Rust) with optional `Argon2id` key derivation wrapping the 32-byte data encryption key (DEK).
- **Modes**:
  - `portable` (default): seamless auto-unlock using the local random DEK in `data/vault.key`.
  - `master_password`: wraps the DEK with a user password (`Argon2id` KEK + random 16-byte salt + fresh 96-bit nonce). Unlock/enable/change/disable run asynchronously on blocking threads via `tokio::task::spawn_blocking`. While locked, connection/query IPC commands are rejected by `ensure_unlocked` and `VaultUnlockScreen` blocks the workbench.
- **Memory Hygiene**: `LocalVault` disables `Clone` and wipes key bytes, passwords, and temporary serialization/decoding buffers via `zeroize` on drop and immediately after use.
- **Key Storage**: `data/vault.key` created with `create_new(true)` (and mode `0o600` on Unix) and updated atomically via `.key.tmp` + rename with cleanup on failure.
- **Ciphertext Envelope**: `v1:<nonce_b64>:<ciphertext_b64>` (fresh 96-bit random nonce per encryption). Independent columns store `encrypted_password`, `encrypted_ssh_secret`, and `encrypted_proxy_password`.
- **Backend-Only Decryption**: Plaintext secrets are decrypted strictly inside Rust IPC handlers and are never returned to the frontend.

## 3.1 Pre-Release SQLite Schema Policy (`Schema v2`)

Prior to the first formal release, `LocalStorage::migrate()` cleanly drops and recreates outdated dev tables whenever `schema_migrations` version != `2`, rather than maintaining legacy migration shims. Schema v2 includes `encrypted_ssh_secret`, `encrypted_proxy_password`, and the `sql_snippets` table.

## 4. Database Driver & Dialect Layer (`src-tauri/src/driver/`)

- **`mod.rs`**: Shared DTOs (`DbType::Mysql | Mariadb | Postgres | Sqlite | Redis | ClickHouse | Mssql | Mongo`, `TlsMode`, `ProxyType`, `ProxyConfig`, `SshAuthType`, `SshConfig`, `ConnectionOptions`, `DestructiveWarning`, `DatabaseObjects`, `ColumnInfo`, `IndexInfo`, `CellValue`, `QueryResultSet`, `TableFilter`, `TableSort`, `TableMutation`, `TableDesignDraft`, `TableMaintenanceAction`, `ClickHousePartStat`, `ClickHouseTableStats`, `MongoTransferResult`).
- **`proxy.rs`**: Pure-Rust HTTP `CONNECT`, HTTPS `CONNECT` (`tokio-rustls` + `webpki-roots`), and SOCKS5 (RFC 1928/1929 auth, IPv4/IPv6/domain targets) with strict CRLF/control-character validation and `zeroize` credential cleanup.
- **`tunnel.rs`**: Pure-Rust `russh 0.67` SSH tunnel (password or private key + passphrase loaded off-thread) and local TCP forwarder (`127.0.0.1:0`, `TCP_NODELAY`), supporting Proxy-only, SSH-only, and **SSH over Proxy** chaining. Tracks relay tasks via `JoinSet` and surfaces the underlying proxy/SSH error if a dial fails.
- **`sql_split.rs`**: Quote/comment/dollar-quote-aware (`$$...$$` / `$tag$...$tag$`) SQL statement splitter (keeping `CREATE ... PROCEDURE/FUNCTION/TRIGGER ... BEGIN ... END` compound blocks intact), parenthesis-depth-aware lexer that also inspects MySQL conditional executable comments (`/*!50000 ... */`), strict read-only keyword guard (blocking `WITH ... DELETE/UPDATE`, `SELECT ... INTO OUTFILE/DUMPFILE`, and `EXPLAIN ANALYZE` mutations), `analyze_destructive_statements` (catching `DELETE`/`UPDATE` without top-level `WHERE`, `DROP`, `TRUNCATE`, `ALTER TABLE ... DROP`), `leading_keyword_upper`, `quote_mysql_ident`, and `quote_double_ident`.
- **`mysql.rs`**: Async MySQL / MariaDB operations over `mysql_async::Pool` (ping with timeout, custom CA cert file validation + `SslOpts::with_root_certs`, tunneled port forwarding, metadata queries via parameterized `information_schema` including triggers, `SHOW CREATE TABLE`, `get_object_definition` for views/procedures/functions/triggers, filtered/sorted paginated browsing with `ESCAPE '\\'` LIKE escaping, `get_table_design`, `apply_table_design`, `table_maintenance`, multi-statement streaming with `max_rows` truncation, `explain_query` requesting `EXPLAIN FORMAT=TRADITIONAL` + JSON plans with warnings, `list_processlist`, and `kill_session`).
- **`postgres.rs`**: Pure-Rust PostgreSQL driver (`PgRustlsConnect` with SNI override over tunnels, per-database cached `Arc<Client>` + dedicated sessions for transactions/queries/EXPLAIN, exact binary `NUMERIC` decoder `decode_pg_numeric` + `PgAnyValue`/`PgExportValue`, 3-level `Database → Schema → Objects` metadata including triggers, `get_object_definition` for views/matviews/functions/procedures/triggers, cast-safe filters/mutations, Table Designer `CREATE`/`ALTER`, maintenance, `simple_query` execution + `CancelToken`, `EXPLAIN (FORMAT TEXT/JSON)` with `Seq Scan`/disk-sort warnings, `pg_stat_activity` Processlist + `pg_cancel_backend`/`pg_terminate_backend`).
- **`sqlite.rs`**: Local SQLite driver using bundled `rusqlite` via `spawn_blocking` (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON` in read-only mode, `PRAGMA database_list` / `table_info` / `index_list` / `foreign_key_list`, tables/views/triggers/DDL, `get_object_definition` for views/triggers, filtered/sorted pagination, transactional inline editing, Table Designer with direct `ALTER TABLE` and transactional table-rebuild fallback, maintenance, `execute_statements`, `EXPLAIN QUERY PLAN` with scan/temp B-tree warnings).
- **`redis.rs`**: Pure-Rust async RESP2 Redis/Valkey driver (plain/TLS with SNI override, ACL & legacy `AUTH`, pipelined `SCAN`/`TYPE`/`TTL`, command/pipeline timeouts with stream reset on timeout/error, `SELECT` DB state sync, `string`/`hash`/`list`/`set`/`zset`/`stream` CRUD + TTL/Rename/FlushDB, interactive console tokenizer with read-only allowlist, streaming/pub-sub rejection & destructive confirmation, `INFO` metrics, and `CLIENT LIST`/`CLIENT KILL ID`).
- **`schema_diff.rs`**: Multi-engine schema diff & migration SQL generator (MySQL/MariaDB, PostgreSQL including FK diffs, SQLite) with pure `diff_table_designs` / `diff_views`, bounded concurrent schema loading, `ignore_comments` / `ignore_table_options` / `include_drops` / `include_views`, read-only guard, and destructive statement confirmation before executing migration SQL on target.
- **`data_diff.rs`**: Cross-engine row-level data diff & transactional sync engine (MySQL/MariaDB, PostgreSQL, SQLite) with `inspect_table_keys` (auto PK / unique index suggestion), collision-free monotonic row IDs, duplicate-key rejection, binary/BLOB sync safety guard, cross-engine value normalization (`Bool`↔`Int`, `Decimal`/`Int` fixed-point, JSON structural equality, `DateTime` separator normalization, optional whitespace trimming), cooperative `TransferManager` cancellation (clean MySQL stream drop) with `"transfer-progress"` events, minimal column `UPDATE` mutations, `Delete → Update → Insert` ordering (preventing secondary unique-key conflicts), target-endpoint pinning & truncation safety auto-uncheck in `DataDiffTab`, read-only & `DESTRUCTIVE_DATA_SYNC:<n>` confirmation guards, and atomic commit via existing `mutate` / `postgres` / `sqlite::apply_mutations`.
- **`er_diagram.rs`**: Pure-Rust ER diagram metadata builder (`build_er_diagram` inferring `1:1`/`1:N` cardinality and PK/FK/UQ flags), bounded concurrent table loading across MySQL/MariaDB/PostgreSQL/SQLite/SQL Server, and validated base64 SVG/PNG export writer (32 MB cap, extension check).
- **`mock_data.rs`**: Zero-extra-crate mock data generator using deterministic `SplitMix64` PRNG, automatic column rule inference (`ENUM`, FK sampling, `varchar(N)` length clamping, name/email/phone/date/number/template heuristics), 5-row preview, read-only guard, and batched parameterized streaming inserts across MySQL/MariaDB, PostgreSQL (`CAST($n::text AS <type>)`), and SQLite reusing `TransferManager` progress & cancellation.
- **`mutate.rs`**: Parameterized transactional batch editor for MySQL/MariaDB (`INSERT` / `UPDATE` / `DELETE` with atomic commit/rollback) and human-readable SQL preview.
- **`ddl.rs`**: Strict-validated MySQL/MariaDB `CREATE TABLE` and diff-based `ALTER TABLE` generator (safe `engine`/`charset`/`collation` identifiers, balanced/comment-free/backtick-free `column_type` with escape-aware quote tracking, safe allowlisted `DEFAULT` keywords and finite numeric literals, foreign-key drop-before-alter ordering).
- **`manager.rs`**: Multi-engine `ConnectionManager` storing `ActiveConnection` (`DriverBackend::Mysql | Postgres | Sqlite | Redis | ClickHouse | Mssql | Mongo`) with `connect_timeout_secs` enforcement and unified `CancelHandle` (`Mysql` `KILL QUERY <thread_id>`, `Postgres` `CancelToken::cancel_query`, `ClickHouse` `KILL QUERY`, and `Mssql` `KILL <spid>`).
- **`transfer.rs` & `transfer_multi.rs`**: Streaming import/export engine supporting CSV (`csv`), JSON/NDJSON (`serde_json`), Excel `.xlsx` (`rust_xlsxwriter` / `calamine`), and SQL dump/restore (`StreamingSqlSplitter` with `DELIMITER`, dollar-quote, and UTF-8 BOM/block-comment safety) across MySQL/MariaDB, PostgreSQL, and SQLite, plus table & query export (CSV/JSON/NDJSON/XLSX/dialect-escaped SQL) for SQL Server and ClickHouse. CSV & NDJSON imports stream through a bounded `mpsc::channel(4)` in constant memory with dynamic placeholder batch clamping. Preserves full `BIGINT`/`DECIMAL`/binary precision, emits throttled `"transfer-progress"` events (with live `CountingWriter` byte counts for SQL dumps), and supports cooperative cancellation via `TransferManager`.
- **`../ai.rs`**: Zero-extra-crate pure-Rust async HTTP/HTTPS streaming AI client supporting `openai_compatible` (SSE), `ollama` (NDJSON), `anthropic` (SSE with alternating-turn history normalization), and `gemini` (SSE with `assistant`→`model` mapping), reusing `proxy::connect_via_proxy` and `tokio-rustls`/`ring`. Features multi-turn conversation history (`AiTaskKind::Chat`, capped at latest 20 turns inside the 512 KB request limit), byte-buffered UTF-8 line framing, non-streaming JSON fallback, model-name validation, and cooperative cancellation via `TransferManager`. API keys and proxy passwords are encrypted in `LocalVault` under `ai.secrets_enc` (stripped from `get_settings`). Schema context assembly (`collect_schema_context`) queries **metadata only** (zero business row data), includes ClickHouse `ORDER BY`/`PARTITION BY`/skipping index metadata and dialect guidance, ranks tables by keyword overlap across prompt + recent turns (up to 24 tables / 12 KB), and emits `"ai-stream"` events.
- **`../mcp.rs`**: Zero-extra-crate pure-Rust local MCP Server implementing Streamable HTTP (`2025-03-26`) JSON-RPC 2.0 on `127.0.0.1:<port>` (default `34215`, optional auto-start). Supports dual authentication: **OAuth 2.1 + PKCE (`S256`) + DCR** browser consent (`/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server`, `/oauth/register`, `/oauth/authorize` with CSRF/same-origin/`X-Frame-Options: DENY`/strict CSP, `/oauth/token` with one-time 60s codes, strict `client_id`/`redirect_uri` binding, encrypted grant persistence under `mcp.oauth_grants_enc` with `zeroize`-on-drop & 64-grant cap, and per-client revocation) and static `Bearer` tokens (`mcp.token_enc`, both stripped from `get_settings`). Enforces loopback `Host` validation, `Origin` rejection on `/mcp`, `/oauth/register`, and `/oauth/token`, constant-time comparison, connection allowlist, effective read-only mode (default ON), and unconditional destructive SQL blocking across 13 exposed tools (including read-only `mongo_inspect`, `list_table_indexes`, and `get_object_definition`), with an in-memory ring-buffered audit log.
- **`users.rs`**: Cross-engine Users & Privileges manager (MySQL/MariaDB, PostgreSQL, SQL Server) supporting account listing, grant inspection, masked SQL preview, create/alter-password/drop (protecting system accounts), and strict allowlist-validated `GRANT`/`REVOKE` execution with read-only blocking.
- **`../workspace_bundle.rs`**: Portable Workspace Config Export/Import engine supporting both **Sanitized** (zero passwords/secrets/tokens) and **Encrypted** (`Argon2id` + `ChaCha20-Poly1305` off-thread with `zeroize` cleanup) bundles, strict settings allowlist (never exporting `ai.secrets_enc`, `mcp.token_enc`, `mcp.oauth_grants_enc`, or `workspace.session`), 16 MB import cap, preview, and `skip`/`overwrite` conflict resolution preserving existing local credentials on sanitized overwrites.
- **`../storage.rs` (additive P5 tables)**: In-place `task_profiles` and `task_runs` tables (`CREATE TABLE IF NOT EXISTS`, preserving existing Schema v2 data) with `ON DELETE CASCADE` and automatic retention pruning to 50 runs per profile.
- **`../navicat.rs`**: Pure-Rust Navicat `.ncx` XML parser (`quick-xml`, 16 MB size cap) and password decryptor (Navicat 12+ AES-128-CBC and Navicat 11 Blowfish) supporting `MySQL`, `MariaDB`, `PostgreSQL`, `SQLite` (`DatabaseFileName`), and `Redis`, while preserving group/folder names from connection attributes and nested `<Group>`/`<Folder>` elements. Plaintext secrets are decrypted, zeroized, and re-encrypted into `LocalVault` strictly inside Rust IPC handlers.

### Precision & Wire-Protocol Safety

- `BIGINT`, `BIGINT UNSIGNED`, and `DECIMAL` values are serialized as strings (`CellValue::Int(String)`, `CellValue::Decimal(String)`) to avoid IEEE-754 precision loss in JavaScript numbers.
- Text-protocol `FLOAT` / `DOUBLE` byte payloads are parsed into `CellValue::Float(f64)` (non-finite values safely fall back to `Text`).
- Binary string columns (`character_set == 63` with `BINARY_FLAG`) display accurately as `VARBINARY` / `BINARY` and render hex previews (`0x...`) truncated at 4 KB.
- Connections flagged `read_only = true` block writes, mutations, schema edits, and maintenance DDL, and set `SET SESSION TRANSACTION READ ONLY`.

### IPC Error Contract

Every Tauri command returns `Result<T, AppError>`, serialized as:

```json
{ "code": "storage_error", "message": "human-readable details" }
```

### Cross-Platform Shortcuts

UI shortcuts use a `Mod` abstraction mapped to `⌘` on macOS and `Ctrl` on Windows/Linux (`Mod+T`, `Mod+B`, `Mod+J`, `Mod+Enter`, `Mod+Shift+Enter`, `Mod+Shift+F`).

## 5. Live E2E Verification (No Committed Credentials)

Env-driven `#[ignore]` integration tests verify plain/TLS ping, metadata, DDL, filtered/sorted pagination, precision-safe decoding, read-only guard, query cancellation, transactional mutations & rollback, Table Designer create/alter, import/export, and table maintenance against live servers, always dropping temporary databases/schemas afterward:

- MySQL / MariaDB (`driver::mysql::tests::live_e2e_suite`): `DBCAT_TEST_HOST`, `DBCAT_TEST_PORT`, `DBCAT_TEST_TYPE` (`mysql` or `mariadb`), `DBCAT_TEST_USER`, `DBCAT_TEST_PASS`.
- PostgreSQL (`driver::postgres::tests::live_pg_e2e_suite`, `driver::schema_diff::tests::live_pg_schema_diff_e2e`, `driver::mock_data::tests::live_pg_mock_and_er_e2e`): `DBCAT_PG_HOST`, `DBCAT_PG_PORT`, `DBCAT_PG_USER`, `DBCAT_PG_PASS` (optional `DBCAT_PG_DB`).
- SQL Server / MSSQL (`driver::mssql::tests::live_mssql_e2e_suite`): `DBCAT_MSSQL_HOST`, `DBCAT_MSSQL_PORT`, `DBCAT_MSSQL_USER`, `DBCAT_MSSQL_PASS`.
- MongoDB (`driver::mongo::tests::live_mongo_e2e_suite`): `DBCAT_MONGO_HOST`, `DBCAT_MONGO_PORT`, `DBCAT_MONGO_USER`, `DBCAT_MONGO_PASS`.
- Redis (`driver::redis::tests::live_redis_e2e_suite`): `DBCAT_REDIS_HOST`, `DBCAT_REDIS_PORT`, `DBCAT_REDIS_PASS` (optional `DBCAT_REDIS_USER`).
- ClickHouse (`driver::clickhouse::tests::live_clickhouse_e2e_suite`): `DBCAT_CH_HOST`, `DBCAT_CH_PORT`, `DBCAT_CH_USER`, `DBCAT_CH_PASS`.

Pass target credentials strictly via per-command environment variables (or a gitignored local `.env.test.local` loaded into the process environment — never commit credentials into the repo):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --lib live_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_pg_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_redis_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_clickhouse_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_mssql_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_mongo_e2e_suite -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_pg_schema_diff_e2e -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib live_pg_mock_and_er_e2e -- --ignored --nocapture
```
