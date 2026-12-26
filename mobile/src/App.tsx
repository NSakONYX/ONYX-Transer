import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowLeftRight, Clock, MonitorSmartphone, Settings as SettingsIcon, type LucideIcon } from "lucide-react";
import { BrandMark } from "./components/Brand.tsx";
import { FileRequestSheet, LinkRequestSheet } from "./components/PeerRequests.tsx";
import { PairingResultSheet, PairingSheet } from "./components/PairingSheet.tsx";
import { RequestSheet } from "./components/RequestSheet.tsx";
import { MissingSheet, SharedSheet } from "./components/SelectionSheets.tsx";
import { useBack } from "./hooks/useBack.ts";
import { CoreProvider, useCore } from "./hooks/useCore.tsx";
import { DevicesPage } from "./pages/DevicesPage.tsx";
import { HistoryPage } from "./pages/HistoryPage.tsx";
import { LinkPage } from "./pages/LinkPage.tsx";
import { SettingsPage } from "./pages/SettingsPage.tsx";
import { StatisticsPage } from "./pages/StatisticsPage.tsx";
import { TransferPage } from "./pages/TransferPage.tsx";
import { core, type Prepared, type Transfer } from "./services/core.ts";
import { isMoving } from "./services/transfers.ts";

type Page = "transfer" | "devices" | "link" | "history" | "statistics" | "settings";

/** Pages that belong to another one. */
const parents: Partial<Record<Page, Page>> = { statistics: "history", link: "devices" };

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
  const [recipients, setRecipients] = useState<string[]>([]);
  /** The device that ONYX Link shows. */
  const [linked, setLinked] = useState<string>();
  /** Requests that the user wants to answer later. */
  const [postponed, setPostponed] = useState<number[]>([]);
  const [postponedTests, setPostponedTests] = useState<string[]>([]);
  /** The request for files that is shown, and the one that the user answers with a transfer. */
  const [shownRequest, setShownRequest] = useState<string>();
  const [answering, setAnswering] = useState<string>();
  /** What the user has to select again in order to send it again. */
  const [missing, setMissing] = useState<string[]>([]);
  const { requests, pairing, transfers, selection, shared, link, file_requests } = state;
  useProblems(transfers);
  const request = requests.find(({ id, answered }) => !answered && !postponed.includes(id));
  const test = link.requests.find(({ id }) => !postponedTests.includes(id));
  const pending = file_requests.filter(({ direction, status }) => direction === "incoming" && status === "pending");
  const fileRequest = pending.find(({ id }) => id === shownRequest);
  const answered = pending.find(({ id }) => id === answering);
  const linkedDevice = state.devices.find(({ fingerprint, paired }) => paired && fingerprint === linked);
  const session = pairing.sessions[0];
  const result = pairing.results[0];
  useBack(page !== "transfer", () => onPage(parents[page] ?? "transfer"));
  const moving = transfers.filter(isMoving).length;
  const resend = (transfer: Transfer) => void act(core.resend(transfer.id).then(({ missing }) => {
    setMissing(missing);
    if (state.devices.some(({ fingerprint, paired }) => paired && fingerprint === transfer.peer_id)) setRecipients([transfer.peer_id]);
    setAnswering(undefined);
    onPage("transfer");
  }));
  const prepared = ({ recipients, missing }: Prepared) => {
    setMissing(missing);
    setRecipients(recipients);
  };
  const show = useCallback((target: string) => {
    const [kind, id = ""] = target.split(":");
    if (kind === "request") setPostponed((postponed) => postponed.filter((other) => other !== Number(id)));
    if (kind === "link") setPostponedTests((postponed) => postponed.filter((other) => other !== id));
    if (kind === "file-request") setShownRequest(id);
    // The card appears together with the page.
    if (kind === "transfer") setTimeout(() => document.getElementById(`transfer-${id}`)?.scrollIntoView({ block: "center" }), 100);
  }, []);

  useEffect(() => { if (target) show(target.name); }, [target, show]);

  // A device that is removed has no link any more.
  useEffect(() => { if (page === "link" && !linkedDevice) onPage("devices"); }, [page, linkedDevice, onPage]);

  useEffect(() => { window.scrollTo(0, 0); }, [page]);

  const sendTo = (fingerprints: string[]) => {
    setRecipients(fingerprints);
    setAnswering(undefined);
    onPage("transfer");
  };

  return (
    <>
      <main className="page" key={page}>
        {page === "transfer" && <TransferPage history={history} onHistory={() => onPage("history")} recipients={recipients} onRecipients={setRecipients}
          answering={answered} onStopAnswering={() => setAnswering(undefined)} onShow={show} onPrepared={prepared} onPair={() => onPage("devices")} onResend={resend}
          onRequest={(id) => show(`request:${id}`)} />}
        {page === "devices" && <DevicesPage onSend={sendTo} onShow={show} onLink={(fingerprint) => { setLinked(fingerprint); onPage("link"); }} />}
        {page === "link" && linkedDevice && <LinkPage key={linkedDevice.fingerprint} device={linkedDevice} onClose={() => onPage("devices")} />}
        {page === "history" && <HistoryPage history={history} onResend={resend} onStatistics={() => onPage("statistics")} />}
        {page === "statistics" && <StatisticsPage onClose={() => onPage("history")} />}
        {page === "settings" && <SettingsPage />}
      </main>
      <nav className="navigation" aria-label="Main">
        {pages.map(({ id, label, icon: Icon }) => (
          <button type="button" key={id} aria-current={(parents[page] ?? page) === id ? "page" : undefined} onClick={() => onPage(id)}>
            <span className="nav-icon">
              <Icon size={22} aria-hidden="true" />
              {id === "transfer" && (requests.length + link.requests.length + pending.length > 0 ? <i className="dot" aria-label="A request is waiting" />
                : moving > 0 && <i className="count" aria-label={`${moving} active or waiting`}>{moving}</i>)}
            </span>
            {label}
          </button>
        ))}
      </nav>
      {request ? <RequestSheet key={request.id} request={request} onClose={() => setPostponed([...postponed.slice(-20), request.id])} />
        : test ? <LinkRequestSheet key={test.id} request={test} onClose={() => setPostponedTests([...postponedTests.slice(-20), test.id])} />
        : fileRequest ? <FileRequestSheet key={fileRequest.id} request={fileRequest} onClose={() => setShownRequest(undefined)}
          onChoose={() => { setShownRequest(undefined); setAnswering(fileRequest.id); onPage("transfer"); }} />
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
