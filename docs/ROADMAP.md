# DbCat Development Roadmap

## Phase 0 — Portable Foundation & Workbench Skeleton (Current)
- Portable-first storage layout (`exe/data/` in release, `.dbcat-data/` in debug).
- WebView2 cache isolation via `WebviewWindowBuilder::data_directory`.
- Local `ChaCha20-Poly1305` credential vault (`data/vault.key`).
- Bundled SQLite metadata store (`data/dbcat.db`) with schema migrations.
- Desktop workbench shell (TopBar, resizable Sidebar, Tab Workspace, resizable Bottom Log Panel, StatusBar, Dark/Light themes, OS-aware shortcuts).
- Cross-platform CI matrix (Windows, macOS, Linux) and local MySQL / MariaDB Docker test stack.

## Phase 1 — MVP: MySQL / MariaDB Core Loop
- Connection CRUD, grouping, test connection, environment color tags (local/staging/prod).
- Pure-Rust MySQL / MariaDB driver (`rustls` TLS support, connection pool isolation).
- Lazy-loading object explorer tree (databases → tables / views / functions / triggers → columns / indexes).
- SQL editor powered by CodeMirror 6 (multi-tab, run all / run selection, execution time, affected rows, query history).
- High-performance read-only data grid (TanStack Table + Virtual, pagination, column resizing, `NULL`/JSON/long-text inspector drawer, copy as TSV/CSV/JSON).
- Query cancellation (`KILL QUERY`).

## Phase 2 — Inline Editing & Table Designer
- Editable data grid with dirty-cell highlighting, undo, visual filter builder, column sorting, SQL preview, and transactional batch commit.
- Visual table designer (columns, types, PK, auto-increment, defaults, comments, indexes, foreign keys) with `CREATE / ALTER TABLE` DDL preview.
- Context menu actions (Show DDL, Truncate, Drop, Duplicate, Rename).
- Schema-aware SQL autocomplete & SQL formatter.

## Phase 3 — Productivity & Security Essentials
- SSH tunneling (password / private key, pure Rust) and SSL/TLS certificate configuration.
- Read-only production guard & destructive-SQL confirmation (`DELETE`/`UPDATE` without `WHERE`, `DROP`/`TRUNCATE`).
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
