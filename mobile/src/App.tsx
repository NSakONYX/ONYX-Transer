import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowLeftRight, Clock, MonitorSmartphone, Settings as SettingsIcon, type LucideIcon } from "lucide-react";
import { BrandMark } from "./components/Brand.tsx";
import { PairingResultSheet, PairingSheet } from "./components/PairingSheet.tsx";
import { RequestSheet } from "./components/RequestSheet.tsx";
import { MissingSheet, SharedSheet } from "./components/SelectionSheets.tsx";
import { useBack } from "./hooks/useBack.ts";
import { CoreProvider, useCore } from "./hooks/useCore.tsx";
import { DevicesPage } from "./pages/DevicesPage.tsx";
import { HistoryPage } from "./pages/HistoryPage.tsx";
import { SettingsPage } from "./pages/SettingsPage.tsx";
import { StatisticsPage } from "./pages/StatisticsPage.tsx";
import { TransferPage } from "./pages/TransferPage.tsx";
import { core, type Transfer } from "./services/core.ts";
import { isMoving } from "./services/transfers.ts";

type Page = "transfer" | "devices" | "history" | "statistics" | "settings";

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
  const newest = useRef<string>(undefined);
  useEffect(() => {
    let active = true;
    void act(core.history().then((value) => {
      if (!active) return;
      const [first] = value;
      // A transfer has ended while the user looks at the app.
      if (newest.current !== undefined && first && first.id !== newest.current && first.status === "completed") core.haptic("confirm");
      newest.current = first?.id ?? "";
      setHistory(value);
    }));
    return () => { active = false; };
  }, [revision, act]);
  return history;
}

/** Let the user feel when a transfer needs a decision. */
function useProblems(transfers: Transfer[]) {
  const problems = transfers.filter(({ status }) => status === "failed" || status === "interrupted" || status === "unsaved").length;
  const previous = useRef(problems);
  useEffect(() => {
    if (problems > previous.current) core.haptic("reject");
    previous.current = problems;
  }, [problems]);
}

interface ShellProps {
  page: Page;
  onPage: (page: Page) => void;
  /** What a notification leads to. */
  target: { name: string } | undefined;
}

function Shell({ page, onPage, target }: ShellProps) {
  const { state, act } = useCore();
  const history = useHistory(state.history_revision);
  const [recipient, setRecipient] = useState<string>();
  /** Requests that the user wants to answer later. */
  const [postponed, setPostponed] = useState<number[]>([]);
  /** What the user has to select again in order to send it again. */
  const [missing, setMissing] = useState<string[]>([]);
  const { requests, pairing, transfers, selection, shared } = state;
  useProblems(transfers);
  const request = requests.find(({ id, answered }) => !answered && !postponed.includes(id));
  const session = pairing.sessions[0];
  const result = pairing.results[0];
  useBack(page !== "transfer", () => onPage(page === "statistics" ? "history" : "transfer"));
  const moving = transfers.filter(isMoving).length;
  const resend = (transfer: Transfer) => void act(core.resend(transfer.id).then(({ missing }) => {
    setMissing(missing);
    if (state.devices.some(({ fingerprint, paired }) => paired && fingerprint === transfer.peer_id)) setRecipient(transfer.peer_id);
    onPage("transfer");
  }));

  useEffect(() => {
    const [kind, id] = target?.name.split(":") ?? [];
    if (kind === "request") setPostponed((postponed) => postponed.filter((other) => other !== Number(id)));
    // The card appears together with the page.
    if (kind === "transfer") setTimeout(() => document.getElementById(`transfer-${id}`)?.scrollIntoView({ block: "center" }), 100);
  }, [target]);

  useEffect(() => { window.scrollTo(0, 0); }, [page]);

  const sendTo = (fingerprint: string) => {
    setRecipient(fingerprint);
    onPage("transfer");
  };

  return (
    <>
      <main className="page" key={page}>
        {page === "transfer" && <TransferPage history={history} onHistory={() => onPage("history")} recipient={recipient} onRecipient={setRecipient} onPair={() => onPage("devices")} onResend={resend}
          onRequest={(id) => setPostponed(postponed.filter((other) => other !== id))} />}
        {page === "devices" && <DevicesPage onSend={sendTo} />}
        {page === "history" && <HistoryPage history={history} onResend={resend} onStatistics={() => onPage("statistics")} />}
        {page === "statistics" && <StatisticsPage onClose={() => onPage("history")} />}
        {page === "settings" && <SettingsPage />}
      </main>
      <nav className="navigation" aria-label="Main">
        {pages.map(({ id, label, icon: Icon }) => (
          <button type="button" key={id} aria-current={page === id || (id === "history" && page === "statistics") ? "page" : undefined} onClick={() => onPage(id)}>
            <span className="nav-icon">
              <Icon size={22} aria-hidden="true" />
              {id === "transfer" && (requests.length > 0 ? <i className="dot" aria-label="A request is waiting" />
                : moving > 0 && <i className="count" aria-label={`${moving} active or waiting`}>{moving}</i>)}
            </span>
            {label}
          </button>
        ))}
      </nav>
      {request ? <RequestSheet key={request.id} request={request} onClose={() => setPostponed([...postponed.slice(-20), request.id])} />
        : session ? <PairingSheet key={session.id} session={session} />
          : result ? <PairingResultSheet key={result.id} result={result} />
            : shared ? <SharedSheet shared={shared} selection={selection} />
              : missing.length > 0 && <MissingSheet names={missing} onClose={() => setMissing([])} />}
    </>
  );
}

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const [target, setTarget] = useState<{ name: string }>();
  const open = useCallback((name: string) => {
    setPage("transfer");
    setTarget({ name });
  }, []);
  return (
    <CoreProvider onOpen={open} waiting={<main className="starting" aria-label="Starting"><BrandMark /></main>}>
      <Shell page={page} onPage={setPage} target={target} />
    </CoreProvider>
  );
}
