import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, Copy, KeyRound, Loader2, Lock, Shield, Trash2, X } from "lucide-react";
import { ActionDialog } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import { copyTextSafe } from "@/lib/format";
import {
  type SshKnownHost,
  changeMasterPassword,
  clearSshKnownHosts,
  disableMasterPassword,
  enableMasterPassword,
  formatIpcError,
  listSshKnownHosts,
  removeSshKnownHost,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

type SecurityTab = "vault" | "ssh_hosts";

export function SecurityModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.securityModalOpen);
  const close = useWorkbenchStore((s) => s.closeSecurityModal);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);
  const refreshVaultStatus = useWorkbenchStore((s) => s.refreshVaultStatus);
  const lockVaultAction = useWorkbenchStore((s) => s.lockVaultAction);
  const openWorkspaceBundleModal = useWorkbenchStore((s) => s.openWorkspaceBundleModal);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const [activeTab, setActiveTab] = useState<SecurityTab>("vault");
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [action, setAction] = useState<"change" | "disable">("change");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const [hosts, setHosts] = useState<SshKnownHost[]>([]);
  const [hostsLoading, setHostsLoading] = useState(false);
  const [hostsError, setHostsError] = useState<string | null>(null);
  const [confirmClearOpen, setConfirmClearOpen] = useState(false);

  const isMaster = vaultStatus?.mode === "master_password";

  const loadHosts = useCallback(async () => {
    setHostsLoading(true);
    setHostsError(null);
    try {
      const list = await listSshKnownHosts();
      setHosts(list);
    } catch (err) {
      setHostsError(formatIpcError(err));
    } finally {
      setHostsLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open || activeTab !== "ssh_hosts") return;
    void loadHosts();
  }, [open, activeTab, loadHosts]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !confirmClearOpen) {
        setCurrentPassword("");
        setNewPassword("");
        setConfirmPassword("");
        setError(null);
        setSaved(false);
        close();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, close, confirmClearOpen]);

  if (!open) return null;

  const reset = () => {
    setActiveTab("vault");
    setCurrentPassword("");
    setNewPassword("");
    setConfirmPassword("");
    setError(null);
    setSaved(false);
    setHostsError(null);
    setConfirmClearOpen(false);
  };

  const handleClose = () => {
    reset();
    close();
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setSaved(false);

    if ((!isMaster || action === "change") && newPassword !== confirmPassword) {
      setError(t("security.mismatch"));
      return;
    }

    setBusy(true);
    try {
      if (!isMaster) {
        await enableMasterPassword(newPassword);
      } else if (action === "change") {
        await changeMasterPassword(currentPassword, newPassword);
      } else {
        await disableMasterPassword(currentPassword);
      }
      await refreshVaultStatus();
      setCurrentPassword("");
      setNewPassword("");
      setConfirmPassword("");
      setSaved(true);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveHost = async (endpoint: string) => {
    try {
      await removeSshKnownHost(endpoint);
      setHosts((prev) => prev.filter((h) => h.endpoint !== endpoint));
      pushToast("info", t("security.sshHostRemoved", { host: endpoint }));
    } catch (err) {
      setHostsError(formatIpcError(err));
    }
  };

  const handleClearAllHosts = async () => {
    setConfirmClearOpen(false);
    try {
      const removed = await clearSshKnownHosts();
      setHosts([]);
      pushToast("info", t("security.sshHostsCleared", { count: removed }));
    } catch (err) {
      setHostsError(formatIpcError(err));
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) handleClose();
      }}
    >
      <div
        className="dbcat-modal flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Shield className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("security.title")}</h2>
          </div>
          <button
            type="button"
            onClick={handleClose}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div
          className="flex items-center gap-1 border-b px-5 py-2 text-xs"
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
        >
          <button
            type="button"
            onClick={() => setActiveTab("vault")}
            className="flex cursor-pointer items-center gap-1.5 rounded px-2.5 py-1 font-medium"
            style={{
              backgroundColor: activeTab === "vault" ? "var(--bg-canvas)" : "transparent",
              color: activeTab === "vault" ? "var(--accent)" : "var(--text-secondary)",
            }}
          >
            <Lock className="h-3.5 w-3.5" />
            {t("security.tabVault")}
          </button>
          <button
            type="button"
            onClick={() => setActiveTab("ssh_hosts")}
            className="flex cursor-pointer items-center gap-1.5 rounded px-2.5 py-1 font-medium"
            style={{
              backgroundColor: activeTab === "ssh_hosts" ? "var(--bg-canvas)" : "transparent",
              color: activeTab === "ssh_hosts" ? "var(--accent)" : "var(--text-secondary)",
            }}
          >
            <KeyRound className="h-3.5 w-3.5" />
            {t("security.tabSshHosts")}
          </button>
        </div>

        {activeTab === "vault" ? (
          <form
            onSubmit={(e) => {
              void handleSubmit(e);
            }}
            className="flex min-h-0 flex-1 flex-col"
          >
            <div className="space-y-4 overflow-auto px-5 py-4 text-xs select-text">
              <div
                className="flex items-center justify-between gap-2 rounded border px-3 py-2 font-medium"
                style={{
                  borderColor: "var(--border-subtle)",
                  backgroundColor: "var(--bg-elevated)",
                  color: isMaster ? "var(--success)" : "var(--text-secondary)",
                }}
              >
                <span>{isMaster ? t("security.modeMaster") : t("security.modePortable")}</span>
                {isMaster && (
                  <button
                    type="button"
                    onClick={() => {
                      handleClose();
                      void lockVaultAction();
                    }}
                    className="flex cursor-pointer items-center gap-1 rounded border px-2 py-1 text-[11px] font-medium"
                    style={{
                      borderColor: "rgba(245,158,11,0.45)",
                      backgroundColor: "rgba(245,158,11,0.12)",
                      color: "var(--warning)",
                    }}
                  >
                    <Lock className="h-3 w-3" />
                    {t("security.lockNow")}
                  </button>
                )}
              </div>

              {isMaster && (
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setAction("change");
                      setError(null);
                      setSaved(false);
                    }}
                    className="flex-1 cursor-pointer rounded border px-2 py-1.5 font-medium"
                    style={{
                      borderColor: action === "change" ? "var(--accent)" : "var(--border-subtle)",
                      backgroundColor: action === "change" ? "var(--accent-soft)" : "transparent",
                    }}
                  >
                    {t("security.change")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAction("disable");
                      setError(null);
                      setSaved(false);
                    }}
                    className="flex-1 cursor-pointer rounded border px-2 py-1.5 font-medium"
                    style={{
                      borderColor: action === "disable" ? "var(--warning)" : "var(--border-subtle)",
                      backgroundColor: action === "disable" ? "rgba(245,158,11,0.12)" : "transparent",
                    }}
                  >
                    {t("security.disable")}
                  </button>
                </div>
              )}

              {isMaster && (
                <label className="block">
                  <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                    {t("security.currentPassword")}
                  </span>
                  <input
                    type="password"
                    required
                    value={currentPassword}
                    onChange={(e) => setCurrentPassword(e.target.value)}
                    className="w-full rounded border px-3 py-1.5 outline-none focus:border-sky-400"
                    style={inputStyle}
                  />
                </label>
              )}

              {(!isMaster || action === "change") && (
                <>
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                      {t("security.newPassword")}
                    </span>
                    <input
                      type="password"
                      required
                      minLength={6}
                      value={newPassword}
                      onChange={(e) => setNewPassword(e.target.value)}
                      className="w-full rounded border px-3 py-1.5 outline-none focus:border-sky-400"
                      style={inputStyle}
                    />
                  </label>

                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                      {t("security.confirmPassword")}
                    </span>
                    <input
                      type="password"
                      required
                      minLength={6}
                      value={confirmPassword}
                      onChange={(e) => setConfirmPassword(e.target.value)}
                      className="w-full rounded border px-3 py-1.5 outline-none focus:border-sky-400"
                      style={inputStyle}
                    />
                  </label>
                </>
              )}

              {error && (
                <div
                  className="rounded border px-3 py-2 break-all"
                  style={{
                    borderColor: "var(--danger)",
                    backgroundColor: "rgba(239,68,68,0.1)",
                    color: "var(--danger)",
                  }}
                >
                  {error}
                </div>
              )}

              {saved && (
                <div
                  className="flex items-center gap-1.5 rounded border px-3 py-2"
                  style={{
                    borderColor: "var(--success)",
                    backgroundColor: "rgba(34,197,94,0.1)",
                    color: "var(--success)",
                  }}
                >
                  <CheckCircle2 className="h-4 w-4" />
                  <span>{t("security.saved")}</span>
                </div>
              )}
            </div>

            <div
              className="flex items-center justify-between gap-2 border-t px-5 py-3"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <button
                type="button"
                onClick={() => {
                  handleClose();
                  openWorkspaceBundleModal();
                }}
                className="cursor-pointer rounded border px-2.5 py-1.5 text-xs"
                style={{ borderColor: "var(--border-subtle)", color: "var(--accent)" }}
              >
                {t("bundle.openFromSecurity")}
              </button>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={handleClose}
                  className="cursor-pointer rounded border px-3 py-1.5 text-xs"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
                >
                  {t("dialog.cancel")}
                </button>
                <button
                  type="submit"
                  disabled={busy}
                  className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-xs font-medium disabled:opacity-50"
                  style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                >
                  {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {!isMaster
                    ? t("security.enable")
                    : action === "change"
                      ? t("security.change")
                      : t("security.disable")}
                </button>
              </div>
            </div>
          </form>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">
            <div className="flex-1 space-y-3 overflow-auto px-5 py-4 text-xs">
              <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                {t("security.sshHostsHint")}
              </p>

              {hostsError && (
                <div
                  className="rounded border px-3 py-2 break-all"
                  style={{
                    borderColor: "var(--danger)",
                    backgroundColor: "rgba(239,68,68,0.1)",
                    color: "var(--danger)",
                  }}
                >
                  {hostsError}
                </div>
              )}

              {hostsLoading ? (
                <div
                  className="flex items-center justify-center gap-2 py-8"
                  style={{ color: "var(--text-muted)" }}
                >
                  <Loader2 className="h-4 w-4 animate-spin" />
                </div>
              ) : hosts.length === 0 ? (
                <div
                  className="rounded border py-10 text-center"
                  style={{ borderColor: "var(--border-subtle)", color: "var(--text-muted)" }}
                >
                  {t("security.sshHostsEmpty")}
                </div>
              ) : (
                <div className="space-y-1.5">
                  {hosts.map((h) => (
                    <div
                      key={h.endpoint}
                      className="flex items-center justify-between gap-2 rounded border px-3 py-2"
                      style={{
                        borderColor: "var(--border-subtle)",
                        backgroundColor: "var(--bg-canvas)",
                      }}
                    >
                      <div className="min-w-0 flex-1 select-text">
                        <div className="font-mono text-xs font-medium" style={{ color: "var(--text-primary)" }}>
                          {h.endpoint}
                        </div>
                        <div
                          className="truncate font-mono text-[10px]"
                          style={{ color: "var(--text-muted)" }}
                          title={h.fingerprint}
                        >
                          {h.fingerprint}
                        </div>
                      </div>
                      <button
                        type="button"
                        title={t("security.copyFingerprint")}
                        onClick={() => {
                          void copyTextSafe(h.fingerprint).then((ok) => {
                            if (ok) pushToast("success", t("security.fingerprintCopied"));
                          });
                        }}
                        className="dbcat-icon-btn rounded p-1.5"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <Copy className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        title={t("security.sshRemoveHost")}
                        onClick={() => void handleRemoveHost(h.endpoint)}
                        className="dbcat-icon-btn rounded p-1.5 text-rose-400"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div
              className="flex items-center justify-between gap-2 border-t px-5 py-3"
              style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
            >
              <button
                type="button"
                disabled={hosts.length === 0}
                onClick={() => setConfirmClearOpen(true)}
                className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1.5 text-xs text-rose-400 disabled:cursor-default disabled:opacity-40"
                style={{ borderColor: "rgba(244,63,94,0.4)" }}
              >
                <Trash2 className="h-3.5 w-3.5" />
                {t("security.sshClearAll")}
              </button>
              <button
                type="button"
                onClick={handleClose}
                className="cursor-pointer rounded border px-3 py-1.5 text-xs"
                style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
              >
                {t("dialog.cancel")}
              </button>
            </div>
          </div>
        )}
      </div>

      {confirmClearOpen && (
        <ActionDialog
          title={t("security.sshClearConfirmTitle")}
          description={t("security.sshClearConfirmDesc", { count: hosts.length })}
          danger
          onCancel={() => setConfirmClearOpen(false)}
          onConfirm={() => void handleClearAllHosts()}
        />
      )}
    </div>
  );
}
