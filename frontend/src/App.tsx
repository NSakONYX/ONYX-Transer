import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { useBackend } from "./context/BackendProvider";
import { IncomingTransfers } from "./components/ui/IncomingTransfers";
import { PairingPanel } from "./components/ui/PairingPanel";
import { Sidebar } from "./components/layout/Sidebar";
import type { Page } from "./components/layout/Sidebar";
import { useFileDrop } from "./hooks/useFileDrop";
import { useFileSelection } from "./hooks/useFileSelection";
import type { SendOptions } from "./hooks/useFileSelection";
import { useNotificationFocus } from "./hooks/useNotificationFocus";
import { useSharedPaths } from "./hooks/useSharedPaths";
import { useSpeedLog } from "./hooks/useSpeedLog";
import { DevicesPage } from "./pages/DevicesPage";
import { HistoryPage } from "./pages/HistoryPage";
import type { HistoryRequest, Resend } from "./pages/HistoryPage";
import { SettingsPage } from "./pages/SettingsPage";
import { StatisticsPage } from "./pages/StatisticsPage";
import { TransferPage } from "./pages/TransferPage";
import { connectionNotice } from "./services/connection";

const ordinary: SendOptions = { priority: null, update: false };

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const [recipients, setRecipients] = useState<string[]>([]);
  const [options, setOptions] = useState(ordinary);
  const [historyRequest, setHistoryRequest] = useState<HistoryRequest | null>(null);
  const [profile, setProfile] = useState<string | null>(null);
  const content = useRef<HTMLElement>(null);
  const selection = useFileSelection();
  const { view, peers, busy, actionError, clearActionError, act } = useBackend();
  const speeds = useSpeedLog(view);
  const { addPaths } = selection;

  useNotificationFocus();

  const connection = connectionNotice(view);
  const receiver = view.status === "connected" ? view.snapshot?.receiver : undefined;
  const trusted = peers?.data;
  useEffect(() => {
    if (trusted) {
      setRecipients((current) => {
        const paired = current.filter((fingerprint) => trusted.some((peer) => peer.fingerprint === fingerprint));
        return paired.length === current.length ? current : paired;
      });
    }
  }, [trusted]);

  // A profile that was opened from another page does not reappear on the next visit.
  function navigate(next: Page) {
    setProfile(null);
    setPage(next);
  }

  /** Prepare a transfer. Only the Send button starts it. */
  function prepare(devices: string[], paths: string[] = []) {
    if (devices.length) setRecipients(devices);
    if (paths.length) addPaths(paths);
    navigate("transfer");
  }

  function resend({ path, peerId, update }: Resend) {
    setOptions((current) => ({ ...current, update }));
    prepare(peerId && trusted?.some((peer) => peer.fingerprint === peerId) ? [peerId] : [], path ? [path] : []);
  }

  useSharedPaths((paths) => prepare([], paths));

  const dropping = useFileDrop(page === "transfer" || page === "devices", (paths, target) => {
    if (page === "transfer") {
      addPaths(paths);
    } else if (target) {
      const group = view.snapshot?.device_groups.find(({ id }) => target === `group:${id}`);
      const members = group ? group.members : [target.replace("device:", "")];
      if (members.length) prepare(members, paths);
    }
  });

  useLayoutEffect(() => {
    if (content.current) content.current.scrollTop = 0;
  }, [page]);

  return (
    <div className="app-shell">
      <Sidebar page={page} onNavigate={navigate} />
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
          {page === "transfer" && <TransferPage selection={selection} dragging={dropping !== null} speeds={speeds}
            recipients={recipients} onRecipients={setRecipients} options={options} onOptions={setOptions}
            onSent={() => setOptions(ordinary)} onDevices={() => navigate("devices")} />}
          {page === "devices" && <DevicesPage dropTarget={dropping?.id ?? null} profile={profile} onProfile={setProfile}
            onChoose={prepare} />}
          <HistoryPage active={page === "history"} request={historyRequest} onResend={resend} />
          {page === "statistics" && <StatisticsPage
            onProfile={(fingerprint) => { setProfile(fingerprint); setPage("devices"); }}
            onHistory={(peer) => { setHistoryRequest({ peer }); navigate("history"); }} />}
          {page === "settings" && <SettingsPage />}
        </div>
      </main>
    </div>
  );
}
