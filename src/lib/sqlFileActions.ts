import { open, save } from "@tauri-apps/plugin-dialog";
import { translate } from "@/i18n";
import { formatIpcError, readSqlFile, writeSqlFile } from "@/lib/ipc";
import { type QueryTab, useWorkbenchStore } from "@/store/workbench";

export async function openSqlFileDialog(): Promise<void> {
  const store = useWorkbenchStore.getState();
  try {
    const selected = await open({
      multiple: false,
      directory: false,
      filters: [
        {
          name: translate(store.locale, "query.sqlFileFilterName"),
          extensions: ["sql", "txt", "ddl"],
        },
      ],
    });
    if (!selected || typeof selected !== "string") return;
    const res = await readSqlFile(selected);
    useWorkbenchStore.getState().openSqlFileTab(res.path, res.content);
    useWorkbenchStore
      .getState()
      .pushToast(
        "success",
        translate(useWorkbenchStore.getState().locale, "query.fileOpenedToast", {
          name: res.path.split(/[\\/]/).pop() || res.path,
        }),
      );
  } catch (err) {
    useWorkbenchStore.getState().pushToast("error", formatIpcError(err), 4500);
  }
}

export async function saveQueryTabToFile(tab: QueryTab, forceSaveAs = false): Promise<boolean> {
  const store = useWorkbenchStore.getState();
  try {
    let targetPath = !forceSaveAs ? tab.filePath : undefined;
    if (!targetPath) {
      const defaultName =
        tab.titleOverride && tab.titleOverride.endsWith(".sql")
          ? tab.titleOverride
          : `query-${tab.queryIndex}.sql`;
      const picked = await save({
        defaultPath: tab.filePath || defaultName,
        filters: [
          {
            name: translate(store.locale, "query.sqlFileFilterName"),
            extensions: ["sql"],
          },
        ],
      });
      if (!picked || typeof picked !== "string") return false;
      targetPath = picked;
    }
    await writeSqlFile(targetPath, tab.sql);
    useWorkbenchStore.getState().markQueryTabSaved(tab.id, targetPath, tab.sql);
    useWorkbenchStore
      .getState()
      .pushToast(
        "success",
        translate(useWorkbenchStore.getState().locale, "query.fileSavedToast", {
          name: targetPath.split(/[\\/]/).pop() || targetPath,
        }),
      );
    return true;
  } catch (err) {
    useWorkbenchStore.getState().pushToast("error", formatIpcError(err), 4500);
    return false;
  }
}

export async function saveActiveQueryTab(): Promise<boolean> {
  const state = useWorkbenchStore.getState();
  const active = state.tabs.find(
    (t): t is QueryTab => t.id === state.activeTabId && t.type === "query",
  );
  if (!active) return false;
  return saveQueryTabToFile(active, false);
}
