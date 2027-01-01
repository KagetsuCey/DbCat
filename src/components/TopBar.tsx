import { useEffect, useRef, useState } from "react";
import {
  Activity,
  ArrowLeftRight,
  BookMarked,
  Bot,
  Check,
  FilePlus2,
  FolderOpen,
  GitCompareArrows,
  GitFork,
  HeartPulse,
  Repeat2,
  Languages,
  ListChecks,
  Lock,
  Moon,
  Palette,
  PanelBottom,
  PanelLeft,
  Plug,
  Plus,
  Search,
  SearchCode,
  Shield,
  Sun,
} from "lucide-react";
import { DbCatLogo } from "@/components/DbCatLogo";
import { useI18n } from "@/i18n";
import { formatShortcut } from "@/lib/platform";
import { openSqlFileDialog } from "@/lib/sqlFileActions";
import { ACCENT_PRESETS, type AccentPreset, useWorkbenchStore } from "@/store/workbench";

const ACCENT_LABEL_KEYS: Record<
  AccentPreset,
  "accent.sky" | "accent.indigo" | "accent.emerald" | "accent.amber" | "accent.rose"
> = {
  sky: "accent.sky",
  indigo: "accent.indigo",
  emerald: "accent.emerald",
  amber: "accent.amber",
  rose: "accent.rose",
};

function Divider() {
  return (
    <span
      className="mx-1 h-4 w-px shrink-0"
      style={{ backgroundColor: "var(--border-subtle)" }}
      aria-hidden="true"
    />
  );
}

export function TopBar() {
  const { locale, toggleLocale, t } = useI18n();
  const theme = useWorkbenchStore((s) => s.theme);
  const toggleTheme = useWorkbenchStore((s) => s.toggleTheme);
  const accent = useWorkbenchStore((s) => s.accent);
  const setAccent = useWorkbenchStore((s) => s.setAccent);
  const sidebarCollapsed = useWorkbenchStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useWorkbenchStore((s) => s.toggleSidebar);
  const bottomPanelOpen = useWorkbenchStore((s) => s.bottomPanelOpen);
  const toggleBottomPanel = useWorkbenchStore((s) => s.toggleBottomPanel);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);
  const openNewConnectionModal = useWorkbenchStore((s) => s.openNewConnectionModal);
  const openSecurityModal = useWorkbenchStore((s) => s.openSecurityModal);
  const lockVaultAction = useWorkbenchStore((s) => s.lockVaultAction);
  const openMcpModal = useWorkbenchStore((s) => s.openMcpModal);
  const mcpRunning = useWorkbenchStore((s) => s.mcpRunning);
  const aiSidebarOpen = useWorkbenchStore((s) => s.aiSidebarOpen);
  const toggleAiSidebar = useWorkbenchStore((s) => s.toggleAiSidebar);
  const openCommandPalette = useWorkbenchStore((s) => s.openCommandPalette);
  const openSnippetsModal = useWorkbenchStore((s) => s.openSnippetsModal);
  const openTaskProfilesModal = useWorkbenchStore((s) => s.openTaskProfilesModal);
  const openProcesslistModal = useWorkbenchStore((s) => s.openProcesslistModal);
  const openSchemaDiffTab = useWorkbenchStore((s) => s.openSchemaDiffTab);
  const openDataDiffTab = useWorkbenchStore((s) => s.openDataDiffTab);
  const openErDiagramTab = useWorkbenchStore((s) => s.openErDiagramTab);
  const openMonitorTab = useWorkbenchStore((s) => s.openMonitorTab);
  const openDbSearchModal = useWorkbenchStore((s) => s.openDbSearchModal);
  const openDataTransferModal = useWorkbenchStore((s) => s.openDataTransferModal);
  const connectedIds = useWorkbenchStore((s) => s.connectedIds);
  const databasesByConn = useWorkbenchStore((s) => s.databasesByConn);
  const connections = useWorkbenchStore((s) => s.connections);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);
  const isMasterVault = vaultStatus?.mode === "master_password";

  const [accentMenuOpen, setAccentMenuOpen] = useState(false);
  const accentMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!accentMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (accentMenuRef.current && !accentMenuRef.current.contains(e.target as Node)) {
        setAccentMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setAccentMenuOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [accentMenuOpen]);

  return (
    <header
      className="flex h-12 shrink-0 items-center justify-between gap-2 border-b px-3.5"
      style={{
        backgroundColor: "var(--bg-surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div className="flex items-center gap-2.5">
        <div className="flex items-center gap-2 pr-1.5">
          <DbCatLogo size={26} className="shrink-0" />
          <span className="text-[15px] font-semibold tracking-tight">DbCat</span>
          <span
            className="rounded px-1.5 py-0.5 text-[10px] font-medium uppercase tracking-wider"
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
          onClick={() => openNewConnectionModal()}
          className="flex cursor-pointer items-center gap-1.5 rounded-md px-3 py-1.5 text-[13px] font-medium transition-all hover:opacity-90 active:scale-[0.98]"
          style={{
            backgroundColor: "var(--accent)",
            color: "var(--accent-fg)",
            boxShadow: "var(--shadow-sm)",
          }}
        >
          <Plus className="h-4 w-4" />
          {t("topBar.newConnection")}
        </button>

        <button
          type="button"
          onClick={() => openQueryTab()}
          title={t("topBar.newQuery") + ` (${formatShortcut("Mod+T")})`}
          className="dbcat-icon-btn flex cursor-pointer items-center gap-1.5 rounded-md border px-3 py-1.5 text-[13px] font-medium"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-primary)",
          }}
        >
          <FilePlus2 className="h-4 w-4" />
          {t("topBar.newQuery")}
        </button>

        <button
          type="button"
          onClick={() => void openSqlFileDialog()}
          title={`${t("topBar.openSqlFile")} (${formatShortcut("Mod+O")})`}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md border"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
            color: "var(--text-secondary)",
          }}
        >
          <FolderOpen className="h-4 w-4" />
        </button>
      </div>

      <div className="flex items-center gap-1">
        <button
          type="button"
          onClick={openCommandPalette}
          title={t("topBar.search", { shortcut: formatShortcut("Mod+K") })}
          className="dbcat-icon-btn flex h-8 cursor-pointer items-center gap-2 rounded-md border px-2.5 text-xs"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-canvas)",
            color: "var(--text-secondary)",
          }}
        >
          <Search className="h-3.5 w-3.5" />
          <kbd className="dbcat-kbd text-[10px] leading-none">{formatShortcut("Mod+K")}</kbd>
        </button>

        <Divider />

        <button
          type="button"
          onClick={() => openSnippetsModal(null)}
          title={t("topBar.snippets")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          <BookMarked className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openDbSearchModal()}
          title={`${t("topBar.dbSearch")} (${formatShortcut("Mod+Shift+H")})`}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          <SearchCode className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openDataTransferModal()}
          title={t("topBar.dataTransfer")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          <ArrowLeftRight className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openTaskProfilesModal()}
          title={t("topBar.taskProfiles")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          <ListChecks className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openSchemaDiffTab()}
          disabled={
            !connections.some(
              (c) => c.db_type !== "redis" && c.db_type !== "mongodb",
            )
          }
          title={t("topBar.schemaDiff")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md disabled:cursor-default disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <GitCompareArrows className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={() => openDataDiffTab()}
          disabled={
            !connections.some(
              (c) =>
                c.db_type !== "redis" &&
                c.db_type !== "clickhouse" &&
                c.db_type !== "mssql" &&
                c.db_type !== "mongodb",
            )
          }
          title={t("topBar.dataDiff")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md disabled:cursor-default disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <Repeat2 className="h-4 w-4" />
        </button>

        <button
          type="button"
          disabled={
            !Object.keys(connectedIds).some(
              (cid) => {
                const dt = connections.find((c) => c.id === cid)?.db_type;
                return (
                  dt !== "redis" &&
                  dt !== "clickhouse" &&
                  dt !== "mongodb" &&
                  (databasesByConn[cid]?.length ?? 0) > 0
                );
              },
            )
          }
          onClick={() => {
            const cid = Object.keys(connectedIds).find((id) => {
              const dt = connections.find((c) => c.id === id)?.db_type;
              return (
                dt !== "redis" &&
                dt !== "clickhouse" &&
                dt !== "mongodb" &&
                (databasesByConn[id]?.length ?? 0) > 0
              );
            });
            if (!cid) return;
            const c = connections.find((x) => x.id === cid);
            const db = databasesByConn[cid]?.[0];
            if (!db) return;
            openErDiagramTab(
              cid,
              db,
              c?.db_type === "postgres" ? "public" : c?.db_type === "mssql" ? "dbo" : undefined,
            );
          }}
          title={t("topBar.erDiagram")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md disabled:cursor-default disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <GitFork className="h-4 w-4" />
        </button>

        <button
          type="button"
          disabled={!connections.some((c) => c.db_type !== "sqlite")}
          onClick={() => openProcesslistModal()}
          title={t("topBar.processlist")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md disabled:cursor-default disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <Activity className="h-4 w-4" />
        </button>

        <button
          type="button"
          disabled={!connections.some((c) => c.db_type !== "sqlite")}
          onClick={() => openMonitorTab()}
          title={t("topBar.serverMonitor")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md disabled:cursor-default disabled:opacity-40"
          style={{ color: "var(--text-secondary)" }}
        >
          <HeartPulse className="h-4 w-4" />
        </button>

        <Divider />

        <button
          type="button"
          onClick={toggleAiSidebar}
          title={t("topBar.aiCopilotSidebar")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md border"
          style={{
            color: aiSidebarOpen ? "var(--accent-fg)" : "var(--accent)",
            backgroundColor: aiSidebarOpen ? "var(--accent)" : "var(--accent-soft)",
            borderColor: "var(--accent-border)",
          }}
        >
          <Bot className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={openMcpModal}
          title={t("topBar.mcpServer")}
          className="dbcat-icon-btn relative flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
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

        <Divider />

        <button
          type="button"
          onClick={toggleSidebar}
          title={t("topBar.toggleSidebar", { shortcut: formatShortcut("Mod+B") })}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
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
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{
            color: bottomPanelOpen ? "var(--text-primary)" : "var(--text-muted)",
            backgroundColor: bottomPanelOpen ? "var(--bg-elevated)" : "transparent",
          }}
        >
          <PanelBottom className="h-4 w-4" />
        </button>

        <button
          type="button"
          onClick={openSecurityModal}
          title={t("topBar.security")}
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{
            color: isMasterVault ? "var(--success)" : "var(--text-secondary)",
            backgroundColor: isMasterVault ? "rgba(34,197,94,0.12)" : "transparent",
          }}
        >
          <Shield className="h-4 w-4" />
        </button>

        {isMasterVault && (
          <button
            type="button"
            onClick={() => void lockVaultAction()}
            title={t("topBar.lockVault")}
            className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
            style={{
              color: "var(--warning)",
              backgroundColor: "rgba(245,158,11,0.10)",
            }}
          >
            <Lock className="h-4 w-4" />
          </button>
        )}

        <div ref={accentMenuRef} className="relative">
          <button
            type="button"
            onClick={() => setAccentMenuOpen((v) => !v)}
            title={t("topBar.accentTheme")}
            aria-haspopup="menu"
            aria-expanded={accentMenuOpen}
            className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
            style={{
              color: "var(--accent)",
              backgroundColor: accentMenuOpen ? "var(--bg-elevated)" : "transparent",
            }}
          >
            <Palette className="h-4 w-4" />
          </button>

          {accentMenuOpen && (
            <div
              role="menu"
              className="dbcat-pop absolute top-10 right-0 z-50 w-40 rounded-lg border p-2"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-strong)",
              }}
            >
              <div
                className="mb-1.5 px-1 text-[11px] font-medium"
                style={{ color: "var(--text-muted)" }}
              >
                {t("topBar.accentTheme")}
              </div>
              <div className="space-y-0.5">
                {ACCENT_PRESETS.map((preset) => {
                  const swatch = theme === "light" ? preset.lightHex : preset.darkHex;
                  const active = accent === preset.id;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      role="menuitemradio"
                      aria-checked={active}
                      onClick={() => {
                        void setAccent(preset.id);
                        setAccentMenuOpen(false);
                      }}
                      className="dbcat-row-hover flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-xs"
                      style={{
                        backgroundColor: active ? "var(--accent-soft)" : undefined,
                        color: "var(--text-primary)",
                      }}
                    >
                      <span
                        className="h-3.5 w-3.5 shrink-0 rounded-full border border-black/15"
                        style={{ backgroundColor: swatch }}
                      />
                      <span className="flex-1">{t(ACCENT_LABEL_KEYS[preset.id])}</span>
                      {active && <Check className="h-3.5 w-3.5" style={{ color: swatch }} />}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>

        <button
          type="button"
          onClick={() => {
            void toggleLocale();
          }}
          title={t("topBar.switchLanguage")}
          className="dbcat-icon-btn flex h-8 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium"
          style={{ color: "var(--text-secondary)" }}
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
          className="dbcat-icon-btn flex h-8 w-8 cursor-pointer items-center justify-center rounded-md"
          style={{ color: "var(--text-secondary)" }}
        >
          {theme === "dark" ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
        </button>
      </div>
    </header>
  );
}
