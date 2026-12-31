import type { Messages } from "./en-US";

export const zhCN: Messages = {
  "topBar.portableBadge": "便携版",
  "topBar.newConnection": "新建连接",
  "topBar.newQuery": "新建查询",
  "topBar.toggleSidebar": "切换侧边栏 ({shortcut})",
  "topBar.toggleOutput": "切换输出面板 ({shortcut})",
  "topBar.switchToLight": "切换为亮色主题",
  "topBar.switchToDark": "切换为暗色主题",
  "topBar.switchLanguage": "切换语言 (中文 / EN)",

  "sidebar.connections": "连接",
  "sidebar.filterPlaceholder": "筛选连接...",
  "sidebar.emptyTitle": "暂无连接",
  "sidebar.emptyDesc": "MySQL / MariaDB 连接管理将于 Phase 1 上线。",

  "tabs.welcome": "欢迎",
  "tabs.queryTitle": "查询 {n}",
  "tabs.closeTab": "关闭 {title}",

  "welcome.title": "DbCat 工作台",
  "welcome.subtitle": "Phase 0 便携式底座已就绪，下一步接入 Phase 1 MySQL / MariaDB 驱动。",
  "welcome.openScratchQuery": "打开草稿查询",
  "welcome.dataDirLabel": "数据目录",
  "welcome.dataDirDebugHint": "开发态工作区隔离目录",
  "welcome.dataDirReleaseHint": "可执行文件同级 ./data/ 目录",
  "welcome.webviewLabel": "WebView2 独立缓存",
  "welcome.webviewHint": "不写入 %LOCALAPPDATA%",
  "welcome.vaultLabel": "本地凭据保险库",
  "welcome.vaultHint": "保存于 data/vault.key — 零注册表写入",
  "welcome.driversLabel": "Phase 1 目标驱动",
  "welcome.driversHint": "计划使用纯 Rust TLS (rustls)",
  "welcome.loading": "加载中...",
  "welcome.shortcutsTitle": "快捷键",
  "welcome.shortcutNewQuery": "新建查询标签页",
  "welcome.shortcutToggleSidebar": "切换侧边栏",
  "welcome.shortcutToggleOutput": "切换输出面板",
  "welcome.shortcutRunSql": "执行 SQL (Phase 1)",

  "query.run": "运行 ({shortcut})",
  "query.placeholderHint": "编辑器占位 — CodeMirror 6 将于 Phase 1 接入",
  "query.initialSql":
    "-- Phase 1 将接入 CodeMirror 6 与 MySQL / MariaDB 执行引擎\nSELECT 1 AS status;\n",

  "bottomPanel.title": "输出与日志",
  "bottomPanel.clearLogs": "清空日志",
  "bottomPanel.hidePanel": "隐藏面板",
  "bottomPanel.empty": "暂无日志记录。",

  "statusBar.portableMode": "便携模式",
  "statusBar.initializing": "初始化中...",

  "logs.boot": "DbCat Phase 0 便携工作台已初始化。",
  "logs.dataDirReady": "便携数据目录已就绪：{dir}",
  "logs.driversRegistered": "Phase 1 目标驱动已注册：{drivers}",
  "logs.hydrateFailed": "读取运行时状态失败：{error}",
  "logs.themePersistFailed": "无法保存主题设置：{error}",
  "logs.localePersistFailed": "无法保存语言设置：{error}",
  "logs.newConnectionComingSoon":
    "新建连接对话框将于 Phase 1 上线（MySQL / MariaDB 驱动 + 本地加密凭据库）。",
  "logs.runQueryComingSoon": "查询执行（{shortcut}）将于 Phase 1 接入 MySQL / MariaDB。",
};
