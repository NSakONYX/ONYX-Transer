import { useState } from "react";
import { FileInput, Gauge, Send, X } from "lucide-react";
import { formatBytes, formatDate } from "../../../frontend/src/services/format.ts";
import { isOpenRequest, requestStatus } from "../../../frontend/src/services/requests.ts";
import type { FileRequest, LinkRequest } from "../../../frontend/src/types/backend.ts";
import { useCore } from "../hooks/useCore.tsx";
import { useCountdown } from "../hooks/useCountdown.ts";
import { core, type Device } from "../services/core.ts";
import { Sheet } from "./Sheet.tsx";

/** The name of a paired device. */
export function useNames() {
  const { state } = useCore();
  return (fingerprint: string) => state.devices.find((device) => device.fingerprint === fingerprint)?.name ?? fingerprint.slice(0, 12);
}

/** Ask a device for files. The person there chooses them. */
export function RequestFilesSheet({ device, onClose }: { device: Device; onClose: () => void }) {
  const { act, tell } = useCore();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);

  async function request() {
    setSending(true);
    if (await act(core.requestFiles(device.fingerprint, text.trim()))) {
      core.haptic("confirm");
      tell(`${device.name} is asked for files. You see the answer on the Transfer page.`);
      onClose();
    }
    setSending(false);
  }

  return (
    <Sheet title="Request files" onClose={onClose} actions={<>
      <button className="button" type="button" onClick={onClose}>Back</button>
      <button className="button primary" type="submit" form="request-files" disabled={sending || device.pairing_unconfirmed}>
        <Send size={18} aria-hidden="true" />{sending ? "Sending…" : "Send request"}
      </button>
    </>}>
      <p className="lead">Ask <strong>{device.name}</strong> to send you something.</p>
      <form id="request-files" onSubmit={(event) => { event.preventDefault(); void request(); }}>
        <label htmlFor="request-text"><small>Message (optional)</small></label>
        <textarea id="request-text" className="field" rows={3} maxLength={500} value={text} placeholder="For example: the photos from Saturday"
          onChange={(event) => setText(event.target.value)} />
      </form>
      <p className="note">The person there decides what to send, or declines. This phone cannot see files of the other device. The files arrive as a normal transfer. The request is open for 24 hours.</p>
      {device.pairing_unconfirmed && <p className="error">Confirm the pairing of this device first.</p>}
    </Sheet>
  );
}

/** Another device asks for files. Nothing is sent before the user has chosen something. */
export function FileRequestSheet({ request, onClose, onChoose }: { request: FileRequest; onClose: () => void; onChoose: () => void }) {
  const { act } = useCore();
  const name = useNames()(request.peer_id);
  const decline = () => {
    core.haptic("reject");
    void act(core.declineFileRequest(request.id)).then((declined) => declined && onClose());
  };
  return (
    <Sheet title={`${name} is requesting files`} onClose={onClose} actions={<>
      <button className="button" type="button" onClick={decline}><X size={18} aria-hidden="true" />Decline</button>
      <button className="button primary" type="button" onClick={onChoose}>Choose files</button>
    </>}>
      {request.text ? <p className="message">{request.text}</p> : <p>There is no message.</p>}
      <p className="note">{name} cannot see anything on this phone. You choose what to send, and you can check it before.</p>
      <p className="note">Open until {formatDate(request.expires_at)}.</p>
    </Sheet>
  );
}

/** Another device wants to run a speed test with this phone. */
export function LinkRequestSheet({ request, onClose }: { request: LinkRequest; onClose: () => void }) {
  const { act } = useCore();
  const [answered, setAnswered] = useState(false);
  const name = useNames()(request.peer_id);
  const seconds = useCountdown(request.expires_at);
  const answer = (accept: boolean) => {
    setAnswered(true);
    core.haptic(accept ? "confirm" : "reject");
    void act(core.answerLinkRequest(request.id, accept)).then((done) => !done && setAnswered(false));
  };
  return (
    <Sheet title="Allow a connection test?" onClose={onClose} actions={<>
      <button className="button" type="button" disabled={answered || !seconds} onClick={() => answer(false)}><X size={18} aria-hidden="true" />Decline</button>
      <button className="button primary" type="button" disabled={answered || !seconds} onClick={() => answer(true)}><Gauge size={18} aria-hidden="true" />Allow test</button>
    </>}>
      <p className="lead"><strong>{name}</strong> wants to measure the speed of the connection to this phone.</p>
      <p className="note">Both directions, up to {request.seconds} seconds and {formatBytes(request.max_bytes)} each. The data is random, and nothing is saved. You can stop the test at any time.</p>
      <p className="note" role="timer">{seconds ? `This request ends in ${seconds} s.` : "This request has ended."}</p>
    </Sheet>
  );
}

interface RequestsProps {
  /** Open requests of this phone are only interesting next to the devices. */
  all: boolean;
  /** The request that the user answers at the moment. */
  answering?: string;
  /** Show a request again: `link:…` or `file-request:…`. */
  onShow: (target: string) => void;
}

/** What paired devices ask for, and what this phone has asked for. */
export function PeerRequests({ all, answering, onShow }: RequestsProps) {
  const { state, act } = useCore();
  const name = useNames();
  const { requests, serving } = state.link;
  const files = state.file_requests.filter((request) => request.id !== answering && (all || request.status === "pending"
    || (request.direction === "outgoing" && !isOpenRequest(request) && request.status !== "cancelled")));
  if (!requests.length && !serving.length && !files.length) return null;
  return (
    <section aria-label="Requests of devices">
      {requests.map((request) => (
        <button className="row card request" type="button" key={request.id} onClick={() => onShow(`link:${request.id}`)}>
          <span className="row-icon"><Gauge size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong>{name(request.peer_id)} wants to test the connection</strong><small>Random data only</small></span>
          <span className="pill">Answer</span>
        </button>
      ))}
      {serving.map((test) => (
        <div className="row card" key={test.id} role="status">
          <span className="row-icon"><Gauge size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong>{name(test.peer_id)} is testing the connection</strong><small>Random data only. Nothing is saved.</small></span>
          <button className="text-button" type="button" onClick={() => void act(core.stopServing())}>Stop</button>
        </div>
      ))}
      {[...files].reverse().map((request) => {
        const key = `${request.direction}:${request.id}`;
        const icon = <span className="row-icon"><FileInput size={20} aria-hidden="true" /></span>;
        if (request.status === "pending") {
          return (
            <button className="row card request" type="button" key={key} onClick={() => onShow(`file-request:${request.id}`)}>
              {icon}
              <span className="row-text"><strong>{name(request.peer_id)} is requesting files.</strong>
                <small className="one-line">{request.text || `Open until ${formatDate(request.expires_at)}`}</small></span>
              <span className="pill">Answer</span>
            </button>
          );
        }
        const open = isOpenRequest(request);
        return (
          <div className="row card" key={key} role="status">
            {icon}
            <span className="row-text">
              <strong>{request.direction === "incoming" ? `${name(request.peer_id)} has requested files` : `Files requested from ${name(request.peer_id)}`}</strong>
              {request.text && <small className="one-line">“{request.text}”</small>}
              <small>{requestStatus(request)}{request.error && `. ${request.error}`}</small>
            </span>
            {open ? <button className="text-button" type="button" onClick={() => void act(core.cancelFileRequest(request.id))}>Cancel</button>
              : <button className="icon-button" type="button" aria-label="Remove this request" onClick={() => void act(core.dismissFileRequest(request))}>
                <X size={18} aria-hidden="true" /></button>}
          </div>
        );
      })}
    </section>
  );
}
