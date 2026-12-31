export const isMac =
  typeof navigator !== "undefined" &&
  /Mac|iPod|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

export function formatShortcut(combo: string): string {
  const parts = combo.split("+").map((part) => {
    const p = part.trim();
    if (p === "Mod") return isMac ? "⌘" : "Ctrl";
    if (p === "Shift") return isMac ? "⇧" : "Shift";
    if (p === "Alt") return isMac ? "⌥" : "Alt";
    if (p === "Enter") return isMac ? "↵" : "Enter";
    return p;
  });
  return isMac ? parts.join("") : parts.join("+");
}

export function isModPressed(event: KeyboardEvent): boolean {
  return isMac ? event.metaKey : event.ctrlKey;
}
