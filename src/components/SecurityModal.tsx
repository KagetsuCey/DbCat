import { useEffect, useState } from "react";
import { CheckCircle2, Loader2, Shield, X } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  changeMasterPassword,
  disableMasterPassword,
  enableMasterPassword,
  formatIpcError,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function SecurityModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.securityModalOpen);
  const close = useWorkbenchStore((s) => s.closeSecurityModal);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);
  const refreshVaultStatus = useWorkbenchStore((s) => s.refreshVaultStatus);
  const openWorkspaceBundleModal = useWorkbenchStore((s) => s.openWorkspaceBundleModal);

  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [action, setAction] = useState<"change" | "disable">("change");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const isMaster = vaultStatus?.mode === "master_password";

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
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
  }, [open, close]);

  if (!open) return null;

  const reset = () => {
    setCurrentPassword("");
    setNewPassword("");
    setConfirmPassword("");
    setError(null);
    setSaved(false);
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
      <form
        onSubmit={(e) => {
          void handleSubmit(e);
        }}
        className="dbcat-modal w-full max-w-md overflow-hidden rounded-xl border"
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

        <div className="space-y-4 px-5 py-4 text-xs select-text">
          <div
            className="rounded border px-3 py-2 font-medium"
            style={{
              borderColor: "var(--border-subtle)",
              backgroundColor: "var(--bg-elevated)",
              color: isMaster ? "var(--success)" : "var(--text-secondary)",
            }}
          >
            {isMaster ? t("security.modeMaster") : t("security.modePortable")}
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
    </div>
  );
}
