import { useEffect, useState } from "react";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Eye,
  EyeOff,
  FolderOpen,
  Loader2,
  ShieldAlert,
  X,
  XCircle,
} from "lucide-react";
import { DbEngineIcon, DB_ENGINE_LIST } from "@/components/DbEngineIcon";
import { useI18n } from "@/i18n";
import {
  type DbType,
  type ProxyType,
  type SshAuthType,
  type TlsMode,
  formatIpcError,
  isTauriRuntime,
  parseConnectionOptions,
  saveConnection,
  testConnection,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

type ModalTab = "general" | "tls" | "ssh" | "proxy";

const COLOR_SWATCHES = ["#22c55e", "#38bdf8", "#f59e0b", "#ef4444", "#a855f7"];

export function ConnectionModal() {
  const { t } = useI18n();
  const modal = useWorkbenchStore((s) => s.connectionModal);
  const connectionGroups = useWorkbenchStore((s) => s.connectionGroups);
  const closeModal = useWorkbenchStore((s) => s.closeConnectionModal);
  const refreshConnections = useWorkbenchStore((s) => s.refreshConnections);
  const addLogKey = useWorkbenchStore((s) => s.addLogKey);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const editing = modal.editing;
  const [activeTab, setActiveTab] = useState<ModalTab>("general");

  // General
  const [name, setName] = useState("");
  const [dbType, setDbType] = useState<DbType>("mysql");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState("3306");
  const [username, setUsername] = useState("root");
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);
  const [showPassword, setShowPassword] = useState(false);
  const [database, setDatabase] = useState("");
  const [timeoutSecs, setTimeoutSecs] = useState("10");
  const [colorTag, setColorTag] = useState("#22c55e");
  const [groupId, setGroupId] = useState("");
  const [readOnly, setReadOnly] = useState(false);

  // SSL / TLS
  const [tlsMode, setTlsMode] = useState<TlsMode>("disabled");
  const [acceptInvalidCerts, setAcceptInvalidCerts] = useState(false);
  const [caCertPath, setCaCertPath] = useState("");

  // SSH Tunnel
  const [sshEnabled, setSshEnabled] = useState(false);
  const [sshHost, setSshHost] = useState("");
  const [sshPort, setSshPort] = useState("22");
  const [sshUsername, setSshUsername] = useState("");
  const [sshAuthType, setSshAuthType] = useState<SshAuthType>("password");
  const [sshKeyPath, setSshKeyPath] = useState("");
  const [sshSecret, setSshSecret] = useState("");
  const [clearSshSecret, setClearSshSecret] = useState(false);

  // Proxy
  const [proxyEnabled, setProxyEnabled] = useState(false);
  const [proxyType, setProxyType] = useState<ProxyType>("http");
  const [proxyHost, setProxyHost] = useState("");
  const [proxyPort, setProxyPort] = useState("7890");
  const [proxyUsername, setProxyUsername] = useState("");
  const [proxyPassword, setProxyPassword] = useState("");
  const [clearProxyPassword, setClearProxyPassword] = useState(false);
  const [proxyAcceptInvalid, setProxyAcceptInvalid] = useState(false);

  const [isTesting, setIsTesting] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [testMessage, setTestMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  useEffect(() => {
    if (!modal.open) return;
    setActiveTab("general");
    if (editing) {
      const opts = parseConnectionOptions(editing.options_json);
      setName(editing.name);
      const rawType = editing.db_type;
      const mappedType: DbType =
        rawType === "mariadb" ||
        rawType === "postgres" ||
        rawType === "sqlite" ||
        rawType === "redis" ||
        rawType === "clickhouse" ||
        rawType === "mssql" ||
        rawType === "mongodb"
          ? rawType
          : "mysql";
      setDbType(mappedType);
      setHost(editing.host);
      setPort(String(editing.port));
      setUsername(editing.username);
      setPassword("");
      setClearPassword(false);
      setDatabase(editing.database_name ?? "");
      setTimeoutSecs(String(opts.connect_timeout_secs));
      setColorTag(editing.color_tag ?? "#22c55e");
      setGroupId(editing.group_id ?? "");
      setReadOnly(editing.read_only);

      setTlsMode(opts.tls_mode);
      setAcceptInvalidCerts(opts.accept_invalid_certs);
      setCaCertPath(opts.ca_cert_path ?? "");

      setSshEnabled(opts.ssh.enabled);
      setSshHost(opts.ssh.host);
      setSshPort(String(opts.ssh.port));
      setSshUsername(opts.ssh.username);
      setSshAuthType(opts.ssh.auth_type);
      setSshKeyPath(opts.ssh.private_key_path ?? "");
      setSshSecret("");
      setClearSshSecret(false);

      setProxyEnabled(opts.proxy.enabled);
      setProxyType(opts.proxy.proxy_type);
      setProxyHost(opts.proxy.host);
      setProxyPort(String(opts.proxy.port));
      setProxyUsername(opts.proxy.username ?? "");
      setProxyPassword("");
      setClearProxyPassword(false);
      setProxyAcceptInvalid(opts.proxy.accept_invalid_certs);
    } else {
      setName("");
      setDbType("mysql");
      setHost("127.0.0.1");
      setPort("3306");
      setUsername("root");
      setPassword("");
      setClearPassword(false);
      setDatabase("");
      setTimeoutSecs("10");
      setColorTag("#22c55e");
      setGroupId(modal.defaultGroupId ?? "");
      setReadOnly(false);

      setTlsMode("disabled");
      setAcceptInvalidCerts(false);
      setCaCertPath("");

      setSshEnabled(false);
      setSshHost("");
      setSshPort("22");
      setSshUsername("");
      setSshAuthType("password");
      setSshKeyPath("");
      setSshSecret("");
      setClearSshSecret(false);

      setProxyEnabled(false);
      setProxyType("http");
      setProxyHost("");
      setProxyPort("7890");
      setProxyUsername("");
      setProxyPassword("");
      setClearProxyPassword(false);
      setProxyAcceptInvalid(false);
    }
    setShowPassword(false);
    setTestMessage(null);
    setFormError(null);
  }, [modal.open, modal.defaultGroupId, editing]);

  useEffect(() => {
    if (!modal.open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeModal();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [modal.open, closeModal]);

  if (!modal.open) return null;

  const parsePort = (raw: string, fallback = 0) =>
    Math.max(0, Math.min(65535, Number.parseInt(raw, 10) || fallback));
  const parseTimeout = () => Math.max(2, Math.min(120, Number.parseInt(timeoutSecs, 10) || 10));

  const secretPayload = (val: string, clear: boolean): string | null => {
    if (clear) return "";
    if (val.length > 0) return val;
    return editing ? null : "";
  };

  const pickFile = async (
    onSelect: (path: string) => void,
    filters?: { name: string; extensions: string[] }[],
  ) => {
    if (!isTauriRuntime()) return;
    try {
      const selected = await openFileDialog({ multiple: false, directory: false, filters });
      if (typeof selected === "string") onSelect(selected);
    } catch {
      // cancelled or unsupported
    }
  };

  const isSqlite = dbType === "sqlite";
  const isRedis = dbType === "redis";
  const isMongo = dbType === "mongodb";

  const handleDbTypeChange = (next: DbType) => {
    setDbType(next);
    if (next === "sqlite") {
      setActiveTab("general");
      setPort("0");
      setUsername("");
      if (!editing && (host === "127.0.0.1" || host === "localhost")) {
        setHost("");
      }
      setTlsMode("disabled");
      setSshEnabled(false);
      setProxyEnabled(false);
    } else if (next === "mssql") {
      if (["3306", "5432", "6379", "8123", "27017", "0", ""].includes(port)) {
        setPort("1433");
      }
      if (["root", "postgres", "default", "admin", ""].includes(username)) {
        setUsername("sa");
      }
      if (!editing && host === "") setHost("127.0.0.1");
    } else if (next === "mongodb") {
      if (["3306", "5432", "6379", "8123", "1433", "0", ""].includes(port)) {
        setPort("27017");
      }
      if (["root", "postgres", "default", "sa"].includes(username)) {
        setUsername("admin");
      }
      if (!editing && host === "") setHost("127.0.0.1");
    } else if (next === "clickhouse") {
      if (["3306", "5432", "6379", "1433", "27017", "0", ""].includes(port)) {
        setPort("8123");
      }
      if (["root", "postgres", "sa", "admin", ""].includes(username)) {
        setUsername("default");
      }
      if (!editing && host === "") setHost("127.0.0.1");
    } else if (next === "redis") {
      if (["3306", "5432", "8123", "1433", "27017", "0", ""].includes(port)) setPort("6379");
      if (["root", "postgres", "default", "sa", "admin"].includes(username)) setUsername("");
      if (!editing && host === "") setHost("127.0.0.1");
    } else if (next === "postgres") {
      if (["3306", "6379", "8123", "1433", "27017", "0", ""].includes(port)) setPort("5432");
      if (["root", "", "default", "sa", "admin"].includes(username)) setUsername("postgres");
      if (!editing && host === "") setHost("127.0.0.1");
    } else {
      if (["5432", "6379", "8123", "1433", "27017", "0", ""].includes(port)) setPort("3306");
      if (["postgres", "", "default", "sa", "admin"].includes(username)) setUsername("root");
      if (!editing && host === "") setHost("127.0.0.1");
    }
  };

  const pickSaveSqlite = async () => {
    if (!isTauriRuntime()) return;
    try {
      const selected = await saveFileDialog({
        filters: [{ name: "SQLite Database", extensions: ["db", "sqlite", "sqlite3"] }],
        defaultPath: host.trim() || "database.sqlite",
      });
      if (typeof selected === "string") setHost(selected);
    } catch {
      // cancelled
    }
  };

  const buildPayload = () => ({
    id: editing?.id ?? null,
    db_type: dbType,
    host: host.trim(),
    port: isSqlite ? 0 : parsePort(port),
    username: isSqlite ? "" : username.trim(),
    password: isSqlite ? "" : secretPayload(password, clearPassword),
    database_name: isSqlite ? null : database.trim() || null,
    read_only: readOnly,
    tls_mode: isSqlite ? "disabled" : tlsMode,
    accept_invalid_certs: isSqlite ? false : acceptInvalidCerts,
    ca_cert_path: isSqlite ? null : caCertPath.trim() || null,
    connect_timeout_secs: parseTimeout(),
    ssh: isSqlite
      ? {
          enabled: false,
          host: "",
          port: 22,
          username: "",
          auth_type: "password" as SshAuthType,
          private_key_path: null,
        }
      : {
          enabled: sshEnabled,
          host: sshHost.trim(),
          port: parsePort(sshPort, 22),
          username: sshUsername.trim(),
          auth_type: sshAuthType,
          private_key_path: sshKeyPath.trim() || null,
        },
    ssh_secret: isSqlite ? "" : secretPayload(sshSecret, clearSshSecret),
    proxy: isSqlite
      ? {
          enabled: false,
          proxy_type: "http" as ProxyType,
          host: "",
          port: 7890,
          username: null,
          accept_invalid_certs: false,
        }
      : {
          enabled: proxyEnabled,
          proxy_type: proxyType,
          host: proxyHost.trim(),
          port: parsePort(proxyPort, proxyType === "socks5" ? 1080 : 7890),
          username: proxyUsername.trim() || null,
          accept_invalid_certs: proxyAcceptInvalid,
        },
    proxy_password: isSqlite ? "" : secretPayload(proxyPassword, clearProxyPassword),
  });

  const handleTest = async () => {
    setFormError(null);
    setTestMessage(null);
    setIsTesting(true);
    try {
      const res = await testConnection(buildPayload());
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
        ...buildPayload(),
        group_id: groupId ? groupId : null,
        name: name.trim(),
        color_tag: colorTag,
      });
      await refreshConnections();
      addLogKey("info", "logs.connectionSaved", { name: saved.name });
      pushToast("success", t("toast.connSaved", { name: saved.name }));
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
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) closeModal();
      }}
    >
      <form
        onSubmit={(e) => {
          void handleSave(e);
        }}
        className="dbcat-modal flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        {/* Header */}
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2.5">
            <DbEngineIcon dbType={dbType} size={20} />
            <h2 className="text-[15px] font-semibold">
              {editing ? t("connModal.editTitle") : t("connModal.newTitle")}
            </h2>
          </div>
          <button
            type="button"
            onClick={closeModal}
            className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded-md"
            style={{ color: "var(--text-secondary)" }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Section Tabs */}
        {!isSqlite && (
          <div
            className="flex shrink-0 items-center gap-1 border-b px-4 py-1.5 text-xs"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
          >
            {(
              [
                ["general", t("connModal.tabGeneral")],
                ["tls", t("connModal.tabTls")],
                ["ssh", `${t("connModal.tabSsh")}${sshEnabled ? " ●" : ""}`],
                ["proxy", `${t("connModal.tabProxy")}${proxyEnabled ? " ●" : ""}`],
              ] as [ModalTab, string][]
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                onClick={() => setActiveTab(key)}
                className="cursor-pointer rounded px-3 py-1 font-medium"
                style={{
                  backgroundColor: activeTab === key ? "var(--bg-surface)" : "transparent",
                  color: activeTab === key ? "var(--text-primary)" : "var(--text-secondary)",
                }}
              >
                {label}
              </button>
            ))}
          </div>
        )}

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4 text-[13px] select-text">
          {activeTab === "general" && (
            <>
              <div>
                <span className="mb-1.5 block text-xs" style={{ color: "var(--text-secondary)" }}>
                  {t("connModal.dbType")}
                </span>
                <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-4">
                  {DB_ENGINE_LIST.map((eng) => {
                    const active = dbType === eng.id;
                    return (
                      <button
                        key={eng.id}
                        type="button"
                        onClick={() => handleDbTypeChange(eng.id)}
                        className="dbcat-row-hover flex cursor-pointer flex-col items-center justify-center gap-1 rounded-lg border px-1.5 py-2 text-[11px] font-medium transition-colors"
                        style={{
                          backgroundColor: active ? "var(--accent-soft)" : "var(--bg-canvas)",
                          borderColor: active ? "var(--accent)" : "var(--border-subtle)",
                          color: active ? "var(--text-primary)" : "var(--text-secondary)",
                        }}
                      >
                        <DbEngineIcon dbType={eng.id} size={18} />
                        <span className="truncate">{eng.label}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <label className="block sm:col-span-2">
                  <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                    {t("connModal.name")}
                  </span>
                  <input
                    type="text"
                    required
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder={t("connModal.namePlaceholder")}
                    className="w-full rounded border px-3 py-1.5 outline-none focus:border-[var(--accent)]"
                    style={inputStyle}
                  />
                </label>

                <label className="block">
                  <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                    {t("connModal.groupLabel")}
                  </span>
                  <select
                    value={groupId}
                    onChange={(e) => setGroupId(e.target.value)}
                    className="w-full rounded border px-2.5 py-1.5 text-xs outline-none focus:border-[var(--accent)]"
                    style={inputStyle}
                  >
                    <option value="">{t("connModal.ungrouped")}</option>
                    {connectionGroups.map((g) => (
                      <option key={g.id} value={g.id}>
                        {g.name}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              {isSqlite ? (
                <div className="space-y-2">
                  <span className="block text-xs" style={{ color: "var(--text-secondary)" }}>
                    {t("connModal.sqliteFile")}
                  </span>
                  <div className="flex items-center gap-2">
                    <input
                      type="text"
                      required
                      value={host}
                      onChange={(e) => setHost(e.target.value)}
                      placeholder={t("connModal.sqliteFilePlaceholder")}
                      className="min-w-0 flex-1 rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                      style={inputStyle}
                    />
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        void pickFile(setHost, [
                          { name: "SQLite Database", extensions: ["db", "sqlite", "sqlite3"] },
                        ]);
                      }}
                      className="flex cursor-pointer items-center gap-1.5 rounded border px-2.5 py-1 text-xs hover:bg-sky-500/10"
                      style={{ borderColor: "var(--border-strong)", color: "var(--text-primary)" }}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t("connModal.sqliteOpen")}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        void pickSaveSqlite();
                      }}
                      className="flex cursor-pointer items-center gap-1.5 rounded border px-2.5 py-1 text-xs hover:bg-sky-500/10"
                      style={{ borderColor: "var(--border-strong)", color: "var(--text-primary)" }}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t("connModal.sqliteCreate")}
                    </button>
                  </div>
                  <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {t("connModal.sqliteHint")}
                  </p>
                </div>
              ) : (
                <>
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
                        required={!isRedis && !isMongo}
                        value={username}
                        onChange={(e) => setUsername(e.target.value)}
                        placeholder={
                          isRedis || isMongo ? t("connModal.redisUserPlaceholder") : undefined
                        }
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
                          <span style={{ color: "var(--text-muted)" }}>
                            {t("connModal.clearPassword")}
                          </span>
                        </label>
                      )}
                    </div>
                  </div>

                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.database")}
                      </span>
                      <input
                        type="text"
                        value={database}
                        onChange={(e) => setDatabase(e.target.value)}
                        placeholder={
                          dbType === "postgres"
                            ? t("connModal.defaultDbPgPlaceholder")
                            : dbType === "clickhouse"
                              ? "default"
                              : dbType === "mssql"
                                ? "master"
                                : dbType === "mongodb"
                                  ? "admin"
                                  : isRedis
                                    ? t("connModal.redisDbPlaceholder")
                                    : t("connModal.databasePlaceholder")
                        }
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none focus:border-sky-400"
                        style={inputStyle}
                      />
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
                </>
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
            </>
          )}

          {activeTab === "tls" && (
            <div className="space-y-4">
              <label className="block">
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

              {tlsMode !== "disabled" && (
                <>
                  <div>
                    <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                      {t("connModal.caCert")}
                    </span>
                    <div className="flex gap-2">
                      <input
                        type="text"
                        value={caCertPath}
                        onChange={(e) => setCaCertPath(e.target.value)}
                        className="min-w-0 flex-1 rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                      <button
                        type="button"
                        onClick={() => {
                          void pickFile(setCaCertPath, [
                            { name: "Certificates", extensions: ["pem", "crt", "cer"] },
                          ]);
                        }}
                        className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                        style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
                      >
                        <FolderOpen className="h-3.5 w-3.5" />
                        {t("connModal.browse")}
                      </button>
                      {caCertPath && (
                        <button
                          type="button"
                          onClick={() => setCaCertPath("")}
                          className="cursor-pointer rounded border px-2 py-1 text-xs"
                          style={{ borderColor: "var(--border-subtle)" }}
                        >
                          {t("connModal.clear")}
                        </button>
                      )}
                    </div>
                  </div>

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
                </>
              )}
            </div>
          )}

          {activeTab === "ssh" && (
            <div className="space-y-3">
              <label className="flex cursor-pointer items-center gap-2 text-xs font-medium">
                <input
                  type="checkbox"
                  checked={sshEnabled}
                  onChange={(e) => setSshEnabled(e.target.checked)}
                />
                <span>{t("connModal.sshEnable")}</span>
              </label>

              {sshEnabled && (
                <>
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
                    <label className="sm:col-span-3">
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.sshHost")}
                      </span>
                      <input
                        type="text"
                        value={sshHost}
                        onChange={(e) => setSshHost(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.sshPort")}
                      </span>
                      <input
                        type="number"
                        min={1}
                        max={65535}
                        value={sshPort}
                        onChange={(e) => setSshPort(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>
                  </div>

                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.sshUser")}
                      </span>
                      <input
                        type="text"
                        value={sshUsername}
                        onChange={(e) => setSshUsername(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.sshAuthType")}
                      </span>
                      <select
                        value={sshAuthType}
                        onChange={(e) => setSshAuthType(e.target.value as SshAuthType)}
                        className="w-full rounded border px-2.5 py-1.5 text-xs outline-none"
                        style={inputStyle}
                      >
                        <option value="password">{t("connModal.sshAuthPassword")}</option>
                        <option value="private_key">{t("connModal.sshAuthKey")}</option>
                      </select>
                    </label>
                  </div>

                  {sshAuthType === "private_key" && (
                    <div>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.sshKeyPath")}
                      </span>
                      <div className="flex gap-2">
                        <input
                          type="text"
                          value={sshKeyPath}
                          onChange={(e) => setSshKeyPath(e.target.value)}
                          className="min-w-0 flex-1 rounded border px-3 py-1.5 font-mono text-xs outline-none"
                          style={inputStyle}
                        />
                        <button
                          type="button"
                          onClick={() => {
                            void pickFile(setSshKeyPath);
                          }}
                          className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                          style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
                        >
                          <FolderOpen className="h-3.5 w-3.5" />
                          {t("connModal.browse")}
                        </button>
                      </div>
                    </div>
                  )}

                  <div>
                    <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                      {sshAuthType === "private_key"
                        ? t("connModal.sshPassphrase")
                        : t("connModal.sshPassword")}
                    </span>
                    <input
                      type="password"
                      disabled={clearSshSecret}
                      value={sshSecret}
                      onChange={(e) => setSshSecret(e.target.value)}
                      placeholder={editing?.has_ssh_secret ? t("connModal.sshKeepHint") : ""}
                      className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none disabled:opacity-50"
                      style={inputStyle}
                    />
                    {editing?.has_ssh_secret && (
                      <label className="mt-1.5 flex cursor-pointer items-center gap-1.5 text-xs">
                        <input
                          type="checkbox"
                          checked={clearSshSecret}
                          onChange={(e) => {
                            setClearSshSecret(e.target.checked);
                            if (e.target.checked) setSshSecret("");
                          }}
                        />
                        <span style={{ color: "var(--text-muted)" }}>
                          {t("connModal.clearPassword")}
                        </span>
                      </label>
                    )}
                  </div>
                </>
              )}
            </div>
          )}

          {activeTab === "proxy" && (
            <div className="space-y-3">
              <label className="flex cursor-pointer items-center gap-2 text-xs font-medium">
                <input
                  type="checkbox"
                  checked={proxyEnabled}
                  onChange={(e) => setProxyEnabled(e.target.checked)}
                />
                <span>{t("connModal.proxyEnable")}</span>
              </label>

              {proxyEnabled && (
                <>
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyType")}
                      </span>
                      <select
                        value={proxyType}
                        onChange={(e) => {
                          const next = e.target.value as ProxyType;
                          setProxyType(next);
                          if (proxyPort === "7890" && next === "socks5") setProxyPort("1080");
                          if (proxyPort === "1080" && next !== "socks5") setProxyPort("7890");
                        }}
                        className="w-full rounded border px-2 py-1.5 text-xs uppercase outline-none"
                        style={inputStyle}
                      >
                        <option value="http">HTTP</option>
                        <option value="https">HTTPS</option>
                        <option value="socks5">SOCKS5</option>
                      </select>
                    </label>

                    <label className="sm:col-span-2">
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyHost")}
                      </span>
                      <input
                        type="text"
                        value={proxyHost}
                        placeholder="127.0.0.1"
                        onChange={(e) => setProxyHost(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>

                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyPort")}
                      </span>
                      <input
                        type="number"
                        min={1}
                        max={65535}
                        value={proxyPort}
                        onChange={(e) => setProxyPort(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>
                  </div>

                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <label>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyUser")}
                      </span>
                      <input
                        type="text"
                        value={proxyUsername}
                        onChange={(e) => setProxyUsername(e.target.value)}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                    </label>

                    <div>
                      <span className="mb-1 block text-xs" style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyPassword")}
                      </span>
                      <input
                        type="password"
                        disabled={clearProxyPassword}
                        value={proxyPassword}
                        onChange={(e) => setProxyPassword(e.target.value)}
                        placeholder={editing?.has_proxy_password ? t("connModal.proxyKeepHint") : ""}
                        className="w-full rounded border px-3 py-1.5 font-mono text-xs outline-none disabled:opacity-50"
                        style={inputStyle}
                      />
                      {editing?.has_proxy_password && (
                        <label className="mt-1.5 flex cursor-pointer items-center gap-1.5 text-xs">
                          <input
                            type="checkbox"
                            checked={clearProxyPassword}
                            onChange={(e) => {
                              setClearProxyPassword(e.target.checked);
                              if (e.target.checked) setProxyPassword("");
                            }}
                          />
                          <span style={{ color: "var(--text-muted)" }}>
                            {t("connModal.clearPassword")}
                          </span>
                        </label>
                      )}
                    </div>
                  </div>

                  {proxyType === "https" && (
                    <label className="flex cursor-pointer items-center gap-2 text-xs">
                      <input
                        type="checkbox"
                        checked={proxyAcceptInvalid}
                        onChange={(e) => setProxyAcceptInvalid(e.target.checked)}
                      />
                      <span style={{ color: "var(--text-secondary)" }}>
                        {t("connModal.proxyAcceptInvalid")}
                      </span>
                    </label>
                  )}

                  <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
                    {t("connModal.proxyNote")}
                  </p>
                </>
              )}
            </div>
          )}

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
          style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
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
              style={{ borderColor: "var(--border-subtle)", color: "var(--text-secondary)" }}
            >
              {t("connModal.cancel")}
            </button>
            <button
              type="submit"
              disabled={isSaving}
              className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 text-[13px] font-medium disabled:opacity-50"
              style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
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
