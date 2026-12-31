import { create } from "zustand";
import { type Locale, type MessageKey, detectDefaultLocale, translate } from "@/i18n";
import {
  type ConnectionSummary,
  type RuntimeInfo,
  getRuntimeInfo,
  getSettings,
  listConnections,
  setSetting,
} from "@/lib/ipc";

export type ThemeMode = "dark" | "light";

export interface WorkbenchTab {
  id: string;
  type: "welcome" | "query";
  queryIndex?: number;
  sql?: string;
}

export interface LogEntry {
  id: string;
  timestamp: string;
  level: "info" | "warn" | "error";
  key?: MessageKey;
  params?: Record<string, string | number>;
  message?: string;
}

interface WorkbenchState {
  theme: ThemeMode;
  locale: Locale;
  sidebarWidth: number;
  sidebarCollapsed: boolean;
  bottomPanelHeight: number;
  bottomPanelOpen: boolean;
  tabs: WorkbenchTab[];
  activeTabId: string;
  runtimeInfo: RuntimeInfo | null;
  connections: ConnectionSummary[];
  logs: LogEntry[];
  queryCounter: number;
  hydrated: boolean;

  hydrate: () => Promise<void>;
  setTheme: (theme: ThemeMode) => Promise<void>;
  toggleTheme: () => Promise<void>;
  setLocale: (locale: Locale) => Promise<void>;
  toggleLocale: () => Promise<void>;
  setSidebarWidth: (width: number) => void;
  toggleSidebar: () => void;
  setBottomPanelHeight: (height: number) => void;
  toggleBottomPanel: () => void;
  openQueryTab: () => void;
  closeTab: (id: string) => void;
  setActiveTab: (id: string) => void;
  updateTabSql: (id: string, sql: string) => void;
  addLog: (level: LogEntry["level"], message: string) => void;
  addLogKey: (
    level: LogEntry["level"],
    key: MessageKey,
    params?: Record<string, string | number>,
  ) => void;
  clearLogs: () => void;
}

function nowTime(): string {
  const d = new Date();
  return d.toTimeString().slice(0, 8);
}

function applyThemeAttr(theme: ThemeMode) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", theme);
  }
}

function applyLocaleAttr(locale: Locale) {
  if (typeof document !== "undefined") {
    document.documentElement.lang = locale;
  }
}

const initialLocale = detectDefaultLocale();
applyLocaleAttr(initialLocale);

let hydrateInFlight = false;

export const useWorkbenchStore = create<WorkbenchState>((set, get) => ({
  theme: "dark",
  locale: initialLocale,
  sidebarWidth: 280,
  sidebarCollapsed: false,
  bottomPanelHeight: 200,
  bottomPanelOpen: true,
  tabs: [{ id: "welcome", type: "welcome" }],
  activeTabId: "welcome",
  runtimeInfo: null,
  connections: [],
  logs: [
    {
      id: "boot-1",
      timestamp: nowTime(),
      level: "info",
      key: "logs.boot",
    },
  ],
  queryCounter: 1,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated || hydrateInFlight) return;
    hydrateInFlight = true;
    try {
      const [info, settings, connections] = await Promise.all([
        getRuntimeInfo(),
        getSettings(),
        listConnections(),
      ]);

      const nextTheme: ThemeMode = settings.theme === "light" ? "light" : "dark";
      const nextLocale: Locale =
        settings.locale === "zh-CN" || settings.locale === "en-US"
          ? settings.locale
          : get().locale;

      applyThemeAttr(nextTheme);
      applyLocaleAttr(nextLocale);

      set((state) => ({
        runtimeInfo: info,
        connections,
        theme: nextTheme,
        locale: nextLocale,
        hydrated: true,
        logs: [
          ...state.logs,
          {
            id: `hydrate-${Date.now()}`,
            timestamp: nowTime(),
            level: "info",
            key: "logs.dataDirReady",
            params: { dir: info.data_dir },
          },
          {
            id: `drivers-${Date.now()}`,
            timestamp: nowTime(),
            level: "info",
            key: "logs.driversRegistered",
            params: { drivers: info.supported_drivers.join(", ") },
          },
        ],
      }));
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      get().addLogKey("error", "logs.hydrateFailed", { error: msg });
    } finally {
      hydrateInFlight = false;
    }
  },

  setTheme: async (theme) => {
    applyThemeAttr(theme);
    set({ theme });
    try {
      await setSetting("theme", theme);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      get().addLogKey("warn", "logs.themePersistFailed", { error: msg });
    }
  },

  toggleTheme: async () => {
    const next: ThemeMode = get().theme === "dark" ? "light" : "dark";
    await get().setTheme(next);
  },

  setLocale: async (locale) => {
    applyLocaleAttr(locale);
    set({ locale });
    try {
      await setSetting("locale", locale);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      get().addLogKey("warn", "logs.localePersistFailed", { error: msg });
    }
  },

  toggleLocale: async () => {
    const next: Locale = get().locale === "zh-CN" ? "en-US" : "zh-CN";
    await get().setLocale(next);
  },

  setSidebarWidth: (width) => {
    set({ sidebarWidth: Math.max(200, Math.min(520, width)) });
  },

  toggleSidebar: () => {
    set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed }));
  },

  setBottomPanelHeight: (height) => {
    set({ bottomPanelHeight: Math.max(120, Math.min(460, height)) });
  },

  toggleBottomPanel: () => {
    set((state) => ({ bottomPanelOpen: !state.bottomPanelOpen }));
  },

  openQueryTab: () => {
    const n = get().queryCounter;
    const id = `query-${n}-${Date.now()}`;
    const newTab: WorkbenchTab = {
      id,
      type: "query",
      queryIndex: n,
      sql: translate(get().locale, "query.initialSql"),
    };
    set((state) => ({
      tabs: [...state.tabs, newTab],
      activeTabId: id,
      queryCounter: n + 1,
    }));
  },

  closeTab: (id) => {
    set((state) => {
      const idx = state.tabs.findIndex((t) => t.id === id);
      if (idx === -1) return state;
      const nextTabs = state.tabs.filter((t) => t.id !== id);
      if (nextTabs.length === 0) {
        return {
          tabs: [{ id: "welcome", type: "welcome" }],
          activeTabId: "welcome",
        };
      }
      let nextActive = state.activeTabId;
      if (state.activeTabId === id) {
        const fallback = nextTabs[Math.max(0, idx - 1)];
        nextActive = fallback.id;
      }
      return { tabs: nextTabs, activeTabId: nextActive };
    });
  },

  setActiveTab: (id) => set({ activeTabId: id }),

  updateTabSql: (id, sql) => {
    set((state) => ({
      tabs: state.tabs.map((t) => (t.id === id ? { ...t, sql } : t)),
    }));
  },

  addLog: (level, message) => {
    set((state) => ({
      logs: [
        ...state.logs,
        { id: `log-${Date.now()}-${Math.random()}`, timestamp: nowTime(), level, message },
      ],
    }));
  },

  addLogKey: (level, key, params) => {
    set((state) => ({
      logs: [
        ...state.logs,
        { id: `log-${Date.now()}-${Math.random()}`, timestamp: nowTime(), level, key, params },
      ],
    }));
  },

  clearLogs: () => set({ logs: [] }),
}));
