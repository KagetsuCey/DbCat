# DbCat Architecture

DbCat is a lightweight, cross-platform, **portable-first** desktop database tool built with **Tauri v2 (Rust)** and **React 19 (TypeScript)**.

## 1. Tech Stack

- **Desktop Runtime**: Tauri v2 (`rustls` only when network drivers are added — zero OpenSSL dependency).
- **Backend Language**: Rust (edition 2021), `tokio` async runtime, bundled SQLite via `rusqlite`.
- **Frontend**: React 19, TypeScript, Vite 8, Tailwind CSS v4, Zustand, `lucide-react`.
- **Planned Phase 1 Core UI Libraries**:
  - **CodeMirror 6** (`@codemirror/lang-sql`) for lightweight SQL editing and schema-aware completion.
  - **TanStack Table + TanStack Virtual** for constant-DOM virtualized data grids.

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

`src-tauri/tauri.conf.json` intentionally declares `"windows": []`. The `main` window is constructed programmatically inside Rust `setup()` using `WebviewWindowBuilder::data_directory(paths.webview_dir.clone())`, redirecting all WebView2 profile/cache/localStorage files inside `data/webview/`.

### Windows Distribution

Release bundling defaults to portable distribution (`"bundle": { "active": false, "targets": [] }`) rather than MSI/NSIS installers that write uninstall keys to the Windows Registry.

### Read-Only Install Directory Note (macOS / Linux)

When deployed inside a read-only mount (e.g., an unmounted macOS DMG or Linux `/usr/bin`), DbCat should detect write failure at startup and guide the user to either move the app to a writable folder or pass `--data-dir`.

## 3. Local Credential Encryption (`LocalVault`)

- **Cipher**: `ChaCha20-Poly1305` AEAD (pure Rust).
- **Key Storage**: `data/vault.key` formatted as versioned JSON:
  ```json
  { "version": 1, "mode": "portable", "key_b64": "<32-byte random key>" }
  ```
- **Ciphertext Envelope**: `v1:<nonce_b64>:<ciphertext_b64>` (fresh 96-bit random nonce per encryption).
- **Future Upgrade Path**: `mode` can evolve to `"master_password"` using `Argon2id` key derivation to wrap the data encryption key without changing stored connection records.

## 4. Database Driver & Dialect Abstraction

All database engines live behind `src-tauri/src/driver/` with a unified async interface:

- **Phase 1 Targets**: MySQL / MariaDB (`DbType::Mysql`, `DbType::Mariadb`).
- **Precision Safety**: `BIGINT`, `BIGINT UNSIGNED`, and `DECIMAL` values are serialized as strings (`CellValue::Int(String)`, `CellValue::Decimal(String)`) to avoid IEEE-754 precision loss in JavaScript numbers.
- **Result Safety**: Table browsing enforces default pagination and query cancellation hooks (`KILL QUERY`).
- **IPC Error Contract**: Every Tauri command returns `Result<T, AppError>`, serialized as:
  ```json
  { "code": "storage_error", "message": "human-readable details" }
  ```
- **Cross-Platform Shortcuts**: UI shortcuts use a `Mod` abstraction mapped to `⌘` on macOS and `Ctrl` on Windows/Linux.
