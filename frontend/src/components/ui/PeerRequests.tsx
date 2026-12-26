import { FileInput, Gauge, X } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { useDeviceNames } from "../../hooks/useDevices";
import { requestElementId } from "../../hooks/useNotificationFocus";
import { backendApi } from "../../services/backend";
import { formatBytes, formatDate } from "../../services/format";
import { isOpenRequest, requestStatus } from "../../services/requests";
import type { FileRequest, LinkRequest } from "../../types/backend";

function LinkRequestRow({ request, name, online }: { request: LinkRequest; name: string; online: boolean }) {
  const { pending, error, run } = useAction();
  const disabled = !online || pending !== null;
  return (
    <li className="live-row peer-request" id={requestElementId(request.id)} tabIndex={-1}>
      <Gauge size={17} aria-hidden="true" />
      <div className="file-details">
        <strong>{name} wants to test the connection</strong>
        <span>Both directions, up to {request.seconds} seconds and {formatBytes(request.max_bytes)} each. The data is random and
          nothing is saved.</span>
        {error && <span className="error-text" role="alert">{error}</span>}
      </div>
      <div className="button-group">
        <button className="button" type="button" disabled={disabled}
          onClick={() => void run("decline", () => backendApi.decideLinkRequest(request.id, false))}>Decline</button>
        <button className="button primary-button" type="button" disabled={disabled}
          onClick={() => void run("allow", () => backendApi.decideLinkRequest(request.id, true))}>Allow test</button>
      </div>
    </li>
  );
}

function FileRequestRow({ request, name, online, onAnswer }: {
  request: FileRequest;
  name: string;
  online: boolean;
  onAnswer: (request: FileRequest) => void;
}) {
  const { pending, error, run } = useAction();
  const disabled = !online || pending !== null;
  const asked = request.direction === "incoming";
  return (
    <li className="live-row peer-request" id={requestElementId(request.id)} tabIndex={-1}>
      <FileInput size={17} aria-hidden="true" />
      <div className="file-details">
        <strong>{asked ? `${name} is requesting files.` : `Files requested from ${name}`}</strong>
        {request.text && <span className="request-text">“{request.text}”</span>}
        <span role="status">{request.status === "pending" ? `Open until ${formatDate(request.expires_at)}` : requestStatus(request)}</span>
        {(error || request.error) && <span className="error-text" role={error ? "alert" : undefined}>{error || request.error}</span>}
      </div>
      <div className="button-group">
        {request.status === "pending" && <>
          <button className="button" type="button" disabled={disabled}
            onClick={() => void run("decline", () => backendApi.declineFileRequest(request.id))}>Decline</button>
          <button className="button primary-button" type="button" disabled={disabled} onClick={() => onAnswer(request)}>Choose files</button>
        </>}
        {!asked && isOpenRequest(request) && <button className="button" type="button" disabled={disabled}
          onClick={() => void run("cancel", () => backendApi.cancelFileRequest(request.id))}>Cancel request</button>}
        {!isOpenRequest(request) && <button className="icon-button" type="button" disabled={disabled} aria-label="Dismiss request"
          onClick={() => void run("dismiss", () => backendApi.dismissFileRequest(request))}><X size={15} aria-hidden="true" /></button>}
      </div>
    </li>
  );
}

/** What paired devices ask for, and what this computer has asked for. */
export function PeerRequests({ all, answering, onAnswer }: {
  /** Open requests of this computer are only interesting next to the devices. */
  all: boolean;
  /** The request that is being answered on the Transfer page. */
  answering: string | null;
  onAnswer: (request: FileRequest) => void;
}) {
  const { view } = useBackend();
  const names = useDeviceNames();
  const { pending, error, run } = useAction();
  const online = view.status === "connected";
  const name = (fingerprint: string) => names.get(fingerprint) ?? fingerprint.slice(0, 12);
  const tests = view.snapshot?.link.requests ?? [];
  const serving = view.snapshot?.link.serving ?? [];
  const files = (view.snapshot?.file_requests ?? []).filter((request) => request.id !== answering && (all
    || request.status === "pending" || (request.direction === "outgoing" && !isOpenRequest(request) && request.status !== "cancelled")));
  if (!tests.length && !serving.length && !files.length) return null;
  return (
    <section className="incoming-notices" aria-labelledby="requests-heading">
      <div className="section-heading"><h2 id="requests-heading">Requests</h2></div>
      <ul className="live-list">
        {tests.map((request) => <LinkRequestRow key={request.id} request={request} name={name(request.peer_id)} online={online} />)}
        {serving.map((test) => (
          <li className="live-row peer-request" key={test.id}>
            <Gauge size={17} aria-hidden="true" />
            <div className="file-details" role="status">
              <strong>{name(test.peer_id)} is testing the connection</strong>
              <span>{error || "Random data only. Nothing is saved."}</span>
            </div>
            <button className="button" type="button" disabled={!online || pending !== null}
              onClick={() => void run("stop", backendApi.stopLinkServing)}>Stop</button>
          </li>
        ))}
        {[...files].reverse().map((request) => <FileRequestRow key={`${request.direction}:${request.id}`} request={request}
          name={name(request.peer_id)} online={online} onAnswer={onAnswer} />)}
      </ul>
    </section>
  );
}
