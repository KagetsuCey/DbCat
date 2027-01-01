import {
  Activity,
  BookMarked,
  Bot,
  Database,
  FilePlus2,
  GitCompareArrows,
  GitFork,
  Languages,
  Moon,
  PanelBottom,
  PanelLeft,
  Plug,
  Plus,
  Search,
  Shield,
  Sun,
} from "lucide-react";
import { useI18n } from "@/i18n";
import { formatShortcut } from "@/lib/platform";
import { useWorkbenchStore } from "@/store/workbench";

export function TopBar() {
  const { locale, toggleLocale, t } = useI18n();
  const theme = useWorkbenchStore((s) => s.theme);
  const toggleTheme = useWorkbenchStore((s) => s.toggleTheme);
  const sidebarCollapsed = useWorkbenchStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useWorkbenchStore((s) => s.toggleSidebar);
  const bottomPanelOpen = useWorkbenchStore((s) => s.bottomPanelOpen);
  const toggleBottomPanel = useWorkbenchStore((s) => s.toggleBottomPanel);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openSecurityModal = useWorkbenchStore((s) => s.openSecurityModal);
  const openMcpModal = useWorkbenchStore((s) => s.openMcpModal);
  const mcpRunning = useWorkbenchStore((s) => s.mcpRunning);
  const openAiAssistantModal = useWorkbenchStore((s) => s.openAiAssistantModal);
  const openCommandPalette = useWorkbenchStore((s) => s.openCommandPalette);
  const openSnippetsModal = useWorkbenchStore((s) => s.openSnippetsModal);
  const openProcesslistModal = useWorkbenchStore((s) => s.openProcesslistModal);
  const openSchemaDiffTab = useWorkbenchStore((s) => s.openSchemaDiffTab);
  const openErDiagramTab = useWorkbenchStore((s) => s.openErDiagramTab);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const connections = useWorkbenchStore((s) => s.connections);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);
  const isMasterVault = vaultStatus?.mode === "master_password";

  const handleNewConnection = () => {
    openNewConnectionModal();
  };

  return (
    <header
      className="flex h-12 shrink-0 items-center justify-between border-b px-3.5"
      style={{
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div className="flex items-center gap-3">
        <div className="flex items-center gap-2 pr-2">
          <div
            className="flex h-7 w-7 items-center justify-center rounded-md"
            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          >
            <Database className="h-4 w-4" />
          </div>
          <span className="text-[15px] font-semibold tracking-tight">DbCat</span>
          <span
            className="rounded px-1.5 py-0.5 text-[11px] font-medium uppercase tracking-wider"
            style={{
              backgroundColor: "var(--bg-elevated)",
              color: "var(--text-muted)",
              border: "1px solid var(--border-subtle)",
            }}
          >
            {t("topBar.portableBadge")}
          </span>
        </div>

        <button
          type="button"
          onClick={handleNewConnection}
          className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium transition-colors hover:opacity-90"
          style={{
            backgroundColor: "var(--accent)",
            color: "#0b1220",
          }}
        >
          <Plus className="h-4 w-4" />
          {t("topBar.newConnection")}
        </button>

        <button
          type="button"
          onClick={() => openQueryTab()}
          title={t("topBar.newQuery") + ` (${formatShortcut("Mod+T")})`}
          className="flex cursor-pointer items-center gap-1.5 rounded border px-3 py-1.5 text-[13px] font-medium transition-colors"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-primary)",
          }}
        >
          <FilePlus2 className="h-4 w-4" />
          {t("topBar.newQuery")}
        </button>
      </div>

      <div className="flex items-center gap-1">
        <button
          type="button"
          onClick={openCommandPalette}
          title={t("topBar.search", { shortcut: formatShortcut("Mod+K") })}
          className="flex h-8 cursor-pointer items-center gap-1.5 rounded border px-2 text-xs transition-colors"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-canvas)",
            color: "var(--text-secondary)",
          }}
        >
          <Search className="h-3.5 w-3.5" />
          <kbd className="font-mono text-[10px] opacity-80">{formatShortcut("Mod+K")}</kbd>
        </button>

        <button
          type="button"
          onClick={() => openSnippetsModal(null)}
          title={t("topBar.snippets")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{ color: "var(--text-secondary)" }}
        >
          <BookMarked className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openSchemaDiffTab()}
          disabled={!connections.some((c) => c.db_type !== "redis")}
          title={t("topBar.schemaDiff")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <GitCompareArrows className="h-4 w-4" />
        </button>

        <button
          type="button"
          disabled={
            !Object.keys(connectedIds).some(
              (cid) =>
                connections.find((c) => c.id === cid)?.db_type !== "redis" &&
                (databasesByConn[cid]?.length ?? 0) > 0,
            )
          }
          onClick={() => {
            const cid = Object.keys(connectedIds).find(
              (id) =>
                connections.find((c) => c.id === id)?.db_type !== "redis" &&
                (databasesByConn[id]?.length ?? 0) > 0,
            );
            if (!cid) return;
            const c = connections.find((x) => x.id === cid);
            const db = databasesByConn[cid]?.[0];
            if (!db) return;
            openErDiagramTab(cid, db, c?.db_type === "postgres" ? "public" : undefined);
          }}
          title={t("topBar.erDiagram")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <GitFork className="h-4 w-4" />
        </button>

        <button
          type="button"
          disabled={!connections.some((c) => c.db_type !== "sqlite")}
          onClick={() => openProcesslistModal()}
          title={t("topBar.processlist")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <Activity className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={toggleSidebar}
          title={t("topBar.toggleSidebar", { shortcut: formatShortcut("Mod+B") })}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{
            color: sidebarCollapsed ? "var(--text-muted)" : "var(--text-primary)",
            backgroundColor: sidebarCollapsed ? "transparent" : "var(--bg-elevated)",
          }}
        >
          <PanelLeft className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={toggleBottomPanel}
          title={t("topBar.toggleOutput", { shortcut: formatShortcut("Mod+J") })}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{
            color: bottomPanelOpen ? "var(--text-primary)" : "var(--text-muted)",
            backgroundColor: bottomPanelOpen ? "var(--bg-elevated)" : "transparent",
          }}
        >
          <PanelBottom className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openAiAssistantModal({ task: "generate_sql" })}
          title={t("topBar.aiAssistant")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{ color: "var(--accent)" }}
        >
          <Bot className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={openMcpModal}
          title={t("topBar.mcpServer")}
          className="relative flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{
            color: mcpRunning ? "var(--success)" : "var(--text-secondary)",
            backgroundColor: mcpRunning ? "rgba(34,197,94,0.12)" : "transparent",
          }}
        >
          <Plug className="h-4 w-4" />
          {mcpRunning && (
            <span
              className="absolute top-1 right-1 h-1.5 w-1.5 rounded-full"
              style={{ backgroundColor: "var(--success)" }}
            />
          )}
        </button>

        <button
          type="button"
          onClick={openSecurityModal}
          title={t("topBar.security")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{
            color: isMasterVault ? "var(--success)" : "var(--text-secondary)",
            backgroundColor: isMasterVault ? "rgba(34,197,94,0.12)" : "transparent",
          }}
        >
          <Shield className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => {
            void toggleLocale();
          }}
          title={t("topBar.switchLanguage")}
          className="flex h-8 cursor-pointer items-center gap-1.5 rounded px-2.5 text-xs font-medium transition-colors"
          style={{
            color: "var(--text-secondary)",
          }}
        >
          <Languages className="h-4 w-4" />
          <span>{locale === "zh-CN" ? "中文" : "EN"}</span>
        </button>

        <button
          type="button"
          onClick={() => {
            void toggleTheme();
          }}
          title={theme === "dark" ? t("topBar.switchToLight") : t("topBar.switchToDark")}
          className="flex h-8 w-8 cursor-pointer items-center justify-center rounded transition-colors"
          style={{
            color: "var(--text-secondary)",
          }}
        >
          {theme === "dark" ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
        </button>
      </div>
    </header>
  );
}
