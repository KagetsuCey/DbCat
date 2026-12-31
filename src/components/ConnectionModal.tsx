import { useEffect, useState } from "react";
import { CheckCircle2, Eye, EyeOff, Loader2, ShieldAlert, X, XCircle } from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type TlsMode,
  formatIpcError,
  parseConnectionOptions,
  saveConnection,
  testConnection,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

const COLOR_SWATCHES = ["#22c55e", "#38bdf8", "#f59e0b", "#ef4444", "#a855f7"];

export function ConnectionModal() {
  const { t } = useI18n();
  const modal = useWorkbenchStore((s) => s.connectionModal);
  const closeModal = useWorkbenchStore((s) => s.closeConnectionModal);
  const refreshConnections = useWorkbenchStore((s) => s.refreshConnections);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);

  const editing = modal.editing;

  const [name, setName] = useState("");
  const [dbType, setDbType] = useState<"mysql" | "mariadb">("mysql");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("3306");
  const [username, setUsername] = useState("root");
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);
  const [showPassword, setShowPassword] = useState(false);
  const [database, setDatabase] = useState("");
  const [tlsMode, setTlsMode] = useState<TlsMode>("disabled");
  const [acceptInvalidCerts, setAcceptInvalidCerts] = useState(false);
  const [timeoutSecs, setTimeoutSecs] = useState("10");
  const [colorTag, setColorTag] = useState("#22c55e");
  const [readOnly, setReadOnly] = useState(false);

  const [isTesting, setIsTesting] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [testMessage, setTestMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  useEffect(() => {
    if (!modal.open) return;
    if (editing) {
      const opts = parseConnectionOptions(editing.options_json);
      setName(editing.name);
      setDbType(editing.db_type === "mariadb" ? "mariadb" : "mysql");
      setHost(editing.host);
      setPort(String(editing.port));
      setUsername(editing.username);
      setPassword("");
      setClearPassword(false);
      setDatabase(editing.database_name ?? "");
      setTlsMode(opts.tls_mode);
      setAcceptInvalidCerts(opts.accept_invalid_certs);
      setTimeoutSecs(String(opts.connect_timeout_secs));
      setColorTag(editing.color_tag ?? "#22c55e");
      setReadOnly(editing.read_only);
    } else {
      setName("");
      setDbType("mysql");
      setHost("127.0.0.1");
      setPort("3306");
      setUsername("root");
      setPassword("");
      setClearPassword(false);
      setDatabase("");
      setTlsMode("disabled");
      setAcceptInvalidCerts(false);
      setTimeoutSecs("10");
      setColorTag("#22c55e");
      setReadOnly(false);
    }
    setShowPassword(false);
    setTestMessage(null);
    setFormError(null);
  }, [modal.open, editing]);

  useEffect(() => {
    if (!modal.open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeModal();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [modal.open, closeModal]);

  if (!modal.open) return null;

  const parsePort = () => Math.max(0, Math.min(65535, Number.parseInt(port, 10) || 0));
  const parseTimeout = () => Math.max(2, Math.min(120, Number.parseInt(timeoutSecs, 10) || 10));

  const resolvedPasswordPayload = (): string | null => {
    if (clearPassword) return "";
    if (password.length > 0) return password;
    return editing ? null : "";
  };

  const handleTest = async () => {
    setFormError(null);
    setTestMessage(null);
    setIsTesting(true);
    try {
      const res = await testConnection({
        id: editing?.id ?? null,
        db_type: dbType,
        host: host.trim(),
        port: parsePort(),
        username: username.trim(),
        password: resolvedPasswordPayload(),
        database_name: database.trim() || null,
        read_only: readOnly,
        tls_mode: tlsMode,
        accept_invalid_certs: acceptInvalidCerts,
        connect_timeout_secs: parseTimeout(),
      });
      setTestMessage({
        ok: true,
        text: t("connModal.testSuccess", { version: res.server_version, ms: res.latency_ms }),
      });
    } catch (err) {
      setTestMessage({ ok: false, text: formatIpcError(err) });
    } finally {
      setIsTesting(false);
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setFormError(null);
    setIsSaving(true);
    try {
      const saved = await saveConnection({
        id: editing?.id ?? null,
        group_id: editing?.group_id ?? null,
        name: name.trim(),
        db_type: dbType,
        host: host.trim(),
        port: parsePort(),
        username: username.trim(),
        password: resolvedPasswordPayload(),
        database_name: database.trim() || null,
        color_tag: colorTag,
        read_only: readOnly,
        tls_mode: tlsMode,
        accept_invalid_certs: acceptInvalidCerts,
        connect_timeout_secs: parseTimeout(),
      });
      await refreshConnections();
      addLogKey("info", "logs.connectionSaved", { name: saved.name });
      closeModal();
    } catch (err) {
      setFormError(formatIpcError(err));
    } finally {
      setIsSaving(false);
    }
  };

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-[1px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) closeModal();
      }}
    >
      <form
        onSubmit={(e) => {
          void handleSave(e);
        }}
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border shadow-2xl"
        style={{
          backgroundColor: "var(--bg-surface)",
          borderColor: "var(--border-strong)",
        }}
      >
        {/* Header */}
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <h2 className="text-[15px] font-semibold">
            {editing ? t("connModal.editTitle") : t("connModal.newTitle")}
          </h2>
          <button
            type="button"
            onClick={closeModal}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4 text-[13px] select-text">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label className="sm:col-span-2">
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.name")}
              </span>
              <input
                type="text"
                required
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={t("connModal.namePlaceholder")}
                className="w-full rounded border px-3 py-1.5 outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.dbType")}
              </span>
              <select
                value={dbType}
                onChange={(e) => setDbType(e.target.value === "mariadb" ? "mariadb" : "mysql")}
                className="w-full rounded border px-2.5 py-1.5 outline-none focus:border-sky-400"
                style={inputStyle}
              >
                <option value="mysql">MySQL</option>
                <option value="mariadb">MariaDB</option>
              </select>
            </label>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
            <label className="sm:col-span-3">
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.host")}
              </span>
              <input
                type="text"
                required
                value={host}
                onChange={(e) => setHost(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.port")}
              </span>
              <input
                type="number"
                min={1}
                max={65535}
                required
                value={port}
                onChange={(e) => setPort(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.username")}
              </span>
              <input
                type="text"
                required
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

            <div>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.password")}
              </span>
              <div className="relative">
                <input
                  type={showPassword ? "text" : "password"}
                  value={password}
                  disabled={clearPassword}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={editing?.has_password ? t("connModal.passwordKeepHint") : ""}
                  className="w-full rounded border py-1.5 pr-9 pl-3 font-mono text-xs outline-none focus:border-sky-400 disabled:opacity-50"
                  style={inputStyle}
                />
                <button
                  type="button"
                  onClick={() => setShowPassword((v) => !v)}
                  className="absolute top-1/2 right-2 -translate-y-1/2 cursor-pointer opacity-70 hover:opacity-100"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {showPassword ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                </button>
              </div>
              {editing?.has_password && (
                <label className="mt-1.5 flex cursor-pointer items-center gap-1.5 text-xs">
                  <input
                    type="checkbox"
                    checked={clearPassword}
                    onChange={(e) => {
                      setClearPassword(e.target.checked);
                      if (e.target.checked) setPassword("");
                    }}
                  />
                  <span style={{ color: "var(--text-muted)" }}>{t("connModal.clearPassword")}</span>
                </label>
              )}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.database")}
              </span>
              <input
                type="text"
                value={database}
                onChange={(e) => setDatabase(e.target.value)}
                placeholder={t("connModal.databasePlaceholder")}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>

            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.tlsMode")}
              </span>
              <select
                value={tlsMode}
                onChange={(e) => setTlsMode(e.target.value as TlsMode)}
                className="w-full rounded border px-2.5 py-1.5 outline-none focus:border-sky-400"
                style={inputStyle}
              >
                <option value="disabled">{t("connModal.tlsDisabled")}</option>
                <option value="preferred">{t("connModal.tlsPreferred")}</option>
                <option value="required">{t("connModal.tlsRequired")}</option>
              </select>
            </label>

            <label>
              <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.timeout")}
              </span>
              <input
                type="number"
                min={2}
                max={120}
                value={timeoutSecs}
                onChange={(e) => setTimeoutSecs(e.target.value)}
                className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                style={inputStyle}
              />
            </label>
          </div>

          {tlsMode !== "disabled" && (
            <label className="flex cursor-pointer items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={acceptInvalidCerts}
                onChange={(e) => setAcceptInvalidCerts(e.target.checked)}
              />
              <span style={{ color: "var(--text-secondary)" }}>
                {t("connModal.acceptInvalidCerts")}
              </span>
            </label>
          )}

          <div className="flex flex-wrap items-center justify-between gap-4 pt-1">
            <div>
              <span className="mb-1.5 block text-xs" style={{ color: "var(--text-secondary)" }}>
                {t("connModal.colorTag")}
              </span>
              <div className="flex items-center gap-2">
                {COLOR_SWATCHES.map((color) => (
                  <button
                    key={color}
                    type="button"
                    onClick={() => setColorTag(color)}
                    className="h-5 w-5 cursor-pointer rounded-full transition-transform hover:scale-110"
                    style={{
                      backgroundColor: color,
                      outline: colorTag === color ? "2px solid var(--text-primary)" : "none",
                      outlineOffset: "2px",
                    }}
                  />
                ))}
              </div>
            </div>

            <label className="flex cursor-pointer items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={readOnly}
                onChange={(e) => setReadOnly(e.target.checked)}
              />
              <ShieldAlert className="h-4 w-4" style={{ color: "var(--warning)" }} />
              <span style={{ color: "var(--text-secondary)" }}>{t("connModal.readOnly")}</span>
            </label>
          </div>

          {testMessage && (
            <div
              className="flex items-start gap-2 rounded border px-3 py-2 text-xs"
              style={{
                borderColor: testMessage.ok ? "var(--success)" : "var(--danger)",
                backgroundColor: testMessage.ok
                  ? "rgba(34, 197, 94, 0.1)"
                  : "rgba(239, 68, 68, 0.1)",
                color: testMessage.ok ? "var(--success)" : "var(--danger)",
              }}
            >
              {testMessage.ok ? (
                <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />
              ) : (
                <XCircle className="mt-0.5 h-4 w-4 shrink-0" />
              )}
              <span className="break-all">{testMessage.text}</span>
            </div>
          )}

          {formError && (
            <div
              className="rounded border px-3 py-2 text-xs break-all"
              style={{
                borderColor: "var(--danger)",
                backgroundColor: "rgba(239, 68, 68, 0.1)",
                color: "var(--danger)",
              }}
            >
              {formError}
            </div>
          )}
        </div>

        {/* Footer */}
        <div
          className="flex items-center justify-between border-t px-5 py-3"
          style={{
            borderColor: "var(--border-subtle)",
            backgroundColor: "var(--bg-elevated)",
          }}
        >
          <button
            type="button"
            disabled={isTesting || isSaving}
            onClick={() => {
              void handleTest();
            }}
            className="flex cursor-pointer items-center gap-1.5 rounded border px-3 py-1.5 text-[13px] font-medium disabled:opacity-50"
            style={{
              borderColor: "var(--border-strong)",
              backgroundColor: "var(--bg-surface)",
              color: "var(--text-primary)",
            }}
          >
            {isTesting && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {isTesting ? t("connModal.testing") : t("connModal.test")}
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={closeModal}
              className="cursor-pointer rounded border px-3 py-1.5 text-[13px]"
              style={{
                borderColor: "var(--border-subtle)",
                color: "var(--text-secondary)",
              }}
            >
              {t("connModal.cancel")}
            </button>
            <button
              type="submit"
              disabled={isSaving}
              className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-[13px] font-medium disabled:opacity-50"
              style={{
                backgroundColor: "var(--accent)",
                color: "#0b1220",
              }}
            >
              {isSaving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {isSaving ? t("connModal.saving") : t("connModal.save")}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
}
