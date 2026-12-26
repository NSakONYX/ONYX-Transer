import { useCallback, useEffect, useState } from "react";
import { ArrowLeftRight, Clock, MonitorSmartphone, Settings as SettingsIcon, type LucideIcon } from "lucide-react";
import { BrandMark } from "./components/Brand.tsx";
import { PairingResultSheet, PairingSheet } from "./components/PairingSheet.tsx";
import { RequestSheet } from "./components/RequestSheet.tsx";
import { useBack } from "./hooks/useBack.ts";
import { CoreProvider, useCore } from "./hooks/useCore.tsx";
import { DevicesPage } from "./pages/DevicesPage.tsx";
import { HistoryPage } from "./pages/HistoryPage.tsx";
import { SettingsPage } from "./pages/SettingsPage.tsx";
import { TransferPage } from "./pages/TransferPage.tsx";
import { core, type Transfer } from "./services/core.ts";

type Page = "transfer" | "devices" | "history" | "settings";

const pages: { id: Page; label: string; icon: LucideIcon }[] = [
  { id: "transfer", label: "Transfer", icon: ArrowLeftRight },
  { id: "devices", label: "Devices", icon: MonitorSmartphone },
  { id: "history", label: "History", icon: Clock },
  { id: "settings", label: "Settings", icon: SettingsIcon },
];

/** The history can be long, so it is loaded only when it has changed. */
function useHistory(revision: number) {
  const { act } = useCore();
  const [history, setHistory] = useState<Transfer[]>();
  useEffect(() => {
    let active = true;
    void act(core.history().then((value) => { if (active) setHistory(value); }));
    return () => { active = false; };
  }, [revision, act]);
  return history;
}

function Shell({ page, onPage }: { page: Page; onPage: (page: Page) => void }) {
  const { state } = useCore();
  const history = useHistory(state.history_revision);
  const [recipient, setRecipient] = useState<string>();
  /** Requests that the user wants to answer later. */
  const [postponed, setPostponed] = useState<number[]>([]);
  const { requests, pairing } = state;
  const request = requests.find(({ id, answered }) => !answered && !postponed.includes(id));
  const session = pairing.sessions[0];
  const result = pairing.results[0];
  useBack(page !== "transfer", () => onPage("transfer"));

  useEffect(() => { window.scrollTo(0, 0); }, [page]);

  const sendTo = (fingerprint: string) => {
    setRecipient(fingerprint);
    onPage("transfer");
  };

  return (
    <>
      <main className="page" key={page}>
        {page === "transfer" && <TransferPage history={history} onHistory={() => onPage("history")} recipient={recipient} onRecipient={setRecipient} onPair={() => onPage("devices")}
          onRequest={(id) => setPostponed(postponed.filter((other) => other !== id))} />}
        {page === "devices" && <DevicesPage onSend={sendTo} />}
        {page === "history" && <HistoryPage history={history} />}
        {page === "settings" && <SettingsPage />}
      </main>
      <nav className="navigation" aria-label="Main">
        {pages.map(({ id, label, icon: Icon }) => (
          <button type="button" key={id} aria-current={page === id ? "page" : undefined} onClick={() => onPage(id)}>
            <span className="nav-icon">
              <Icon size={22} aria-hidden="true" />
              {id === "transfer" && requests.length > 0 && <i className="dot" aria-label="A request is waiting" />}
            </span>
            {label}
          </button>
        ))}
      </nav>
      {request ? <RequestSheet key={request.id} request={request} onClose={() => setPostponed([...postponed.slice(-20), request.id])} />
        : session ? <PairingSheet key={session.id} session={session} />
          : result && <PairingResultSheet key={result.id} result={result} />}
    </>
  );
}

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const showShared = useCallback(() => setPage("transfer"), []);
  return (
    <CoreProvider onShared={showShared} waiting={<main className="starting" aria-label="Starting"><BrandMark /></main>}>
      <Shell page={page} onPage={setPage} />
    </CoreProvider>
  );
}
