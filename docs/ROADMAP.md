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
- [ ] Optional follow-up: connection folders/grouping UI and triggers listing.

## Phase 2 — Inline Editing & Table Designer (Completed)
- [x] Editable data grid with dirty-cell highlighting, `+ Add Row` (preserves server defaults/`AUTO_INCREMENT`), delete staging, `NULL` toggle, discard, SQL preview modal, and atomic transactional batch commit/rollback.
- [x] Visual multi-condition Filter Bar (with escaped `LIKE` wildcards) and clickable column sorting (`ASC` / `DESC`).
- [x] Visual Table Designer (Columns / Indexes / Foreign Keys / live SQL Preview) with hardened `CREATE / ALTER TABLE` DDL validation and diff generation.
- [x] Sidebar right-click context menus (New Table, Open Data, Design Table, Show DDL, Duplicate, Rename, Truncate, Drop Table/View) with confirmation dialogs.
- [x] Lazy-loaded SQL formatter (`sql-formatter`, `Mod+Shift+F`) and code-split `CodeMirror 6` / `TableDesigner` chunks.
- [x] Live E2E verified against MariaDB 12.3.4 & MySQL 9.7.4.

## Phase 3 — Productivity & Security Essentials (Next)
- SSH tunneling (password / private key, pure Rust) and SSL/TLS custom CA certificate configuration.
- Destructive-SQL confirmation (`DELETE`/`UPDATE` without `WHERE`, `DROP`/`TRUNCATE`).
- Streaming Import/Export wizards (CSV, JSON, Excel, SQL Dump).
- SQL snippets library, `Mod+K` global object search, Navicat `.ncx` connection import.
- `EXPLAIN` plan viewer and Processlist monitor with session kill.
- Optional Master Password mode (`Argon2id` wrapping `vault.key`).

## Phase 4 — Multi-Database Expansion & Advanced Tools
- PostgreSQL (schema hierarchy), SQLite, Redis, ClickHouse, MongoDB, SQL Server.
- Schema Diff & migration SQL generator.
- Reverse-engineered ER diagram viewer/exporter (PNG/SVG).
- Data sync and mock data generator.

## Phase 5 — AI-Native Capabilities
- Schema-aware Text-to-SQL generation.
- Query diagnostics & index recommendations based on `EXPLAIN`.
- One-click error explanation and SQL fix diffs.
