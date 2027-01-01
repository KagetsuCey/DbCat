import { useEffect, useMemo, useState } from "react";
import { KeyRound, Loader2, Lock, Plus, RefreshCw, ShieldAlert, Trash2, Users, X } from "lucide-react";
import { ActionDialog } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import {
  type DbUserGrant,
  type DbUserInfo,
  type UserManagementAction,
  applyUserManagement,
  formatIpcError,
  listDbUserGrants,
  listDbUsers,
  previewUserManagementSql,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

const PRIV_OPTIONS: Record<string, string[]> = {
  mysql: ["ALL PRIVILEGES", "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "INDEX", "EXECUTE", "CREATE VIEW", "SHOW VIEW", "TRIGGER"],
  mariadb: ["ALL PRIVILEGES", "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "INDEX", "EXECUTE", "CREATE VIEW", "SHOW VIEW", "TRIGGER"],
  postgres: ["ALL PRIVILEGES", "SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER", "CONNECT", "CREATE", "USAGE", "EXECUTE"],
  mssql: ["SELECT", "INSERT", "UPDATE", "DELETE", "EXECUTE", "ALTER", "CONTROL", "VIEW DEFINITION", "CONNECT SQL", "VIEW SERVER STATE"],
};

export function UsersPrivilegesModal() {
  const { t } = useI18n();
  const connId = useWorkbenchStore((s) => s.usersModalConnectionId);
  const close = useWorkbenchStore((s) => s.closeUsersModal);
  const connections = useWorkbenchStore((s) => s.connections);
  const pushToast = useWorkbenchStore((s) => s.pushToast);

  const conn = connections.find((c) => c.id === connId);
  const dbType = conn?.db_type ?? "mysql";
  const isReadOnly = Boolean(conn?.read_only);
  const privList = PRIV_OPTIONS[dbType] ?? PRIV_OPTIONS.mysql;

  const [users, setUsers] = useState<DbUserInfo[]>([]);
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<DbUserInfo | null>(null);
  const [grants, setGrants] = useState<DbUserGrant[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [previewSqls, setPreviewSqls] = useState<string[]>([]);

  // Forms
  const [showCreate, setShowCreate] = useState(false);
  const [newUser, setNewUser] = useState("");
  const [newHost, setNewHost] = useState("%");
  const [newPass, setNewPass] = useState("");
  const [newSuper, setNewSuper] = useState(false);
  const [newCanLogin, setNewCanLogin] = useState(true);
  const [newDefaultDb, setNewDefaultDb] = useState("");

  const [alterPass, setAlterPass] = useState("");
  const [privMode, setPrivMode] = useState<"grant" | "revoke">("grant");
  const [privSelected, setPrivSelected] = useState<string[]>(["SELECT"]);
  const [privDb, setPrivDb] = useState("");
  const [privSchema, setPrivSchema] = useState("");
  const [privTable, setPrivTable] = useState("");
  const [withGrantOpt, setWithGrantOpt] = useState(false);
  const [dropDialogOpen, setDropDialogOpen] = useState(false);

  const loadUsers = async () => {
    if (!connId) return;
    setLoading(true);
    setError(null);
    try {
      const list = await listDbUsers(connId);
      setUsers(list);
      if (list.length > 0 && !selected) {
        setSelected(list[0]);
      }
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (!connId) return;
    setUsers([]);
    setSelected(null);
    setGrants([]);
    setPreviewSqls([]);
    setShowCreate(false);
    setNewUser("");
    setNewPass("");
    setAlterPass("");
    setError(null);
    void loadUsers();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connId]);

  useEffect(() => {
    if (!connId || !selected) {
      setGrants([]);
      return;
    }
    let cancelled = false;
    void listDbUserGrants(connId, selected.name, selected.host, privDb || null)
      .then((list) => {
        if (!cancelled) setGrants(list);
      })
      .catch((err) => {
        if (!cancelled) setError(formatIpcError(err));
      });
    return () => {
      cancelled = true;
    };
  }, [connId, selected, privDb]);

  useEffect(() => {
    if (!connId) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [connId, close]);

  const filteredUsers = useMemo(() => {
    const q = search.trim().toLowerCase();
    return users.filter(
      (u) => !q || u.name.toLowerCase().includes(q) || (u.host ?? "").toLowerCase().includes(q),
    );
  }, [users, search]);

  if (!connId) return null;

  const runPreview = async (action: UserManagementAction) => {
    setError(null);
    try {
      const sqls = await previewUserManagementSql(connId, action);
      setPreviewSqls(sqls);
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  const runApply = async (action: UserManagementAction, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      const sqls = await applyUserManagement(connId, action);
      setPreviewSqls(sqls);
      pushToast("success", t("users.appliedToast"));
      after?.();
      await loadUsers();
      if (selected) {
        const g = await listDbUserGrants(connId, selected.name, selected.host, privDb || null);
        setGrants(g);
      }
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setBusy(false);
    }
  };

  const buildPrivAction = (): UserManagementAction | null => {
    if (!selected) return null;
    return {
      kind: "change_privileges",
      username: selected.name,
      host: selected.host,
      mode: privMode,
      privileges: privSelected,
      database: privDb || null,
      schema: privSchema || null,
      table: privTable || null,
      with_grant_option: withGrantOpt,
    };
  };

  const buildCreateAction = (): UserManagementAction => ({
    kind: "create_user",
    username: newUser.trim(),
    host: dbType === "mysql" || dbType === "mariadb" ? newHost.trim() || "%" : null,
    password: newPass || null,
    is_superuser: newSuper,
    can_login: newCanLogin,
    default_database: newDefaultDb.trim() || null,
  });

  const inputStyle = {
    backgroundColor: "var(--bg-canvas)",
    borderColor: "var(--border-strong)",
    color: "var(--text-primary)",
  };

  return (
    <div
      className="dbcat-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex h-[84vh] w-full max-w-5xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div className="flex shrink-0 items-center justify-between border-b px-5 py-3" style={{ borderColor: "var(--border-subtle)" }}>
          <div className="flex items-center gap-2">
            <Users className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">
              {t("users.title")} {conn ? `· ${conn.name}` : ""}
            </h2>
            {isReadOnly && (
              <span className="inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px]" style={{ backgroundColor: "rgba(245,158,11,0.16)", color: "var(--warning)" }}>
                <Lock className="h-3 w-3" />
                {t("users.readOnlyBadge")}
              </span>
            )}
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void loadUsers()}
              className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded"
              style={{ color: "var(--text-secondary)" }}
            >
              <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            </button>
            <button
              type="button"
              onClick={close}
              className="dbcat-icon-btn flex h-7 w-7 cursor-pointer items-center justify-center rounded"
              style={{ color: "var(--text-secondary)" }}
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left user list */}
          <aside className="flex w-64 shrink-0 flex-col border-r" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
            <div className="flex items-center gap-1.5 border-b p-2" style={{ borderColor: "var(--border-subtle)" }}>
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t("users.searchPlaceholder")}
                className="min-w-0 flex-1 rounded border px-2 py-1 text-xs outline-none"
                style={inputStyle}
              />
              {!isReadOnly && (
                <button
                  type="button"
                  onClick={() => setShowCreate((v) => !v)}
                  title={t("users.newUser")}
                  className="flex h-7 w-7 cursor-pointer items-center justify-center rounded"
                  style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-1.5 space-y-1">
              {filteredUsers.map((u) => {
                const key = `${u.name}@${u.host ?? ""}`;
                const active = selected?.name === u.name && selected?.host === u.host;
                return (
                  <button
                    key={key}
                    type="button"
                    onClick={() => {
                      setSelected(u);
                      setShowCreate(false);
                      setPreviewSqls([]);
                    }}
                    className="dbcat-row-hover flex w-full cursor-pointer flex-col items-start rounded border px-2.5 py-1.5 text-left text-xs"
                    style={{
                      borderColor: active ? "var(--accent)" : "transparent",
                      backgroundColor: active ? "var(--accent-soft)" : "transparent",
                    }}
                  >
                    <span className="w-full truncate font-mono font-medium" style={{ color: "var(--text-primary)" }}>
                      {u.host ? `${u.name}@${u.host}` : u.name}
                    </span>
                    <div className="mt-0.5 flex flex-wrap gap-1 text-[9px]">
                      {u.is_superuser && (
                        <span className="rounded px-1 font-bold" style={{ backgroundColor: "rgba(239,68,68,0.16)", color: "var(--danger)" }}>
                          SUPER
                        </span>
                      )}
                      {u.is_locked && (
                        <span className="rounded px-1" style={{ backgroundColor: "var(--bg-canvas)", color: "var(--text-muted)" }}>
                          LOCKED
                        </span>
                      )}
                    </div>
                  </button>
                );
              })}
            </div>
          </aside>

          {/* Right detail pane */}
          <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4 space-y-4 text-xs">
            {error && (
              <div className="flex items-start gap-2 rounded border px-3 py-2 break-all" style={{ borderColor: "var(--danger)", backgroundColor: "rgba(239,68,68,0.1)", color: "var(--danger)" }}>
                <ShieldAlert className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>{error}</span>
              </div>
            )}

            {showCreate ? (
              <div className="space-y-3 rounded-lg border p-4" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                <h3 className="text-sm font-semibold">{t("users.newUser")}</h3>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("users.username")}</span>
                    <input type="text" value={newUser} onChange={(e) => setNewUser(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                  </label>
                  {(dbType === "mysql" || dbType === "mariadb") && (
                    <label className="block">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("users.host")}</span>
                      <input type="text" value={newHost} onChange={(e) => setNewHost(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                    </label>
                  )}
                  <label className="block">
                    <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("users.password")}</span>
                    <input type="password" value={newPass} onChange={(e) => setNewPass(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                  </label>
                  {dbType === "mssql" && (
                    <label className="block">
                      <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>{t("users.defaultDb")}</span>
                      <input type="text" value={newDefaultDb} onChange={(e) => setNewDefaultDb(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
                    </label>
                  )}
                </div>
                <div className="flex items-center gap-4">
                  <label className="flex cursor-pointer items-center gap-1.5">
                    <input type="checkbox" checked={newSuper} onChange={(e) => setNewSuper(e.target.checked)} />
                    <span>{t("users.superuser")}</span>
                  </label>
                  {dbType === "postgres" && (
                    <label className="flex cursor-pointer items-center gap-1.5">
                      <input type="checkbox" checked={newCanLogin} onChange={(e) => setNewCanLogin(e.target.checked)} />
                      <span>{t("users.canLogin")}</span>
                    </label>
                  )}
                </div>
                <div className="flex gap-2">
                  <button type="button" onClick={() => void runPreview(buildCreateAction())} className="cursor-pointer rounded border px-3 py-1.5" style={{ borderColor: "var(--border-strong)" }}>
                    {t("users.previewSql")}
                  </button>
                  <button
                    type="button"
                    disabled={busy || isReadOnly}
                    onClick={() =>
                      void runApply(buildCreateAction(), () => {
                        setShowCreate(false);
                        setNewUser("");
                        setNewPass("");
                      })
                    }
                    className="cursor-pointer rounded px-3.5 py-1.5 font-medium disabled:opacity-50"
                    style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                  >
                    {t("users.createBtn")}
                  </button>
                </div>
              </div>
            ) : selected ? (
              <>
                {/* Selected user header */}
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-4 py-2.5" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                  <div className="font-mono text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
                    {selected.host ? `${selected.name}@${selected.host}` : selected.name}
                    {selected.auth_plugin && (
                      <span className="ml-2 text-[11px] font-normal" style={{ color: "var(--text-muted)" }}>
                        ({selected.auth_plugin})
                      </span>
                    )}
                  </div>
                  {!isReadOnly && (
                    <div className="flex items-center gap-2">
                      <input
                        type="password"
                        value={alterPass}
                        onChange={(e) => setAlterPass(e.target.value)}
                        placeholder={t("users.newPassword")}
                        className="w-40 rounded border px-2 py-1 font-mono text-xs outline-none"
                        style={inputStyle}
                      />
                      <button
                        type="button"
                        disabled={busy || !alterPass}
                        onClick={() =>
                          void runApply(
                            {
                              kind: "alter_password",
                              username: selected.name,
                              host: selected.host,
                              password: alterPass,
                            },
                            () => setAlterPass(""),
                          )
                        }
                        className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs disabled:opacity-40"
                        style={{ borderColor: "var(--border-strong)", color: "var(--text-primary)" }}
                      >
                        <KeyRound className="h-3 w-3" />
                        {t("users.changePwdBtn")}
                      </button>
                      <button
                        type="button"
                        onClick={() => setDropDialogOpen(true)}
                        className="flex cursor-pointer items-center gap-1 rounded border px-2.5 py-1 text-xs"
                        style={{ borderColor: "var(--border-subtle)", color: "var(--danger)" }}
                      >
                        <Trash2 className="h-3 w-3" />
                        {t("users.dropBtn")}
                      </button>
                    </div>
                  )}
                </div>

                {/* Grants table */}
                <div className="space-y-1.5">
                  <h3 className="font-semibold" style={{ color: "var(--text-secondary)" }}>
                    {t("users.currentGrants")} ({grants.length})
                  </h3>
                  <div className="max-h-40 overflow-auto rounded border divide-y font-mono text-[11px]" style={{ borderColor: "var(--border-subtle)" }}>
                    {grants.length === 0 ? (
                      <div className="px-3 py-3 text-center font-sans" style={{ color: "var(--text-muted)" }}>
                        {t("users.noGrants")}
                      </div>
                    ) : (
                      grants.map((g, i) => (
                        <div key={i} className="px-3 py-1.5 break-all" style={{ borderColor: "var(--border-subtle)" }}>
                          {g.raw_sql}
                        </div>
                      ))
                    )}
                  </div>
                </div>

                {/* Grant / Revoke builder */}
                <div className="space-y-3 rounded-lg border p-3.5" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}>
                  <div className="flex items-center justify-between">
                    <h3 className="font-semibold" style={{ color: "var(--text-primary)" }}>
                      {t("users.modifyPrivileges")}
                    </h3>
                    <div className="inline-flex overflow-hidden rounded border" style={{ borderColor: "var(--border-subtle)" }}>
                      {(["grant", "revoke"] as const).map((m) => (
                        <button
                          key={m}
                          type="button"
                          onClick={() => setPrivMode(m)}
                          className="cursor-pointer px-2.5 py-0.5 text-[11px] font-medium uppercase"
                          style={{
                            backgroundColor: privMode === m ? "var(--accent)" : "var(--bg-canvas)",
                            color: privMode === m ? "var(--accent-fg)" : "var(--text-secondary)",
                          }}
                        >
                          {m}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                    <input type="text" value={privDb} onChange={(e) => setPrivDb(e.target.value)} placeholder={`${t("tasks.database")} (*)`} className="rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                    {(dbType === "postgres" || dbType === "mssql") && (
                      <input type="text" value={privSchema} onChange={(e) => setPrivSchema(e.target.value)} placeholder={`${t("tasks.schema")} (optional)`} className="rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                    )}
                    <input type="text" value={privTable} onChange={(e) => setPrivTable(e.target.value)} placeholder={`${t("tasks.table")} (*)`} className="rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                  </div>

                  <div className="flex flex-wrap gap-1.5">
                    {privList.map((p) => {
                      const on = privSelected.includes(p);
                      return (
                        <button
                          key={p}
                          type="button"
                          onClick={() =>
                            setPrivSelected((prev) =>
                              on ? prev.filter((x) => x !== p) : [...prev, p],
                            )
                          }
                          className="cursor-pointer rounded border px-2 py-0.5 font-mono text-[10px]"
                          style={{
                            borderColor: on ? "var(--accent)" : "var(--border-subtle)",
                            backgroundColor: on ? "var(--accent-soft)" : "var(--bg-canvas)",
                            color: on ? "var(--accent)" : "var(--text-secondary)",
                          }}
                        >
                          {p}
                        </button>
                      );
                    })}
                  </div>

                  {privMode === "grant" && (
                    <label className="flex cursor-pointer items-center gap-1.5 text-[11px]">
                      <input type="checkbox" checked={withGrantOpt} onChange={(e) => setWithGrantOpt(e.target.checked)} />
                      <span>WITH GRANT OPTION</span>
                    </label>
                  )}

                  <div className="flex gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        const a = buildPrivAction();
                        if (a) void runPreview(a);
                      }}
                      className="cursor-pointer rounded border px-3 py-1.5"
                      style={{ borderColor: "var(--border-strong)" }}
                    >
                      {t("users.previewSql")}
                    </button>
                    <button
                      type="button"
                      disabled={busy || isReadOnly || privSelected.length === 0}
                      onClick={() => {
                        const a = buildPrivAction();
                        if (a) void runApply(a);
                      }}
                      className="flex cursor-pointer items-center gap-1.5 rounded px-3.5 py-1.5 font-medium disabled:opacity-50"
                      style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
                    >
                      {busy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                      {t("users.applyBtn")}
                    </button>
                  </div>
                </div>
              </>
            ) : (
              <div className="flex h-full items-center justify-center" style={{ color: "var(--text-muted)" }}>
                {t("users.selectHint")}
              </div>
            )}

            {previewSqls.length > 0 && (
              <div className="space-y-1">
                <div className="text-[11px] font-semibold" style={{ color: "var(--text-secondary)" }}>
                  {t("users.sqlPreview")}
                </div>
                <pre className="rounded border p-3 font-mono text-[11px] whitespace-pre-wrap select-text" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}>
                  {previewSqls.join("\n")}
                </pre>
              </div>
            )}
          </div>
        </div>
      </div>

      {dropDialogOpen && selected && (
        <ActionDialog
          title={t("users.dropTitle")}
          description={t("users.dropDesc", { name: selected.host ? `${selected.name}@${selected.host}` : selected.name })}
          danger
          confirmMatchText={selected.name}
          onCancel={() => setDropDialogOpen(false)}
          onConfirm={() => {
            setDropDialogOpen(false);
            void runApply(
              { kind: "drop_user", username: selected.name, host: selected.host },
              () => setSelected(null),
            );
          }}
        />
      )}
    </div>
  );
}
