import { useState } from "react";
import { FilePlus2, Files, Images, Inbox, Link2, Send, X } from "lucide-react";
import { formatBytes, formatFiles } from "../../../frontend/src/services/format.ts";
import { PageHeader } from "../components/Brand.tsx";
import { DeviceRow } from "../components/DeviceRow.tsx";
import { FileList } from "../components/FileList.tsx";
import { HistoryList } from "../components/HistoryList.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { TransferCard } from "../components/TransferCard.tsx";
import { useCore, usePickFiles } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { describeFiles, sum } from "../services/transfers.ts";

/** Finished transfers that are useful here. The history has all of them. */
const RECENT = 3;

interface TransferPageProps {
  history: Transfer[] | undefined;
  recipient: string | undefined;
  onRecipient: (fingerprint: string) => void;
  onRequest: (id: number) => void;
  onPair: () => void;
  onHistory: () => void;
}

export function TransferPage({ history, recipient, onRecipient, onRequest, onPair, onHistory }: TransferPageProps) {
  const { state, act } = useCore();
  const pickFiles = usePickFiles();
  const [reviewing, setReviewing] = useState(false);
  const [sending, setSending] = useState(false);
  const { selection, requests, transfers } = state;
  const paired = state.devices.filter((device) => device.paired);
  const chosen = paired.find((device) => device.fingerprint === recipient) ?? (paired.length === 1 ? paired[0] : undefined);
  const known = selection.every((file) => file.bytes !== null);
  const size = `${known ? "" : "at least "}${formatBytes(sum(selection.map((file) => file.bytes ?? 0)))}`;

  async function send() {
    if (!chosen || sending) return;
    setSending(true);
    if (await act(core.send(chosen.fingerprint))) {
      setReviewing(false);
      void core.requestNotifications().catch(() => false);
    }
    setSending(false);
  }

  return (
    <>
      <PageHeader title="Transfer" />

      {requests.length > 0 && (
        <section aria-label="Requests">
          {requests.map((request) => (
            <button className="row card request" type="button" key={request.id} onClick={() => onRequest(request.id)}>
              <span className="row-icon"><Inbox size={20} aria-hidden="true" /></span>
              <span className="row-text">
                <strong>{request.peer_name} wants to send files</strong>
                <small className="file-name">{describeFiles(request.files)} · {formatBytes(request.total_bytes)}</small>
              </span>
              <span className="pill">Answer</span>
            </button>
          ))}
        </section>
      )}

      {selection.length === 0 ? (
        <section className="card picker">
          <span className="picker-icon"><FilePlus2 size={26} aria-hidden="true" /></span>
          <h2>Send files</h2>
          <p className="note">Choose up to 256 files. Nothing is sent before you confirm it.</p>
          <div className="buttons">
            <button className="button primary" type="button" onClick={() => void pickFiles(false)}><Files size={18} aria-hidden="true" />Files</button>
            <button className="button primary" type="button" onClick={() => void pickFiles(true)}><Images size={18} aria-hidden="true" />Photos</button>
          </div>
        </section>
      ) : (
        <>
          <section>
            <div className="section-heading">
              <h2>{formatFiles(selection.length)} · {size}</h2>
              <button className="text-button" type="button" onClick={() => void act(core.deselect())}>Clear</button>
            </div>
            <div className="card">
              <FileList files={selection} action={(file) => (
                <button className="icon-button" type="button" aria-label={`Remove ${file.name}`} onClick={() => void act(core.deselect(file.id))}>
                  <X size={18} aria-hidden="true" />
                </button>
              )} />
              <div className="buttons">
                <button className="button" type="button" onClick={() => void pickFiles(false)}><Files size={18} aria-hidden="true" />Add files</button>
                <button className="button" type="button" onClick={() => void pickFiles(true)}><Images size={18} aria-hidden="true" />Add photos</button>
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
            <button className="button primary large" type="button" disabled={!chosen} onClick={() => setReviewing(true)}>
              <Send size={18} aria-hidden="true" />{chosen ? "Continue" : "Choose a device"}
            </button>
          )}
        </>
      )}

      {transfers.length > 0 && (
        <section>
          <div className="section-heading"><h2>Transfers</h2></div>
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
          <HistoryList history={history.slice(0, RECENT)} />
        </section>
      )}

      {reviewing && chosen && selection.length > 0 && (
        <Sheet title={`Send to ${chosen.name}?`} onClose={() => setReviewing(false)} actions={<>
          <button className="button" type="button" onClick={() => setReviewing(false)}>Back</button>
          <button className="button primary" type="button" disabled={sending} onClick={() => void send()}>
            <Send size={18} aria-hidden="true" />Send
          </button>
        </>}>
          <p className="lead">{formatFiles(selection.length)}, {size}</p>
          <FileList files={selection} />
          <p className="note">Someone has to accept the files on {chosen.name}. The connection is encrypted, and every file is verified.</p>
        </Sheet>
      )}
    </>
  );
}
