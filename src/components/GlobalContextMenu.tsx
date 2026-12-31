import { useEffect, useState } from "react";
import { ContextMenu, type ContextMenuItem } from "@/components/ContextMenu";
import { useI18n } from "@/i18n";
import { formatShortcut } from "@/lib/platform";

const TEXT_INPUT_TYPES = new Set([
  "text",
  "search",
  "password",
  "number",
  "url",
  "email",
  "tel",
]);

function isTextInput(el: EventTarget | null): el is HTMLInputElement | HTMLTextAreaElement {
  if (el instanceof HTMLTextAreaElement) return true;
  if (el instanceof HTMLInputElement) {
    return TEXT_INPUT_TYPES.has((el.type || "text").toLowerCase());
  }
  return false;
}

function setNativeInputValue(el: HTMLInputElement | HTMLTextAreaElement, nextValue: string) {
  const proto =
    el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
  if (setter) {
    setter.call(el, nextValue);
  } else {
    el.value = nextValue;
  }
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function replaceInputSelection(
  el: HTMLInputElement | HTMLTextAreaElement,
  replacement: string,
) {
  const start = el.selectionStart ?? el.value.length;
  const end = el.selectionEnd ?? el.value.length;
  const next = `${el.value.slice(0, start)}${replacement}${el.value.slice(end)}`;
  el.focus();
  setNativeInputValue(el, next);
  try {
    const caret = start + replacement.length;
    el.setSelectionRange(caret, caret);
  } catch {
    // number/email inputs may not support setSelectionRange
  }
}

export function GlobalContextMenu() {
  const { t } = useI18n();
  const [menu, setMenu] = useState<{ x: number; y: number; items: ContextMenuItem[] } | null>(null);

  useEffect(() => {
    const onContextMenu = (e: MouseEvent) => {
      if (e.defaultPrevented) {
        setMenu(null);
        return;
      }

      e.preventDefault();
      const target = e.target as HTMLElement | null;

      // 1. Standard <input> / <textarea>
      if (isTextInput(target)) {
        const el = target;
        const readOnly = el.readOnly || el.disabled;
        const isPassword = el instanceof HTMLInputElement && el.type.toLowerCase() === "password";
        let hasSelection = false;
        try {
          hasSelection =
            el.selectionStart !== null &&
            el.selectionEnd !== null &&
            el.selectionEnd > el.selectionStart;
        } catch {
          hasSelection = (window.getSelection()?.toString().length ?? 0) > 0;
        }

        const items: ContextMenuItem[] = [
          {
            label: t("ctx.cut"),
            shortcut: formatShortcut("Mod+X"),
            disabled: readOnly || isPassword || !hasSelection,
            onClick: () => {
              let selected = "";
              try {
                const start = el.selectionStart ?? 0;
                const end = el.selectionEnd ?? 0;
                selected = el.value.slice(start, end);
              } catch {
                selected = window.getSelection()?.toString() ?? "";
              }
              if (selected) {
                void navigator.clipboard.writeText(selected).catch(() => {});
                replaceInputSelection(el, "");
              }
            },
          },
          {
            label: t("ctx.copy"),
            shortcut: formatShortcut("Mod+C"),
            disabled: isPassword || !hasSelection,
            onClick: () => {
              let selected = "";
              try {
                const start = el.selectionStart ?? 0;
                const end = el.selectionEnd ?? 0;
                selected = el.value.slice(start, end);
              } catch {
                selected = window.getSelection()?.toString() ?? "";
              }
              if (selected) {
                void navigator.clipboard.writeText(selected).catch(() => {});
              }
            },
          },
          {
            label: t("ctx.paste"),
            shortcut: formatShortcut("Mod+V"),
            disabled: readOnly,
            onClick: () => {
              void navigator.clipboard
                .readText()
                .then((clip) => {
                  if (clip) replaceInputSelection(el, clip);
                })
                .catch(() => {});
            },
          },
          {
            label: t("ctx.selectAll"),
            shortcut: formatShortcut("Mod+A"),
            dividerBefore: true,
            disabled: el.value.length === 0,
            onClick: () => {
              el.focus();
              el.select();
            },
          },
        ];

        setMenu({ x: e.clientX, y: e.clientY, items });
        return;
      }

      // 2. contenteditable (e.g. CodeMirror 6 SQL editor)
      const editable = target?.closest?.('[contenteditable="true"]') as HTMLElement | null;
      if (editable) {
        const selected = window.getSelection()?.toString() ?? "";
        const hasSelection = selected.length > 0;
        const items: ContextMenuItem[] = [
          {
            label: t("ctx.cut"),
            shortcut: formatShortcut("Mod+X"),
            disabled: !hasSelection,
            onClick: () => {
              editable.focus();
              document.execCommand("cut");
            },
          },
          {
            label: t("ctx.copy"),
            shortcut: formatShortcut("Mod+C"),
            disabled: !hasSelection,
            onClick: () => {
              if (selected) {
                void navigator.clipboard.writeText(selected).catch(() => {});
              } else {
                editable.focus();
                document.execCommand("copy");
              }
            },
          },
          {
            label: t("ctx.paste"),
            shortcut: formatShortcut("Mod+V"),
            onClick: () => {
              void navigator.clipboard
                .readText()
                .then((clip) => {
                  if (clip) {
                    editable.focus();
                    document.execCommand("insertText", false, clip);
                  }
                })
                .catch(() => {});
            },
          },
          {
            label: t("ctx.selectAll"),
            shortcut: formatShortcut("Mod+A"),
            dividerBefore: true,
            onClick: () => {
              editable.focus();
              document.execCommand("selectAll");
            },
          },
        ];

        setMenu({ x: e.clientX, y: e.clientY, items });
        return;
      }

      // 3. Static selected text anywhere else
      const selectedText = window.getSelection()?.toString() ?? "";
      if (selectedText.trim().length > 0) {
        setMenu({
          x: e.clientX,
          y: e.clientY,
          items: [
            {
              label: t("ctx.copy"),
              shortcut: formatShortcut("Mod+C"),
              onClick: () => {
                void navigator.clipboard.writeText(selectedText).catch(() => {});
              },
            },
          ],
        });
        return;
      }

      // 4. Empty/chrome areas: suppress browser default menu quietly.
      setMenu(null);
    };

    window.addEventListener("contextmenu", onContextMenu);
    return () => window.removeEventListener("contextmenu", onContextMenu);
  }, [t]);

  if (!menu) return null;

  return <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />;
}
