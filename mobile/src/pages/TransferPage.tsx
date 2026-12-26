import { useState } from "react";
import { Files, Folder, Images, Inbox, Link2, LoaderCircle, Send, WifiOff, X } from "lucide-react";
import { formatBytes } from "../../../frontend/src/services/format.ts";
import { PageHeader } from "../components/Brand.tsx";
import { Switch } from "../components/Controls.tsx";
import { DeviceRow } from "../components/DeviceRow.tsx";
import { FileList } from "../components/FileList.tsx";
import { HistoryList } from "../components/HistoryList.tsx";
import { PickButtons, SkippedSheet } from "../components/SelectionSheets.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { TransferCard } from "../components/TransferCard.tsx";
import { useCore, usePick } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { countItems, describeFiles, describeSelected, isMoving, sum } from "../services/transfers.ts";

/** Finished transfers that are useful here. The history has all of them. */
const RECENT = 3;

interface TransferPageProps {
  history: Transfer[] | undefined;
  recipient: string | undefined;
  onRecipient: (fingerprint: string) => void;
  onRequest: (id: number) => void;
  onPair: () => void;
  onHistory: () => void;
  onResend: (transfer: Transfer) => void;
}

export function TransferPage({ history, recipient, onRecipient, onRequest, onPair, onHistory, onResend }: TransferPageProps) {
  const { state, act } = useCore();
  const pick = usePick();
  const [reviewing, setReviewing] = useState(false);
  const [sending, setSending] = useState(false);
  const [update, setUpdate] = useState(false);
  const [explained, setExplained] = useState<number>();
  const { selection, requests, transfers } = state;
  const paired = state.devices.filter((device) => device.paired);
  const chosen = paired.find((device) => device.fingerprint === recipient) ?? (paired.length === 1 ? paired[0] : undefined);
  const known = selection.every((file) => file.bytes !== null);
  const bytes = sum(selection.map((file) => file.bytes ?? 0));
  const size = known ? formatBytes(bytes) : bytes ? `at least ${formatBytes(bytes)}` : "unknown size";
  const folders = selection.filter((item) => item.folder);
  const reading = folders.some(({ folder }) => folder?.reading);
  const broken = folders.some(({ folder }) => folder?.error);
  const skipped = sum(folders.map(({ folder }) => folder?.skipped ?? 0));
  const explainedItem = selection.find((item) => item.id === explained);
  const waiting = transfers.filter((transfer) => transfer.status === "queued").length;
  const moving = transfers.filter(isMoving).length - waiting;

  async function send() {
    if (!chosen || sending) return;
    setSending(true);
    if (await act(core.send(chosen.fingerprint, update && folders.length > 0))) {
      setReviewing(false);
      setUpdate(false);
      core.haptic("confirm");
      void core.requestNotifications().catch(() => false);
    }
    setSending(false);
  }

  return (
    <>
      <PageHeader title="Transfer" />

      {!state.device.addresses.length && (
        <section className="card banner" role="status">
          <WifiOff size={20} aria-hidden="true" />
          <p><strong>No local network</strong><br />Connect to the Wi-Fi of your other devices. {transfers.some(isMoving) && "Transfers continue then by themselves."}</p>
        </section>
      )}

      {requests.length > 0 && (
        <section aria-label="Requests">
          {requests.map((request) => (
            <button className="row card request" type="button" key={request.id} onClick={() => onRequest(request.id)}>
              <span className="row-icon"><Inbox size={20} aria-hidden="true" /></span>
              <span className="row-text">
                <strong>{request.peer_name} wants to send {request.folder ? "a folder" : "files"}</strong>
                <small className="one-line">{describeFiles(request.files)} · {formatBytes(request.total_bytes)}</small>
              </span>
              <span className="pill">Answer</span>
            </button>
          ))}
        </section>
      )}

      {selection.length === 0 ? (
        <section className="card picker">
          <h2>Send files</h2>
          <PickButtons primary />
        </section>
      ) : (
        <>
          <section>
            <div className="section-heading">
              <h2>{countItems(selection)} · {size}</h2>
              <button className="text-button" type="button" onClick={() => void act(core.deselect())}>Clear</button>
            </div>
            <div className="card">
              <FileList files={selection}
                note={(item) => item.folder?.skipped
                  ? <button className="note-button" type="button" onClick={() => setExplained(item.id)}>{describeSelected(item)} · <u>{item.folder.skipped} not included</u></button>
                  : <span data-tone={item.folder?.error ? "bad" : undefined}>{describeSelected(item)}</span>}
                action={(item) => <>
                  {item.folder?.reading && <LoaderCircle className="spinner" size={18} aria-hidden="true" />}
                  <button className="icon-button" type="button" aria-label={`Remove ${item.name}`} onClick={() => void act(core.deselect(item.id))}>
                    <X size={18} aria-hidden="true" />
                  </button>
                </>} />
              <div className="add-row" role="group" aria-label="Add more">
                <span className="note">Add</span>
                <button className="text-button" type="button" onClick={() => void pick("files")}><Files size={17} aria-hidden="true" />Files</button>
                <button className="text-button" type="button" onClick={() => void pick("photos")}><Images size={17} aria-hidden="true" />Photos</button>
                <button className="text-button" type="button" onClick={() => void pick("folder")}><Folder size={17} aria-hidden="true" />Folder</button>
              </div>
            </div>
          </section>
          <section>
            <div className="section-heading"><h2 id="recipients">Send to</h2></div>
            {paired.length > 0 ? (
              <div className="card list" role="radiogroup" aria-labelledby="recipients">
                {paired.map((device) => (
                  <DeviceRow key={device.fingerprint} device={device} checked={device === chosen} onPress={() => onRecipient(device.fingerprint)}>
                    <span className="radio" aria-hidden="true" />
                  </DeviceRow>
                ))}
              </div>
            ) : (
              <div className="card">
                <p>Pair a device first. This has to be done only once.</p>
                <div className="buttons">
                  <button className="button primary" type="button" onClick={onPair}><Link2 size={18} aria-hidden="true" />Pair a device</button>
                </div>
              </div>
            )}
          </section>
          {paired.length > 0 && (
            <button className="button primary large" type="button" disabled={!chosen || reading || broken} onClick={() => setReviewing(true)}>
              <Send size={18} aria-hidden="true" />{broken ? "Remove the unreadable folder" : reading ? "Reading the folder…" : chosen ? "Continue" : "Choose a device"}
            </button>
          )}
        </>
      )}

      {transfers.length > 0 && (
        <section>
          <div className="section-heading">
            <h2>Transfers</h2>
            <small>{[moving > 0 && `${moving} active`, waiting > 0 && `${waiting} waiting`].filter(Boolean).join(" · ")}</small>
          </div>
          <div className="stack">
            {transfers.map((transfer) => <TransferCard key={transfer.id} transfer={transfer} />)}
          </div>
        </section>
      )}

      {history && history.length > 0 && (
        <section>
          <div className="section-heading">
            <h2>Recent</h2>
            {history.length > RECENT && <button className="text-button" type="button" onClick={onHistory}>Show all</button>}
          </div>
          <HistoryList history={history.slice(0, RECENT)} onResend={onResend} />
        </section>
      )}

      {reviewing && chosen && selection.length > 0 && (
        <Sheet title={`Send to ${chosen.name}?`} onClose={() => setReviewing(false)} actions={<>
          <button className="button" type="button" onClick={() => setReviewing(false)}>Back</button>
          <button className="button primary" type="button" disabled={sending || reading || broken} onClick={() => void send()}>
            <Send size={18} aria-hidden="true" />Send
          </button>
        </>}>
          <p className="lead">{countItems(selection)}, {size}</p>
          <FileList files={selection} note={describeSelected} />
          {skipped > 0 && <p className="note">{skipped === 1 ? "One item in the folder" : `${skipped} items in the folders`} cannot be sent and will be missing.</p>}
          {folders.length > 0 && (
            <div className="card list">
              <Switch label="Only send changes" checked={update} onChange={setUpdate}
                note="Compares the folder with an earlier copy on the computer, which is chosen there. Unchanged files are not sent again." />
            </div>
          )}
          <p className="note">{folders.length > 0 && selection.length > 1 ? "Every folder is a transfer of its own, and someone has to accept each of them" : "Someone has to accept this"} on {chosen.name}, unless Auto-Accept is turned on there. The connection is encrypted, and every file is verified.</p>
        </Sheet>
      )}
      {explainedItem && <SkippedSheet item={explainedItem} onClose={() => setExplained(undefined)} />}
    </>
  );
}
