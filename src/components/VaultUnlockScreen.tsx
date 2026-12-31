import { useState } from "react";
import { Loader2, Lock } from "lucide-react";
import { useI18n } from "@/i18n";
import { formatIpcError, unlockVault } from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

export function VaultUnlockScreen() {
  const { t } = useI18n();
  const refreshVaultStatus = useWorkbenchStore((s) => s.refreshVaultStatus);
  const loadUnlockedData = useWorkbenchStore((s) => s.loadUnlockedData);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setBusy(true);
    try {
      await unlockVault(password);
      setPassword("");
      await Promise.all([refreshVaultStatus(), loadUnlockedData()]);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="flex h-screen w-screen items-center justify-center p-4"
      style={{ backgroundColor: "var(--bg-canvas)" }}
    >
      <form
        onSubmit={(e) => {
          void handleSubmit(e);
        }}
        className="w-full max-w-sm space-y-4 rounded-xl border p-6 shadow-2xl"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div className="flex flex-col items-center text-center">
          <div
            className="mb-3 flex h-12 w-12 items-center justify-center rounded-full"
            style={{ backgroundColor: "var(--accent-soft)", color: "var(--accent)" }}
          >
            <Lock className="h-6 w-6" />
          </div>
          <h1 className="text-lg font-semibold">{t("security.unlockTitle")}</h1>
          <p className="mt-1 text-xs" style={{ color: "var(--text-secondary)" }}>
            {t("security.unlockDesc")}
          </p>
        </div>

        <input
          type="password"
          autoFocus
          required
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          className="w-full rounded border px-3 py-2 text-sm outline-none focus:border-sky-400"
          style={{
            backgroundColor: "var(--bg-canvas)",
            borderColor: "var(--border-strong)",
            color: "var(--text-primary)",
          }}
        />

        {error && (
          <div
            className="rounded border px-3 py-2 text-xs"
            style={{
              borderColor: "var(--danger)",
              backgroundColor: "rgba(239,68,68,0.1)",
              color: "var(--danger)",
            }}
          >
            {error}
          </div>
        )}

        <button
          type="submit"
          disabled={busy}
          className="flex w-full cursor-pointer items-center justify-center gap-2 rounded py-2 text-sm font-medium disabled:opacity-50"
          style={{ backgroundColor: "var(--accent)", color: "#0b1220" }}
        >
          {busy && <Loader2 className="h-4 w-4 animate-spin" />}
          {t("security.unlockBtn")}
        </button>
      </form>
    </div>
  );
}
