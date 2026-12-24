import { useLayoutEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { useBackend } from "./context/BackendProvider";
import { IncomingTransfers } from "./components/ui/IncomingTransfers";
import { Sidebar } from "./components/layout/Sidebar";
import type { Page } from "./components/layout/Sidebar";
import { useFileSelection } from "./hooks/useFileSelection";
import { DevicesPage } from "./pages/DevicesPage";
import { HistoryPage } from "./pages/HistoryPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransferPage } from "./pages/TransferPage";

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const content = useRef<HTMLElement>(null);
  const selection = useFileSelection(page === "transfer");
  const { view, busy, actionError, clearActionError, act } = useBackend();

  useLayoutEffect(() => {
    if (content.current) content.current.scrollTop = 0;
  }, [page]);

  return (
    <div className="app-shell">
      <Sidebar page={page} onNavigate={setPage} />
      <main className="workspace" ref={content}>
        <div className="page-content">
          {view.message && (
            <div className="connection-notice" role="status">
              <span>{view.message}</span>
              {view.status === "error" && (
                <button className="button" type="button" onClick={() => void act("restart")} disabled={busy !== null}>
                  {busy === "restart" ? "Restarting…" : "Restart backend"}
                </button>
              )}
            </div>
          )}
          {actionError && (
            <div className="connection-notice" role="alert">
              <span>{actionError}</span>
              <button className="icon-button" type="button" aria-label="Dismiss error" onClick={clearActionError}>
                <X size={15} aria-hidden="true" />
              </button>
            </div>
          )}
          <IncomingTransfers />
          {page === "transfer" && <TransferPage selection={selection} />}
          {page === "devices" && <DevicesPage />}
          {page === "history" && <HistoryPage />}
          {page === "settings" && <SettingsPage />}
        </div>
      </main>
    </div>
  );
}
