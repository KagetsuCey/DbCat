import { Code2, Database, FolderOpen, Lock, Play, ShieldCheck, X } from "lucide-react";
import { useI18n } from "@/i18n";
import { formatShortcut } from "@/lib/platform";
import { type WorkbenchTab, useWorkbenchStore } from "@/store/workbench";

function WelcomeView() {
  const { t } = useI18n();
  const runtimeInfo = useWorkbenchStore((s) => s.runtimeInfo);
  const openQueryTab = useWorkbenchStore((s) => s.openQueryTab);

  const loadingText = t("welcome.loading");
  const cards = [
    {
      icon: FolderOpen,
      label: t("welcome.dataDirLabel"),
      value: runtimeInfo?.data_dir ?? loadingText,
      hint: runtimeInfo?.is_debug ? t("welcome.dataDirDebugHint") : t("welcome.dataDirReleaseHint"),
    },
    {
      icon: ShieldCheck,
      label: t("welcome.webviewLabel"),
      value: runtimeInfo?.webview_dir ?? loadingText,
      hint: t("welcome.webviewHint"),
    },
    {
      icon: Lock,
      label: t("welcome.vaultLabel"),
      value: runtimeInfo?.encryption_mode ?? "portable (ChaCha20-Poly1305)",
      hint: t("welcome.vaultHint"),
    },
    {
      icon: Database,
      label: t("welcome.driversLabel"),
      value: runtimeInfo?.supported_drivers.join(" / ") ?? "MySQL / MariaDB",
      hint: t("welcome.driversHint"),
    },
  ];

  const shortcuts = [
    { label: t("welcome.shortcutNewQuery"), combo: formatShortcut("Mod+T") },
    { label: t("welcome.shortcutToggleSidebar"), combo: formatShortcut("Mod+B") },
    { label: t("welcome.shortcutToggleOutput"), combo: formatShortcut("Mod+J") },
    { label: t("welcome.shortcutRunSql"), combo: formatShortcut("Mod+Enter") },
  ];

  return (
    <div className="flex h-full flex-col overflow-y-auto p-6">
      <div className="mx-auto w-full max-w-4xl">
        <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
          <div>
            <h1 className="text-2xl font-semibold tracking-tight">{t("welcome.title")}</h1>
            <p className="mt-1.5 text-sm" style={{ color: "var(--text-secondary)" }}>
              {t("welcome.subtitle")}
            </p>
          </div>
          <button
            type="button"
            onClick={openQueryTab}
            className="flex cursor-pointer items-center gap-1.5 rounded border px-3.5 py-2 text-[13px] font-medium transition-colors"
            style={{
              backgroundColor: "var(--accent-soft)",
              borderColor: "var(--accent)",
              color: "var(--accent)",
            }}
          >
            <Code2 className="h-4 w-4" />
            {t("welcome.openScratchQuery")}
          </button>
        </div>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          {cards.map((card) => {
            const Icon = card.icon;
            return (
              <div
                key={card.label}
                className="rounded-lg border p-4"
                style={{
                  backgroundColor: "var(--bg-surface)",
                  borderColor: "var(--border-subtle)",
                }}
              >
                <div
                  className="flex items-center gap-2 text-[13px] font-medium"
                  style={{ color: "var(--text-secondary)" }}
                >
                  <Icon className="h-4 w-4" style={{ color: "var(--accent)" }} />
                  <span>{card.label}</span>
                </div>
                <div
                  className="mt-2.5 truncate font-mono text-[13px] select-text"
                  title={card.value}
                  style={{ color: "var(--text-primary)" }}
                >
                  {card.value}
                </div>
                <div className="mt-1.5 text-xs" style={{ color: "var(--text-muted)" }}>
                  {card.hint}
                </div>
              </div>
            );
          })}
        </div>

        <div
          className="mt-5 rounded-lg border p-4"
          style={{
            backgroundColor: "var(--bg-surface)",
            borderColor: "var(--border-subtle)",
          }}
        >
          <h2
            className="mb-3 text-xs font-semibold uppercase tracking-wider"
            style={{ color: "var(--text-secondary)" }}
          >
            {t("welcome.shortcutsTitle")}
          </h2>
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {shortcuts.map((s) => (
              <div key={s.label} className="flex items-center justify-between text-[13px]">
                <span style={{ color: "var(--text-secondary)" }}>{s.label}</span>
                <kbd
                  className="rounded border px-2 py-0.5 font-mono text-xs"
                  style={{
                    backgroundColor: "var(--bg-elevated)",
                    borderColor: "var(--border-strong)",
                    color: "var(--text-primary)",
                  }}
                >
                  {s.combo}
                </kbd>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

export function TabWorkspace() {
  const { t } = useI18n();
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const setActiveTab = useWorkbenchStore((s) => s.setActiveTab);
  const closeTab = useWorkbenchStore((s) => s.closeTab);
  const updateTabSql = useWorkbenchStore((s) => s.updateTabSql);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);
  const bottomPanelOpen = useWorkbenchStore((s) => s.bottomPanelOpen);
  const toggleBottomPanel = useWorkbenchStore((s) => s.toggleBottomPanel);

  const activeTab = tabs.find((tab) => tab.id === activeTabId) ?? tabs[0];

  const getTabTitle = (tab: WorkbenchTab) => {
    if (tab.type === "welcome") return t("tabs.welcome");
    return t("tabs.queryTitle", { n: tab.queryIndex ?? 1 });
  };

  const handleRunPlaceholder = () => {
    addLogKey("warn", "logs.runQueryComingSoon", { shortcut: formatShortcut("Mod+Enter") });
    if (!bottomPanelOpen) toggleBottomPanel();
  };

  return (
    <section
      className="flex min-h-0 flex-1 flex-col"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      {/* Tab bar */}
      <div
        className="flex h-10 shrink-0 items-center overflow-x-auto border-b"
        style={{
          backgroundColor: "var(--bg-elevated)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {tabs.map((tab) => {
          const isActive = tab.id === activeTab?.id;
          const title = getTabTitle(tab);
          return (
            <div
              key={tab.id}
              onClick={() => setActiveTab(tab.id)}
              className="group flex h-full cursor-pointer items-center gap-2 border-r px-3.5 text-[13px] transition-colors"
              style={{
                borderColor: "var(--border-subtle)",
                backgroundColor: isActive ? "var(--bg-canvas)" : "transparent",
                color: isActive ? "var(--text-primary)" : "var(--text-secondary)",
                borderTop: isActive ? "2px solid var(--accent)" : "2px solid transparent",
              }}
            >
              {tab.type === "query" ? (
                <Code2 className="h-4 w-4 shrink-0" style={{ color: "var(--accent)" }} />
              ) : (
                <Database className="h-4 w-4 shrink-0" style={{ color: "var(--text-muted)" }} />
              )}
              <span className="whitespace-nowrap">{title}</span>
              <button
                type="button"
                aria-label={t("tabs.closeTab", { title })}
                onClick={(e) => {
                  e.stopPropagation();
                  closeTab(tab.id);
                }}
                className="ml-1 flex h-5 w-5 cursor-pointer items-center justify-center rounded opacity-60 transition-opacity hover:opacity-100"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          );
        })}
      </div>

      {/* Tab content */}
      <div className="min-h-0 flex-1">
        {activeTab?.type === "welcome" ? (
          <WelcomeView />
        ) : activeTab ? (
          <div className="flex h-full flex-col">
            <div
              className="flex h-10 shrink-0 items-center justify-between border-b px-3.5"
              style={{
                backgroundColor: "var(--bg-surface)",
                borderColor: "var(--border-subtle)",
              }}
            >
              <button
                type="button"
                onClick={handleRunPlaceholder}
                className="flex cursor-pointer items-center gap-1.5 rounded px-3 py-1.5 text-[13px] font-medium"
                style={{
                  backgroundColor: "var(--accent-soft)",
                  color: "var(--accent)",
                }}
              >
                <Play className="h-3.5 w-3.5 fill-current" />
                {t("query.run", { shortcut: formatShortcut("Mod+Enter") })}
              </button>
              <span className="text-xs" style={{ color: "var(--text-muted)" }}>
                {t("query.placeholderHint")}
              </span>
            </div>
            <textarea
              value={activeTab.sql ?? ""}
              onChange={(e) => updateTabSql(activeTab.id, e.target.value)}
              spellCheck={false}
              className="h-full w-full resize-none bg-transparent p-4 font-mono text-[13.5px] leading-6 outline-none select-text"
              style={{ color: "var(--text-primary)" }}
            />
          </div>
        ) : null}
      </div>
    </section>
  );
}
