export const enUS = {
  "topBar.portableBadge": "Portable",
  "topBar.newConnection": "New Connection",
  "topBar.newQuery": "New Query",
  "topBar.toggleSidebar": "Toggle Sidebar ({shortcut})",
  "topBar.toggleOutput": "Toggle Output Panel ({shortcut})",
  "topBar.switchToLight": "Switch to Light Theme",
  "topBar.switchToDark": "Switch to Dark Theme",
  "topBar.switchLanguage": "Switch Language (中文 / EN)",

  "sidebar.connections": "Connections",
  "sidebar.filterPlaceholder": "Filter connections...",
  "sidebar.emptyTitle": "No connections yet",
  "sidebar.emptyDesc": "MySQL / MariaDB connection management is scheduled for Phase 1.",

  "tabs.welcome": "Welcome",
  "tabs.queryTitle": "Query {n}",
  "tabs.closeTab": "Close {title}",

  "welcome.title": "DbCat Workbench",
  "welcome.subtitle":
    "Phase 0 portable-first foundation verified. Ready for Phase 1 MySQL / MariaDB driver integration.",
  "welcome.openScratchQuery": "Open Scratch Query",
  "welcome.dataDirLabel": "Data Directory",
  "welcome.dataDirDebugHint": "Debug workspace isolation",
  "welcome.dataDirReleaseHint": "Executable-relative ./data/",
  "welcome.webviewLabel": "WebView2 Isolated Cache",
  "welcome.webviewHint": "Zero %LOCALAPPDATA% writes",
  "welcome.vaultLabel": "Credential Vault",
  "welcome.vaultHint": "Stored in data/vault.key — zero registry writes",
  "welcome.driversLabel": "Phase 1 Target Drivers",
  "welcome.driversHint": "Pure Rust TLS (rustls) planned",
  "welcome.loading": "Loading...",
  "welcome.shortcutsTitle": "Keyboard Shortcuts",
  "welcome.shortcutNewQuery": "New Query Tab",
  "welcome.shortcutToggleSidebar": "Toggle Sidebar",
  "welcome.shortcutToggleOutput": "Toggle Output Panel",
  "welcome.shortcutRunSql": "Run SQL (Phase 1)",

  "query.run": "Run ({shortcut})",
  "query.placeholderHint": "Editor placeholder — CodeMirror 6 arrives in Phase 1",
  "query.initialSql":
    "-- Phase 1 will connect this editor to CodeMirror 6 + MySQL / MariaDB\nSELECT 1 AS status;\n",

  "bottomPanel.title": "Output & Logs",
  "bottomPanel.clearLogs": "Clear logs",
  "bottomPanel.hidePanel": "Hide panel",
  "bottomPanel.empty": "No log entries.",

  "statusBar.portableMode": "Portable Mode",
  "statusBar.initializing": "Initializing...",

  "logs.boot": "DbCat Phase 0 portable workbench initialized.",
  "logs.dataDirReady": "Portable data directory ready: {dir}",
  "logs.driversRegistered": "Target Phase 1 drivers registered: {drivers}",
  "logs.hydrateFailed": "Failed to hydrate runtime state: {error}",
  "logs.themePersistFailed": "Could not persist theme setting: {error}",
  "logs.localePersistFailed": "Could not persist language setting: {error}",
  "logs.newConnectionComingSoon":
    "New Connection dialog arrives in Phase 1 (MySQL / MariaDB driver + encrypted local vault).",
  "logs.runQueryComingSoon":
    "Query execution ({shortcut}) will be wired to MySQL / MariaDB in Phase 1.",
} as const;

export type MessageKey = keyof typeof enUS;
export type Messages = Record<MessageKey, string>;
