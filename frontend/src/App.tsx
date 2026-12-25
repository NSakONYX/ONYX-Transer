import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { useBackend } from "./context/BackendProvider";
import { IncomingTransfers } from "./components/ui/IncomingTransfers";
import { PairingPanel } from "./components/ui/PairingPanel";
import { Sidebar } from "./components/layout/Sidebar";
import type { Destination } from "./types/backend";
import type { Page } from "./components/layout/Sidebar";
import { useFileSelection } from "./hooks/useFileSelection";
import { useNotificationFocus } from "./hooks/useNotificationFocus";
import { DevicesPage } from "./pages/DevicesPage";
import { HistoryPage } from "./pages/HistoryPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransferPage } from "./pages/TransferPage";
import { connectionNotice } from "./services/connection";

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const [target, setTarget] = useState<Destination | null>(null);
  const content = useRef<HTMLElement>(null);
  const selection = useFileSelection(page === "transfer");
  const { view, peers, busy, actionError, clearActionError, act } = useBackend();

  useNotificationFocus();

  const connection = connectionNotice(view);
  const receiver = view.status === "connected" ? view.snapshot?.receiver : undefined;
  const trusted = peers?.data;
  useEffect(() => {
    if (trusted) {
      setTarget((current) => current && trusted.some((peer) => peer.fingerprint === current.fingerprint) ? current : null);
    }
  }, [trusted]);

  function chooseDevice(destination: Destination) {
    setTarget(destination);
    setPage("transfer");
  }

  useLayoutEffect(() => {
    if (content.current) content.current.scrollTop = 0;
  }, [page]);

  return (
    <div className="app-shell">
      <Sidebar page={page} onNavigate={setPage} />
      <main className="workspace" ref={content}>
        <div className="page-content">
          {connection && (
            <div className="connection-notice" role={connection.failed ? "alert" : "status"}>
              <span>{connection.text}</span>
              {connection.failed && (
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
          {receiver?.status === "failed" && (
            <div className="connection-notice" role="alert">
              <span>Incoming transfers are unavailable. {receiver.error}</span>
              <button className="button" type="button" onClick={() => void act("restartReceiver")} disabled={busy !== null}>
                {busy === "restartReceiver" ? "Restarting…" : "Try again"}
              </button>
            </div>
          )}
          <PairingPanel />
          <IncomingTransfers />
          {page === "transfer" && <TransferPage selection={selection} target={target} onTarget={setTarget} />}
          {page === "devices" && <DevicesPage onChoose={chooseDevice} />}
          <HistoryPage active={page === "history"} />
          {page === "settings" && <SettingsPage />}
        </div>
      </main>
    </div>
  );
}
