import { Suspense, lazy, useEffect } from "react";
import { BottomPanel } from "@/components/BottomPanel";
import { ConnectionModal } from "@/components/ConnectionModal";
import { DestructiveConfirmModal } from "@/components/DestructiveConfirmModal";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { GlobalContextMenu } from "@/components/GlobalContextMenu";
import { SecurityModal } from "@/components/SecurityModal";
import { Sidebar } from "@/components/Sidebar";
import { StatusBar } from "@/components/StatusBar";
import { TabWorkspace } from "@/components/TabWorkspace";
import { ToastContainer } from "@/components/ToastContainer";
import { TopBar } from "@/components/TopBar";
import { VaultUnlockScreen } from "@/components/VaultUnlockScreen";
import { isModPressed } from "@/lib/platform";
import { openSqlFileDialog, saveActiveQueryTab } from "@/lib/sqlFileActions";
import { flushWorkspaceSession, useWorkbenchStore } from "@/store/workbench";

const ExportModal = lazy(() =>
  import("@/components/ExportModal").then((m) => ({ default: m.ExportModal })),
);
const ImportModal = lazy(() =>
  import("@/components/ImportModal").then((m) => ({ default: m.ImportModal })),
);
const NcxImportModal = lazy(() =>
  import("@/components/NcxImportModal").then((m) => ({ default: m.NcxImportModal })),
);
const SnippetsModal = lazy(() =>
  import("@/components/SnippetsModal").then((m) => ({ default: m.SnippetsModal })),
);
const CommandPalette = lazy(() =>
  import("@/components/CommandPalette").then((m) => ({ default: m.CommandPalette })),
);
const ProcesslistModal = lazy(() =>
  import("@/components/ProcesslistModal").then((m) => ({ default: m.ProcesslistModal })),
);
const MockDataModal = lazy(() =>
  import("@/components/MockDataModal").then((m) => ({ default: m.MockDataModal })),
);
const McpModal = lazy(() =>
  import("@/components/McpModal").then((m) => ({ default: m.McpModal })),
);
const AiSettingsModal = lazy(() =>
  import("@/components/AiSettingsModal").then((m) => ({ default: m.AiSettingsModal })),
);
const AiAssistantModal = lazy(() =>
  import("@/components/AiAssistantModal").then((m) => ({ default: m.AiAssistantModal })),
);
const TaskProfilesModal = lazy(() =>
  import("@/components/TaskProfilesModal").then((m) => ({ default: m.TaskProfilesModal })),
);
const UsersPrivilegesModal = lazy(() =>
  import("@/components/UsersPrivilegesModal").then((m) => ({ default: m.UsersPrivilegesModal })),
);
const WorkspaceBundleModal = lazy(() =>
  import("@/components/WorkspaceBundleModal").then((m) => ({ default: m.WorkspaceBundleModal })),
);
const DatabaseSearchModal = lazy(() =>
  import("@/components/DatabaseSearchModal").then((m) => ({ default: m.DatabaseSearchModal })),
);
const DataTransferModal = lazy(() =>
  import("@/components/DataTransferModal").then((m) => ({ default: m.DataTransferModal })),
);
const AiCopilotSidebar = lazy(() =>
  import("@/components/AiCopilotSidebar").then((m) => ({ default: m.AiCopilotSidebar })),
);

export function App() {
  const hydrate = useWorkbenchStore((s) => s.hydrate);
  const sidebarCollapsed = useWorkbenchStore((s) => s.sidebarCollapsed);
  const bottomPanelOpen = useWorkbenchStore((s) => s.bottomPanelOpen);
  const aiSidebarOpen = useWorkbenchStore((s) => s.aiSidebarOpen);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);
  const exportModalOpen = useWorkbenchStore((s) => Boolean(s.exportModal));
  const importModalOpen = useWorkbenchStore((s) => Boolean(s.importModal));
  const ncxModalOpen = useWorkbenchStore((s) => s.ncxModalOpen);
  const snippetsModalOpen = useWorkbenchStore((s) => s.snippetsModalOpen);
  const commandPaletteOpen = useWorkbenchStore((s) => s.commandPaletteOpen);
  const processlistOpen = useWorkbenchStore((s) => Boolean(s.processlistConnId));
  const mockDataModalOpen = useWorkbenchStore((s) => Boolean(s.mockDataModal));
  const mcpModalOpen = useWorkbenchStore((s) => s.mcpModalOpen);
  const aiSettingsModalOpen = useWorkbenchStore((s) => s.aiSettingsModalOpen);
  const aiAssistantModalOpen = useWorkbenchStore((s) => Boolean(s.aiAssistantModal));
  const taskProfilesModalOpen = useWorkbenchStore((s) => s.taskProfilesModalOpen);
  const usersModalOpen = useWorkbenchStore((s) => Boolean(s.usersModalConnectionId));
  const workspaceBundleModalOpen = useWorkbenchStore((s) => s.workspaceBundleModalOpen);
  const dbSearchModalOpen = useWorkbenchStore((s) => Boolean(s.dbSearchModal));
  const dataTransferModalOpen = useWorkbenchStore((s) => Boolean(s.dataTransferModal));

  useEffect(() => {
    void hydrate();
  }, [hydrate]);

  useEffect(() => {
    const onBeforeUnload = () => flushWorkspaceSession();
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (useWorkbenchStore.getState().vaultStatus?.is_locked) return;
      if (!isModPressed(event)) return;
      const key = event.key.toLowerCase();
      if (key === "t") {
        event.preventDefault();
        useWorkbenchStore.getState().openQueryTab();
      } else if (key === "b") {
        event.preventDefault();
        useWorkbenchStore.getState().toggleSidebar();
      } else if (key === "j") {
        event.preventDefault();
        useWorkbenchStore.getState().toggleBottomPanel();
      } else if (key === "k") {
        event.preventDefault();
        const st = useWorkbenchStore.getState();
        if (st.commandPaletteOpen) st.closeCommandPalette();
        else st.openCommandPalette();
      } else if (key === "o") {
        event.preventDefault();
        void openSqlFileDialog();
      } else if (key === "s") {
        event.preventDefault();
        void saveActiveQueryTab();
      } else if (key === "h" && event.shiftKey) {
        event.preventDefault();
        const st = useWorkbenchStore.getState();
        if (st.dbSearchModal) st.closeDbSearchModal();
        else st.openDbSearchModal();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  if (vaultStatus?.is_locked) {
    return (
      <>
        <VaultUnlockScreen />
        <GlobalContextMenu />
      </>
    );
  }

  return (
    <ErrorBoundary>
      <div className="flex h-screen w-screen flex-col overflow-hidden select-none">
        <TopBar />
        <main className="flex min-h-0 flex-1 overflow-hidden">
          {!sidebarCollapsed && <Sidebar />}
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
            <ErrorBoundary>
              <TabWorkspace />
            </ErrorBoundary>
            {bottomPanelOpen && <BottomPanel />}
          </div>
          {aiSidebarOpen && (
            <Suspense fallback={null}>
              <ErrorBoundary>
                <AiCopilotSidebar />
              </ErrorBoundary>
            </Suspense>
          )}
        </main>
        <StatusBar />
        <ConnectionModal />
        <SecurityModal />
        <DestructiveConfirmModal />
        <Suspense fallback={null}>
          {exportModalOpen && <ExportModal />}
          {importModalOpen && <ImportModal />}
          {ncxModalOpen && <NcxImportModal />}
          {snippetsModalOpen && <SnippetsModal />}
          {commandPaletteOpen && <CommandPalette />}
          {processlistOpen && <ProcesslistModal />}
          {mockDataModalOpen && <MockDataModal />}
          {mcpModalOpen && <McpModal />}
          {aiSettingsModalOpen && <AiSettingsModal />}
          {aiAssistantModalOpen && <AiAssistantModal />}
          {taskProfilesModalOpen && <TaskProfilesModal />}
          {usersModalOpen && <UsersPrivilegesModal />}
          {workspaceBundleModalOpen && <WorkspaceBundleModal />}
          {dbSearchModalOpen && <DatabaseSearchModal />}
          {dataTransferModalOpen && <DataTransferModal />}
        </Suspense>
        <GlobalContextMenu />
        <ToastContainer />
      </div>
    </ErrorBoundary>
  );
}
export default App;
