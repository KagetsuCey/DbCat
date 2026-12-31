import { HardDrive } from "lucide-react";
import { useI18n } from "@/i18n";
import { useWorkbenchStore } from "@/store/workbench";

export function StatusBar() {
  const { t } = useI18n();
  const runtimeInfo = useWorkbenchStore((s) => s.runtimeInfo);

  return (
    <footer
      className="flex h-7 shrink-0 items-center justify-between border-t px-3.5 text-xs"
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

      <div
        className="flex shrink-0 items-center gap-3 font-mono text-xs"
        style={{ color: "var(--text-muted)" }}
      >
        <span>{runtimeInfo?.supported_drivers.join(" / ") ?? "MySQL / MariaDB"}</span>
        <span>v{runtimeInfo?.app_version ?? "0.1.0"}</span>
      </div>
    </footer>
  );
}
