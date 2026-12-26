import { useState } from "react";
import { ChevronDown, RotateCw, Users, X } from "lucide-react";
import { formatBytes, formatProgress } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Operation, type Transfer } from "../services/core.ts";
import { countResults, describeFiles, isUnsent, progressOf, sizeOf, statusOf, sum, toneOf, wantedFiles } from "../services/transfers.ts";
import { Badge } from "./DeviceRow.tsx";
import { useNames } from "./PeerRequests.tsx";
import { Sheet } from "./Sheet.tsx";
import { TransferCard } from "./TransferCard.tsx";

interface OperationCardProps {
  operation: Operation;
  /** All that is still known, also from the history. */
  transfers: Transfer[];
}

/** One selection that was sent to several devices. Each of them has its own progress and result. */
export function OperationCard({ operation, transfers }: OperationCardProps) {
  const { state, act } = useCore();
  const [expanded, setExpanded] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const nameOf = useNames();
  const live = new Set(state.transfers.map(({ id }) => id));
  const running = transfers.filter(({ id }) => live.has(id));
  const progress = sum(transfers.map((transfer) => (transfer.status === "completed" ? 100 : progressOf(transfer).percentage))) / (transfers.length || 1);
  // Every device gets the same.
  const first = transfers.filter(({ peer_id }) => peer_id === transfers[0]?.peer_id);
  const title = describeFiles(first.flatMap(wantedFiles));
  const update = transfers.some(({ files }) => files.some((file) => file.folder?.update));
  const paired = (peer: string) => state.devices.some((device) => device.paired && device.fingerprint === peer);
  const unsent = transfers.filter((transfer) => isUnsent(transfer) && paired(transfer.peer_id));
  const retry = (recipient?: string) => void act(core.retryOperation(operation.id, recipient));
  const cancel = () => {
    setConfirming(false);
    void act(core.cancelOperation(operation.id));
  };

  return (
    <article className="card transfer" aria-label={`${title} to ${operation.recipients.length} devices`}>
      <button className="transfer-heading" type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        <span className="row-icon"><Users size={20} aria-hidden="true" /></span>
        <span className="row-text">
          <strong className="one-line">{title}</strong>
          <small className="one-line">To {operation.recipients.length} devices{update ? " · Only changes" : ""}</small>
        </span>
        <ChevronDown className="chevron muted" size={20} aria-hidden="true" />
      </button>
      {running.length > 0 && <>
        <progress max={100} value={progress} aria-label={`Progress of ${title}`} />
        <div className="transfer-numbers">
          <span>{formatBytes(sum(transfers.map(sizeOf)))} in total</span>
          <span>{formatProgress(Math.floor(progress))}</span>
        </div>
      </>}
      <p className="transfer-status" data-tone={running.length ? undefined : unsent.length ? "warn" : "good"}>
        <strong>{running.length ? "Sending" : unsent.length ? "Finished, but not everywhere" : "Finished"}</strong>
        <span>{countResults(transfers)}</span>
      </p>
      {expanded && (
        <ul className="recipients">
          {operation.recipients.map((recipient) => {
            const own = transfers.filter(({ peer_id }) => peer_id === recipient);
            const ended = own.filter(({ id }) => !live.has(id));
            const failed = ended.some(isUnsent);
            return (
              <li key={recipient}>
                <div className="recipient-heading">
                  <strong className="one-line">{own[0]?.peer_name ?? nameOf(recipient)}</strong>
                  {failed && paired(recipient) && (
                    <button className="text-button" type="button" onClick={() => retry(recipient)}><RotateCw size={16} aria-hidden="true" />Send again</button>
                  )}
                </div>
                {ended.map((transfer) => (
                  <p className="recipient-result" key={transfer.id}>
                    <Badge tone={toneOf(transfer.status)}>{statusOf(transfer)}</Badge>
                    <small className="one-line">{describeFiles(wantedFiles(transfer))}</small>
                    {transfer.message && <small>{transfer.message}</small>}
                  </p>
                ))}
                {own.filter(({ id }) => live.has(id)).map((transfer) => <TransferCard key={transfer.id} transfer={transfer} />)}
                {!own.length && <small>Not in the history any more</small>}
              </li>
            );
          })}
        </ul>
      )}
      <div className="buttons">
        {running.length > 0
          ? <button className="button" type="button" onClick={() => setConfirming(true)}><X size={18} aria-hidden="true" />Cancel all</button>
          : <button className="button" type="button" onClick={() => void act(core.dismissOperation(operation.id))}>Done</button>}
        {unsent.length > 0 && (
          <button className="button primary" type="button" onClick={() => retry()}><RotateCw size={18} aria-hidden="true" />Send again</button>
        )}
      </div>
      {confirming && (
        <Sheet title="Cancel for all devices?" onClose={() => setConfirming(false)} actions={<>
          <button className="button" type="button" onClick={() => setConfirming(false)}>Keep</button>
          <button className="button danger" type="button" onClick={cancel}>Cancel all</button>
        </>}>
          <p>What a device has received completely stays there. Everything else is not sent.</p>
        </Sheet>
      )}
    </article>
  );
}
