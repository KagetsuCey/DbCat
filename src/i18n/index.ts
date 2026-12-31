import { useCallback } from "react";
import { useWorkbenchStore } from "@/store/workbench";
import { type MessageKey, type Messages, enUS } from "./en-US";
import { zhCN } from "./zh-CN";

export type Locale = "zh-CN" | "en-US";
export type { MessageKey, Messages };

const DICTIONARIES: Record<Locale, Messages> = {
  "en-US": enUS,
  "zh-CN": zhCN,
};

export function detectDefaultLocale(): Locale {
  if (typeof navigator !== "undefined" && navigator.language?.toLowerCase().startsWith("zh")) {
    return "zh-CN";
  }
  return "en-US";
}

export function translate(
  locale: Locale,
  key: MessageKey,
  params?: Record<string, string | number>,
): string {
  const dict = DICTIONARIES[locale] ?? enUS;
  let template = dict[key] ?? enUS[key];
  if (params) {
    for (const [paramKey, paramValue] of Object.entries(params)) {
      template = template.replaceAll(`{${paramKey}}`, String(paramValue));
    }
  }
  return template;
}

export function useI18n() {
  const locale = useWorkbenchStore((s) => s.locale);
  const setLocale = useWorkbenchStore((s) => s.setLocale);
  const toggleLocale = useWorkbenchStore((s) => s.toggleLocale);

  const t = useCallback(
    (key: MessageKey, params?: Record<string, string | number>) => translate(locale, key, params),
    [locale],
  );

  return { locale, setLocale, toggleLocale, t };
}
