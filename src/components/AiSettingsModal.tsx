import { useCallback, useEffect, useState } from "react";
import {
  Bot,
  CheckCircle2,
  Loader2,
  Plus,
  Save,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { useI18n } from "@/i18n";
import {
  type AiProfileSummary,
  type AiProviderKind,
  type ProxyType,
  deleteAiProfile,
  formatIpcError,
  listAiProfiles,
  saveAiProfile,
  testAiProfile,
} from "@/lib/ipc";
import { useWorkbenchStore } from "@/store/workbench";

interface Preset {
  label: string;
  provider: AiProviderKind;
  base_url: string;
  model: string;
}

const PRESETS: Preset[] = [
  { label: "OpenAI", provider: "openai_compatible", base_url: "https://api.openai.com/v1", model: "gpt-4.1-mini" },
  { label: "DeepSeek", provider: "openai_compatible", base_url: "https://api.deepseek.com/v1", model: "deepseek-chat" },
  { label: "Ollama (Local)", provider: "ollama", base_url: "http://127.0.0.1:11434", model: "qwen2.5-coder:7b" },
  { label: "Anthropic", provider: "anthropic", base_url: "https://api.anthropic.com", model: "claude-3-7-sonnet-latest" },
  { label: "Gemini", provider: "gemini", base_url: "https://generativelanguage.googleapis.com/v1beta", model: "gemini-2.5-flash" },
];

export function AiSettingsModal() {
  const { t } = useI18n();
  const open = useWorkbenchStore((s) => s.aiSettingsModalOpen);
  const close = useWorkbenchStore((s) => s.closeAiSettingsModal);
  const setAiProfiles = useWorkbenchStore((s) => s.setAiProfiles);

  const [profiles, setProfiles] = useState<AiProfileSummary[]>([]);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("OpenAI");
  const [provider, setProvider] = useState<AiProviderKind>("openai_compatible");
  const [baseUrl, setBaseUrl] = useState("https://api.openai.com/v1");
  const [model, setModel] = useState("gpt-4.1-mini");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [clearApiKey, setClearApiKey] = useState(false);
  const [temperature, setTemperature] = useState("0.2");
  const [maxTokens, setMaxTokens] = useState("2048");
  const [timeoutSecs, setTimeoutSecs] = useState("60");
  const [isDefault, setIsDefault] = useState(true);
  const [acceptInvalid, setAcceptInvalid] = useState(false);

  const [proxyEnabled, setProxyEnabled] = useState(false);
  const [proxyType, setProxyType] = useState<ProxyType>("http");
  const [proxyHost, setProxyHost] = useState("");
  const [proxyPort, setProxyPort] = useState("7890");
  const [proxyUser, setProxyUser] = useState("");
  const [proxyPass, setProxyPass] = useState("");

  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const selectProfile = useCallback((p: AiProfileSummary | null) => {
    setError(null);
    setNotice(null);
    setApiKeyInput("");
    setClearApiKey(false);
    setProxyPass("");
    if (!p) {
      setEditingId(null);
      setName("DeepSeek");
      setProvider("openai_compatible");
      setBaseUrl("https://api.deepseek.com/v1");
      setModel("deepseek-chat");
      setTemperature("0.2");
      setMaxTokens("2048");
      setTimeoutSecs("60");
      setIsDefault(true);
      setAcceptInvalid(false);
      setProxyEnabled(false);
      setProxyType("http");
      setProxyHost("");
      setProxyPort("7890");
      setProxyUser("");
      return;
    }
    setEditingId(p.id);
    setName(p.name);
    setProvider(p.provider);
    setBaseUrl(p.base_url);
    setModel(p.model);
    setTemperature(String(p.temperature));
    setMaxTokens(String(p.max_tokens));
    setTimeoutSecs(String(p.timeout_secs));
    setIsDefault(p.is_default);
    setAcceptInvalid(p.accept_invalid_certs);
    setProxyEnabled(p.proxy.enabled);
    setProxyType(p.proxy.proxy_type);
    setProxyHost(p.proxy.host);
    setProxyPort(String(p.proxy.port));
    setProxyUser(p.proxy.username ?? "");
  }, []);

  const loadProfiles = useCallback(async () => {
    try {
      const list = await listAiProfiles();
      setProfiles(list);
      setAiProfiles(list);
      if (list.length > 0 && !editingId) {
        selectProfile(list.find((x) => x.is_default) ?? list[0]);
      }
    } catch (err) {
      setError(formatIpcError(err));
    }
  }, [editingId, selectProfile, setAiProfiles]);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setNotice(null);
    void loadProfiles();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, close]);

  if (!open) return null;

  const editingProfile = profiles.find((p) => p.id === editingId) ?? null;

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const parsedTemp = Number.parseFloat(temperature);
      const saved = await saveAiProfile({
        id: editingId,
        name,
        provider,
        base_url: baseUrl,
        model,
        temperature: Number.isFinite(parsedTemp) ? parsedTemp : 0.2,
        max_tokens: Number.parseInt(maxTokens, 10) || 2048,
        timeout_secs: Number.parseInt(timeoutSecs, 10) || 60,
        is_default: isDefault,
        accept_invalid_certs: acceptInvalid,
        api_key: clearApiKey ? "" : apiKeyInput.trim() ? apiKeyInput.trim() : null,
        proxy: {
          enabled: proxyEnabled,
          proxy_type: proxyType,
          host: proxyHost.trim(),
          port: Number.parseInt(proxyPort, 10) || 7890,
          username: proxyUser.trim() || null,
          accept_invalid_certs: acceptInvalid,
        },
        proxy_password: proxyPass ? proxyPass : null,
      });
      const list = await listAiProfiles();
      setProfiles(list);
      setAiProfiles(list);
      selectProfile(saved);
      setNotice(t("ai.savedNotice"));
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    if (!editingId) return;
    setTesting(true);
    setError(null);
    setNotice(null);
    try {
      const res = await testAiProfile(editingId);
      setNotice(t("ai.testOk", { ms: res.latency_ms, reply: res.reply || "OK" }));
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setTesting(false);
    }
  };

  const handleDelete = async (id: string) => {
    setError(null);
    setNotice(null);
    try {
      await deleteAiProfile(id);
      const list = await listAiProfiles();
      setProfiles(list);
      setAiProfiles(list);
      selectProfile(list[0] ?? null);
    } catch (err) {
      setError(formatIpcError(err));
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
        if (e.target === e.currentTarget) close();
      }}
    >
      <div
        className="dbcat-modal flex h-[84vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border"
        style={{ backgroundColor: "var(--bg-surface)", borderColor: "var(--border-strong)" }}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3"
          style={{ borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-2">
            <Bot className="h-4 w-4" style={{ color: "var(--accent)" }} />
            <h2 className="text-[15px] font-semibold">{t("ai.settingsTitle")}</h2>
            <span
              className="rounded px-1.5 py-0.5 text-[10px]"
              style={{ backgroundColor: "rgba(34,197,94,0.14)", color: "var(--success)" }}
            >
              {t("ai.vaultEncryptedBadge")}
            </span>
          </div>
          <button
            type="button"
            onClick={close}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded opacity-70 hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex min-h-0 flex-1 overflow-hidden text-xs">
          {/* Left profile list */}
          <div
            className="flex w-60 shrink-0 flex-col border-r"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-elevated)" }}
          >
            <div className="border-b p-2.5" style={{ borderColor: "var(--border-subtle)" }}>
              <button
                type="button"
                onClick={() => selectProfile(null)}
                className="flex w-full cursor-pointer items-center justify-center gap-1 rounded py-1.5 font-medium"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                <Plus className="h-3.5 w-3.5" />
                {t("ai.newProfile")}
              </button>
            </div>
            <div className="flex-1 space-y-1 overflow-y-auto p-2">
              {profiles.length === 0 ? (
                <div className="py-6 text-center opacity-60">{t("ai.noProfiles")}</div>
              ) : (
                profiles.map((p) => {
                  const active = p.id === editingId;
                  return (
                    <div
                      key={p.id}
                      onClick={() => selectProfile(p)}
                      className="flex cursor-pointer items-center justify-between rounded border px-2.5 py-2 hover:bg-white/5"
                      style={{
                        borderColor: active ? "var(--accent)" : "var(--border-subtle)",
                        backgroundColor: active ? "var(--accent-soft)" : "var(--bg-surface)",
                      }}
                    >
                      <div className="min-w-0">
                        <div className="flex items-center gap-1.5 truncate font-medium">
                          <span className="truncate">{p.name}</span>
                          {p.is_default && (
                            <span className="shrink-0 rounded px-1 text-[9px]" style={{ backgroundColor: "rgba(56,189,248,0.2)", color: "var(--accent)" }}>
                              DEFAULT
                            </span>
                          )}
                        </div>
                        <div className="truncate font-mono text-[10px] opacity-65">{p.model}</div>
                      </div>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          void handleDelete(p.id);
                        }}
                        className="ml-1 cursor-pointer p-1 opacity-55 hover:opacity-100"
                        style={{ color: "var(--danger)" }}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  );
                })
              )}
            </div>
          </div>

          {/* Right editor form */}
          <form
            onSubmit={(e) => {
              void handleSave(e);
            }}
            className="flex-1 space-y-3 overflow-y-auto p-5"
          >
            {/* Quick presets */}
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="mr-1 opacity-70">{t("ai.presets")}:</span>
              {PRESETS.map((pr) => (
                <button
                  key={pr.label}
                  type="button"
                  onClick={() => {
                    if (!editingId) setName(pr.label);
                    setProvider(pr.provider);
                    setBaseUrl(pr.base_url);
                    setModel(pr.model);
                  }}
                  className="cursor-pointer rounded border px-2 py-0.5 text-[11px] hover:bg-white/5"
                  style={{ borderColor: "var(--border-strong)" }}
                >
                  {pr.label}
                </button>
              ))}
            </div>

            {error && (
              <div
                className="rounded border px-3 py-2 break-all"
                style={{ borderColor: "var(--danger)", backgroundColor: "rgba(239,68,68,0.1)", color: "var(--danger)" }}
              >
                {error}
              </div>
            )}
            {notice && (
              <div
                className="flex items-center gap-1.5 rounded border px-3 py-2"
                style={{ borderColor: "var(--success)", backgroundColor: "rgba(34,197,94,0.1)", color: "var(--success)" }}
              >
                <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                <span>{notice}</span>
              </div>
            )}

            <div className="grid grid-cols-2 gap-3">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("ai.profileName")}
                </span>
                <input required value={name} onChange={(e) => setName(e.target.value)} className="w-full rounded border px-2.5 py-1.5 outline-none" style={inputStyle} />
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("ai.provider")}
                </span>
                <select value={provider} onChange={(e) => setProvider(e.target.value as AiProviderKind)} className="w-full rounded border px-2 py-1.5 outline-none" style={inputStyle}>
                  <option value="openai_compatible">OpenAI Compatible</option>
                  <option value="ollama">Ollama (Local)</option>
                  <option value="anthropic">Anthropic Claude</option>
                  <option value="gemini">Google Gemini</option>
                </select>
              </label>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("ai.baseUrl")}
                </span>
                <input required value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>
                  {t("ai.model")}
                </span>
                <input required value={model} onChange={(e) => setModel(e.target.value)} className="w-full rounded border px-2.5 py-1.5 font-mono outline-none" style={inputStyle} />
              </label>
            </div>

            <div className="space-y-1">
              <div className="flex items-center justify-between">
                <span style={{ color: "var(--text-secondary)" }}>
                  {t("ai.apiKey")}
                  {editingProfile?.has_api_key ? ` (${t("ai.keySaved")})` : ""}
                </span>
                {editingProfile?.has_api_key && (
                  <label className="flex cursor-pointer items-center gap-1 text-[11px] opacity-80">
                    <input type="checkbox" checked={clearApiKey} onChange={(e) => setClearApiKey(e.target.checked)} />
                    <span>{t("ai.clearKey")}</span>
                  </label>
                )}
              </div>
              <input
                type="password"
                disabled={clearApiKey}
                value={apiKeyInput}
                onChange={(e) => setApiKeyInput(e.target.value)}
                placeholder={editingProfile?.has_api_key ? t("ai.keepKeyPlaceholder") : "sk-... (optional for Ollama)"}
                className="w-full rounded border px-2.5 py-1.5 font-mono outline-none disabled:opacity-45"
                style={inputStyle}
              />
            </div>

            <div className="grid grid-cols-3 gap-3">
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>Temperature</span>
                <input type="number" step="0.1" min="0" max="2" value={temperature} onChange={(e) => setTemperature(e.target.value)} className="w-full rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>Max Tokens</span>
                <input type="number" min="64" max="16384" value={maxTokens} onChange={(e) => setMaxTokens(e.target.value)} className="w-full rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
              </label>
              <label>
                <span className="mb-1 block" style={{ color: "var(--text-secondary)" }}>Timeout (s)</span>
                <input type="number" min="5" max="300" value={timeoutSecs} onChange={(e) => setTimeoutSecs(e.target.value)} className="w-full rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
              </label>
            </div>

            <div className="flex flex-wrap gap-5 pt-1">
              <label className="flex cursor-pointer items-center gap-1.5">
                <input type="checkbox" checked={isDefault} onChange={(e) => setIsDefault(e.target.checked)} />
                <span>{t("ai.setDefault")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-1.5">
                <input type="checkbox" checked={proxyEnabled} onChange={(e) => setProxyEnabled(e.target.checked)} />
                <span>{t("ai.useProxy")}</span>
              </label>
              <label className="flex cursor-pointer items-center gap-1.5">
                <input type="checkbox" checked={acceptInvalid} onChange={(e) => setAcceptInvalid(e.target.checked)} />
                <span>{t("ai.acceptInvalidCerts")}</span>
              </label>
            </div>

            {proxyEnabled && (
              <div className="grid grid-cols-4 gap-2 rounded-lg border p-3" style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg-canvas)" }}>
                <select value={proxyType} onChange={(e) => setProxyType(e.target.value as ProxyType)} className="rounded border px-2 py-1 outline-none" style={inputStyle}>
                  <option value="http">HTTP</option>
                  <option value="https">HTTPS</option>
                  <option value="socks5">SOCKS5</option>
                </select>
                <input value={proxyHost} onChange={(e) => setProxyHost(e.target.value)} placeholder="127.0.0.1" className="col-span-2 rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                <input type="number" value={proxyPort} onChange={(e) => setProxyPort(e.target.value)} placeholder="7890" className="rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                <input value={proxyUser} onChange={(e) => setProxyUser(e.target.value)} placeholder="username (opt)" className="col-span-2 rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
                <input type="password" value={proxyPass} onChange={(e) => setProxyPass(e.target.value)} placeholder="password (opt)" className="col-span-2 rounded border px-2 py-1 font-mono outline-none" style={inputStyle} />
              </div>
            )}

            <div className="flex items-center justify-end gap-2 border-t pt-3" style={{ borderColor: "var(--border-subtle)" }}>
              {editingId && (
                <button
                  type="button"
                  disabled={testing || saving}
                  onClick={() => {
                    void handleTest();
                  }}
                  className="flex cursor-pointer items-center gap-1.5 rounded border px-3 py-1.5 disabled:opacity-45"
                  style={{ borderColor: "var(--border-strong)", backgroundColor: "var(--bg-elevated)" }}
                >
                  {testing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Zap className="h-3.5 w-3.5" />}
                  {t("ai.testBtn")}
                </button>
              )}
              <button
                type="submit"
                disabled={saving}
                className="flex cursor-pointer items-center gap-1.5 rounded px-4 py-1.5 font-medium disabled:opacity-45"
                style={{ backgroundColor: "var(--accent)", color: "var(--accent-fg)" }}
              >
                {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
                {t("ai.saveBtn")}
              </button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
}
