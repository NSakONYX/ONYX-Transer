import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { backendApi, describeError } from "../../services/backend";
import { formatBytes } from "../../services/format";
import type { IncomingRequest, RequestResult } from "../../types/backend";
import { SessionCancel } from "./SessionCancel";

type Decision = { state: "sending" | "submitted" | "closed" | "failed"; error?: string };
const emptyRequests: IncomingRequest[] = [];
const outcomes: Record<RequestResult["decision"], string> = {
  rejected: "declined",
  expired: "expired",
  interrupted: "interrupted",
  cancelled: "cancelled",
};

export function IncomingTransfers() {
  const { view, peers } = useBackend();
  const requests = view.snapshot?.pending_requests ?? emptyRequests;
  const results = view.snapshot?.request_results ?? [];
  const sessions = new Map(view.snapshot?.sessions.map((session) => [session.id, session]));
  const [decisions, setDecisions] = useState<Record<string, Decision>>({});
  const [dismissed, setDismissed] = useState<string[]>([]);
  const locked = useRef(new Set<string>());

  useEffect(() => {
    if (view.status !== "connected") return;
    const pending = new Set(requests.map((request) => request.id));
    for (const id of locked.current) if (!pending.has(id)) locked.current.delete(id);
    setDecisions((previous) => {
      const current = Object.entries(previous).filter(([id]) => pending.has(id));
      return current.length === Object.keys(previous).length ? previous : Object.fromEntries(current);
    });
  }, [requests, view.status, decisions]);

  async function decide(id: string, accept: boolean) {
    if (locked.current.has(id) || view.status !== "connected"
      || !requests.some((request) => request.id === id && request.status === "pending")) return;
    locked.current.add(id);
    setDecisions((current) => ({ ...current, [id]: { state: "sending" } }));
    try {
      await backendApi.decide(id, accept);
      setDecisions((current) => ({ ...current, [id]: { state: "submitted" } }));
    } catch (error) {
      const closed = typeof error === "object" && error !== null && "code" in error
        && (error.code === "not_found" || error.code === "conflict");
      if (!closed) locked.current.delete(id);
      setDecisions((current) => ({
        ...current,
        [id]: { state: closed ? "closed" : "failed", error: describeError(error) },
      }));
    }
  }

  const visibleResults = results.filter((result) => !dismissed.includes(result.id)).reverse();
  if (!requests.length && !visibleResults.length) return null;

  return (
    <section className="incoming-notices" aria-labelledby="incoming-heading">
      <div className="section-heading">
        <h2 id="incoming-heading">Incoming transfers</h2>
      </div>
      <ul className="live-list">
        {requests.map((request) => {
          const decision = decisions[request.id];
          const sender = peers?.data?.find((peer) => peer.fingerprint === request.peer_id);
          const submitted = request.status === "responded" || decision?.state === "submitted";
          const identity = request.peer_id.slice(0, 12);
          const session = request.session_id ? sessions.get(request.session_id) : undefined;
          const unavailable = view.status !== "connected" || session?.cancel_requested
            || decision?.state === "sending" || decision?.state === "closed";
          return (
            <li className="live-row" key={request.id}>
              <div className="file-details">
                <strong title={request.filename}>{request.filename}</strong>
                {request.resuming && <span>Resume requested</span>}
                <span title={request.peer_id}>{sender?.name ?? identity} · Verified TLS identity · {formatBytes(request.total_bytes)}</span>
                {request.receive_directory && <span title={request.receive_directory}>Save to {request.receive_directory}</span>}
                {decision?.error && <span className="error-text" role="alert">{decision.error}</span>}
              </div>
              <div className="button-group">
                {submitted ? <span className="field-note">Decision submitted</span> : <>
                  <button className="button" type="button" aria-label={`Decline ${request.filename}`}
                    disabled={unavailable}
                    onClick={() => void decide(request.id, false)}>Decline</button>
                  <button className="button primary-button" type="button" aria-label={`Accept ${request.filename}`}
                    disabled={unavailable}
                    onClick={() => void decide(request.id, true)}>Accept</button>
                </>}
                {session && <SessionCancel session={session} online={view.status === "connected"} />}
              </div>
            </li>
          );
        })}
        {visibleResults.map((result) => (
          <li className="live-row" key={result.id}>
            <div className="file-details" role="status">
              <strong>{result.filename}</strong>
              <span>Incoming request {outcomes[result.decision]}.</span>
            </div>
            <button type="button" className="icon-button" aria-label={`Dismiss notice for ${result.filename}`}
              onClick={() => setDismissed((previous) => [...previous.filter((id) => results.some((item) => item.id === id)), result.id])}>
              <X size={15} aria-hidden="true" />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
