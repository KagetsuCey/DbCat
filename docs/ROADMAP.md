# DbCat Development Roadmap

## Phase 0 — Portable Foundation & Workbench Skeleton (Completed)
- [x] Portable-first storage layout (`exe/data/` in release, `.dbcat-data/` in debug).
- [x] WebView2 cache isolation via `WebviewWindowBuilder::data_directory`.
- [x] Local `ChaCha20-Poly1305` credential vault (`data/vault.key`) with `zeroize` hardening.
- [x] Bundled SQLite metadata store (`data/dbcat.db`) with atomic schema migrations.
- [x] Desktop workbench shell (TopBar, resizable Sidebar, Tab Workspace, resizable Bottom Panel, StatusBar, Dark/Light themes, OS-aware shortcuts).
- [x] Zero-dependency bilingual UI (`zh-CN` / `en-US`) persisted in `dbcat.db`.
- [x] Cross-platform CI matrix (Windows, macOS, Linux), non-polluting `start-dev.bat`, strict CSP, and local Docker test stack.

## Phase 1 — MVP: MySQL / MariaDB Core Loop (Completed)
- [x] Connection CRUD, real-time Test Connection, TLS modes, timeout, environment color tags, read-only guard (verified against MariaDB 12.3.4 & MySQL 9.7.4).
- [x] Pure-Rust MySQL / MariaDB driver (`mysql_async` + `rustls`/`ring`, isolated per-connection pools).
- [x] Lazy-loading object explorer tree (connections → databases → tables / views / routines → columns / indexes) and Show DDL.
- [x] CodeMirror 6 SQL editor (multi-tab, MySQL/MariaDB highlighting, schema-aware autocomplete, `Mod+Enter` run all / run selection).
- [x] TanStack Virtual read-only data grid (pagination, column resizing, precision-safe formatting, `NULL`/JSON/text cell inspector, copy TSV/CSV/JSON).
- [x] Query cancellation (`KILL QUERY`) and persistent query history drawer.
- [ ] Optional follow-up: connection folders/grouping UI and triggers listing.

## Phase 2 — Inline Editing & Table Designer (Next)
- Editable data grid with dirty-cell highlighting, undo, visual filter builder, column sorting, SQL preview, and transactional batch commit.
- Visual table designer (columns, types, PK, auto-increment, defaults, comments, indexes, foreign keys) with `CREATE / ALTER TABLE` DDL preview.
- Context menu actions (Truncate, Drop, Duplicate, Rename).
- SQL formatter & enhanced schema completion across databases.

## Phase 3 — Productivity & Security Essentials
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
