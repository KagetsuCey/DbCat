import { invoke } from "@tauri-apps/api/core";

export interface RuntimeInfo {
  app_version: string;
  data_dir: string;
  webview_dir: string;
  logs_dir: string;
  is_debug: boolean;
  platform: string;
  arch: string;
  encryption_mode: string;
  supported_drivers: string[];
}

export interface ConnectionSummary {
  id: string;
  group_id: string | null;
  name: string;
  db_type: string;
  host: string;
  port: number;
  username: string;
  database_name: string | null;
  color_tag: string | null;
  read_only: boolean;
  has_password: boolean;
  options_json: string;
  created_at: string;
  updated_at: string;
}

export interface IpcError {
  code: string;
  message: string;
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>)
  );
}

const BROWSER_FALLBACK_RUNTIME: RuntimeInfo = {
  app_version: "0.1.0",
  data_dir: ".dbcat-data (browser preview)",
  webview_dir: ".dbcat-data/webview (browser preview)",
  logs_dir: ".dbcat-data/logs (browser preview)",
  is_debug: true,
  platform: "web",
  arch: "browser",
  encryption_mode: "portable (ChaCha20-Poly1305)",
  supported_drivers: ["MySQL", "MariaDB"],
};

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (!isTauriRuntime()) {
    return BROWSER_FALLBACK_RUNTIME;
  }
  return invoke<RuntimeInfo>("get_runtime_info");
}

export async function getSettings(): Promise<Record<string, string>> {
  if (!isTauriRuntime()) {
    try {
      const result: Record<string, string> = {};
      const savedTheme = localStorage.getItem("dbcat:theme");
      const savedLocale = localStorage.getItem("dbcat:locale");
      if (savedTheme) result.theme = savedTheme;
      if (savedLocale) result.locale = savedLocale;
      return result;
    } catch {
      return {};
    }
  }
  return invoke<Record<string, string>>("get_settings");
}

export async function setSetting(key: string, value: string): Promise<void> {
  if (!isTauriRuntime()) {
    try {
      localStorage.setItem(`dbcat:${key}`, value);
    } catch {
      // ignore preview storage errors
    }
    return;
  }
  await invoke<void>("set_setting", { key, value });
}

export async function listConnections(): Promise<ConnectionSummary[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ConnectionSummary[]>("list_connections");
}
