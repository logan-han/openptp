import { useEffect } from "react";

import { ErrorBoundary } from "./components/common/ErrorBoundary";
import { ConnectScreen } from "./components/connect/ConnectScreen";
import { DialogHost } from "./components/dialogs/DialogHost";
import { MainScreen } from "./components/main/MainScreen";
import { Toaster } from "./components/panels/Toaster";
import { TransferPanel } from "./components/panels/TransferPanel";
import "./components/panels/panels.css";
import { ViewerHost } from "./components/viewer/ViewerHost";
import { useKeyboardShortcuts } from "./hooks/useKeyboardShortcuts";
import { useTheme } from "./hooks/useTheme";
import { actions, useApp } from "./store";

/** App shell: connect screen or main screen, plus the viewer, dialogs, transfer panel and toasts. */
export default function App() {
  const theme = useApp((s) => s.settings.theme);
  const connected = useApp((s) => s.camera !== null);
  const viewerOpen = useApp((s) => s.viewer !== null);
  useTheme(theme);
  useKeyboardShortcuts();

  useEffect(() => actions.attachBackendEvents(), []);
  useEffect(() => {
    void actions.init();
  }, []);

  return (
    <ErrorBoundary>
      {connected ? <MainScreen /> : <ConnectScreen />}
      {/* A viewer crash closes the viewer instead of taking the grid with it. */}
      <ErrorBoundary
        key={viewerOpen ? "viewer-open" : "viewer-closed"}
        fallback={() => null}
        onError={(error) => {
          actions.closeViewer();
          actions.toast({ tone: "error", message: "The viewer ran into a problem and closed.", description: error.message });
        }}
      >
        <ViewerHost />
      </ErrorBoundary>
      <TransferPanel />
      <DialogHost />
      <Toaster />
    </ErrorBoundary>
  );
}
