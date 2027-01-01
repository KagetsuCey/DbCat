import { HardDrive, Lock, Plug, ShieldCheck } from "lucide-react";
import { DbEngineIcon } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function StatusBar() {
  const { t } = useI18n();
  const runtimeInfo = useWorkbenchStore((s) => s.runtimeInfo);
  const connectedCount = useWorkbenchStore((s) => Object.keys(s.connectedIds).length);
  const activeConnId = useWorkbenchStore((s) => {
    const tab = s.tabs.find((item) => item.id === s.activeTabId);
    return tab &&
      (tab.type === "query" ||
        tab.type === "table" ||
        tab.type === "designer" ||
        tab.type === "redis" ||
        tab.type === "mongo" ||
        tab.type === "er_diagram")
      ? tab.connectionId
      : undefined;
  });
  const activeDb = useWorkbenchStore((s) => {
    const tab = s.tabs.find((item) => item.id === s.activeTabId);
    if (!tab) return undefined;
    if (
      tab.type === "query" ||
      tab.type === "table" ||
      tab.type === "designer" ||
      tab.type === "mongo" ||
      tab.type === "er_diagram"
    ) {
      return tab.database;
    }
    return tab.type === "redis" ? `db${tab.dbIndex}` : undefined;
  });
  const activeConn = useWorkbenchStore((s) =>
    activeConnId ? s.connections.find((c) => c.id === activeConnId) : undefined,
  );
  const mcpRunning = useWorkbenchStore((s) => s.mcpRunning);
  const openMcpModal = useWorkbenchStore((s) => s.openMcpModal);
  const vaultMode = useWorkbenchStore((s) => s.vaultStatus?.mode);
  const openSecurityModal = useWorkbenchStore((s) => s.openSecurityModal);
  const lockVaultAction = useWorkbenchStore((s) => s.lockVaultAction);
  const isMasterVault = vaultMode === "master_password";

  return (
    <footer
      className="flex h-7 shrink-0 items-center justify-between gap-3 border-t px-3 text-xs"
      style={{
        backgroundColor: "var(--bg-elevated)",
        borderColor: "var(--border-subtle)",
        color: "var(--text-secondary)",
      }}
    >
      <div className="flex min-w-0 items-center gap-2">
        <span
          className="h-2 w-2 shrink-0 rounded-full"
          style={{ backgroundColor: "var(--success)" }}
        />
        <span className="shrink-0 font-medium">{t("statusBar.portableMode")}</span>
        <span style={{ color: "var(--border-strong)" }}>|</span>
        <HardDrive className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
        <span className="truncate font-mono select-text" title={runtimeInfo?.data_dir}>
          {runtimeInfo?.data_dir ?? t("statusBar.initializing")}
        </span>
      </div>

      <div className="flex shrink-0 items-center gap-2.5 text-xs">
        {activeConn && (
          <div
            className="flex items-center gap-1.5 rounded px-1.5 py-0.5 font-mono text-[11px]"
            style={{
              backgroundColor: "var(--bg-surface)",
              border: "1px solid var(--border-subtle)",
              color: "var(--text-primary)",
            }}
          >
            <DbEngineIcon dbType={activeConn.db_type} size={13} />
            <span className="max-w-36 truncate">{activeConn.name}</span>
            {activeDb && (
              <>
                <span style={{ color: "var(--text-muted)" }}>/</span>
                <span className="max-w-28 truncate" style={{ color: "var(--text-secondary)" }}>
                  {activeDb}
                </span>
              </>
            )}
          </div>
        )}

        {connectedCount > 0 && (
          <span
            className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 font-mono text-[11px]"
            style={{
              backgroundColor: "rgba(34,197,94,0.12)",
              color: "var(--success)",
            }}
          >
            <span
              className="h-1.5 w-1.5 rounded-full"
              style={{ backgroundColor: "var(--success)" }}
            />
            {t("statusBar.connectedCount", { count: connectedCount })}
          </span>
        )}

        {mcpRunning && (
          <button
            type="button"
            onClick={openMcpModal}
            className="dbcat-icon-btn inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 font-mono text-[11px]"
            style={{
              backgroundColor: "rgba(34,197,94,0.12)",
              color: "var(--success)",
            }}
          >
            <Plug className="h-3 w-3" />
            <span>{t("statusBar.mcpActive")}</span>
          </button>
        )}

        <button
          type="button"
          onClick={openSecurityModal}
          className="dbcat-icon-btn inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px]"
          style={{
            color: isMasterVault ? "var(--success)" : "var(--text-muted)",
          }}
        >
          {isMasterVault ? (
            <ShieldCheck className="h-3 w-3" />
          ) : (
            <Lock className="h-3 w-3" />
          )}
          <span>{isMasterVault ? t("statusBar.vaultMaster") : t("statusBar.vaultPortable")}</span>
        </button>

        {isMasterVault && (
          <button
            type="button"
            onClick={() => void lockVaultAction()}
            title={t("topBar.lockVault")}
            className="dbcat-icon-btn inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[11px]"
            style={{ color: "var(--warning)" }}
          >
            <Lock className="h-3 w-3" />
          </button>
        )}

        <span className="font-mono text-[11px]" style={{ color: "var(--text-muted)" }}>
          v{runtimeInfo?.app_version ?? "0.1.0"}
        </span>
      </div>
    </footer>
  );
}
