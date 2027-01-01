import { Suspense, lazy, useEffect } from "react";
import { BottomPanel } from "@/components/BottomPanel";
import { ConnectionModal } from "@/components/ConnectionModal";
import { DestructiveConfirmModal } from "@/components/DestructiveConfirmModal";
import { GlobalContextMenu } from "@/components/GlobalContextMenu";
import { SecurityModal } from "@/components/SecurityModal";
import { Sidebar } from "@/components/Sidebar";
import { StatusBar } from "@/components/StatusBar";
import { TabWorkspace } from "@/components/TabWorkspace";
import { ToastContainer } from "@/components/ToastContainer";
import { TopBar } from "@/components/TopBar";
import { VaultUnlockScreen } from "@/components/VaultUnlockScreen";
import { isModPressed } from "@/lib/platform";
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
const AiCopilotSidebar = lazy(() =>
  import("@/components/AiCopilotSidebar").then((m) => ({ default: m.AiCopilotSidebar })),
);

export function App() {
  const hydrate = useWorkbenchStore((s) => s.hydrate);
  const sidebarCollapsed = useWorkbenchStore((s) => s.sidebarCollapsed);
  const bottomPanelOpen = useWorkbenchStore((s) => s.bottomPanelOpen);
  const aiSidebarOpen = useWorkbenchStore((s) => s.aiSidebarOpen);
  const vaultStatus = useWorkbenchStore((s) => s.vaultStatus);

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
    <div className="flex h-screen w-screen flex-col overflow-hidden select-none">
      <TopBar />
      <main className="flex min-h-0 flex-1 overflow-hidden">
        {!sidebarCollapsed && <Sidebar />}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <TabWorkspace />
          {bottomPanelOpen && <BottomPanel />}
        </div>
        {aiSidebarOpen && (
          <Suspense fallback={null}>
            <AiCopilotSidebar />
          </Suspense>
        )}
      </main>
      <StatusBar />
      <ConnectionModal />
      <SecurityModal />
      <DestructiveConfirmModal />
      <Suspense fallback={null}>
        <ExportModal />
        <ImportModal />
        <NcxImportModal />
        <SnippetsModal />
        <CommandPalette />
        <ProcesslistModal />
        <MockDataModal />
        <McpModal />
        <AiSettingsModal />
        <AiAssistantModal />
        <TaskProfilesModal />
        <UsersPrivilegesModal />
        <WorkspaceBundleModal />
      </Suspense>
      <GlobalContextMenu />
      <ToastContainer />
    </div>
  );
}
export default App;
