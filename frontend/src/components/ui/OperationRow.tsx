import { useId, useState } from "react";
import { Users, X } from "lucide-react";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { formatFiles, formatProgress } from "../../services/format";
import { isUnfinished, operationNote, queueNote, recipientProgress, transferStatus } from "../../services/transfers";
import type { SpeedLog } from "../../services/speed";
import type { Operation, OperationPart, Snapshot } from "../../types/backend";
import { DetailsButton, TransferRow } from "./TransferRow";

const labels: Record<OperationPart["status"], string> = {
  queued: "Waiting", paused: "Paused", active: "Connecting", completed: "Completed",
  failed: "Failed", interrupted: "Interrupted", cancelled: "Cancelled",
};
const retryable: OperationPart["status"][] = ["failed", "interrupted", "cancelled"];

/** One selection that was sent to several devices. Every device has its own progress and result. */
export function OperationRow({ operation, snapshot, names, online, speeds }: {
  operation: Operation;
  snapshot: Snapshot;
  names: Map<string, string>;
  online: boolean;
  speeds: SpeedLog;
}) {
  const [open, setOpen] = useState(false);
  const details = useId();
  const { pending, error, run } = useAction();
  const recipients = recipientProgress(operation, snapshot);
  const progress = recipients.reduce((sum, recipient) => sum + recipient.progress, 0) / (recipients.length || 1);
  const unfinished = isUnfinished(operation);
  const sessions = new Map(snapshot.sessions.map((session) => [session.id, session]));
  const saved = new Map(snapshot.resume_entries.map((entry) => [entry.id, entry]));
  const disabled = !online || pending !== null;

  return (
    <li className="live-row transfer-row">
      <div className="transfer-heading">
        <strong title={operation.label}>{operation.label}</strong>
        <span className="transfer-status">{unfinished ? formatProgress(progress) : "Finished"}</span>
      </div>
      {unfinished && <progress aria-label={`Overall progress for ${operation.label}`} max={100} value={progress} />}
      <div className="transfer-heading">
        <span className="transfer-peer"><Users size={13} aria-hidden="true" /> To {recipients.length} devices</span>
        <span>{operation.update && "Smart Folder Update · "}{operationNote(recipients)}</span>
      </div>
      <div className="row-actions">
        <DetailsButton open={open} controls={details} label={operation.label} onToggle={() => setOpen(!open)} />
        {unfinished ? (
          <button className="button" type="button" disabled={disabled}
            onClick={() => void run("cancel", () => backendApi.cancelOperation(operation.id))}>
            {pending === "cancel" ? "Cancelling…" : "Cancel all"}
          </button>
        ) : (
          <button className="icon-button" type="button" disabled={disabled}
            aria-label={`Remove ${operation.label} from the list`} title="Remove from the list"
            onClick={() => void run("remove", () => backendApi.removeOperation(operation.id))}>
            <X size={15} aria-hidden="true" />
          </button>
        )}
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
      {open && <ul className="recipient-list" id={details}>
        {recipients.map((recipient) => {
          const name = names.get(recipient.peer_id) ?? recipient.peer_id.slice(0, 12);
          return (
            <li key={recipient.peer_id}>
              <div className="transfer-heading">
                <strong title={name}>{name}</strong>
                {recipient.parts.some(({ part }) => retryable.includes(part.status)) && (
                  <button className="button" type="button" disabled={disabled} aria-label={`Send to ${name} again`}
                    onClick={() => void run(recipient.peer_id, () => backendApi.retryOperation(operation.id, recipient.peer_id))}>
                    {pending === recipient.peer_id ? "Retrying…" : "Retry"}
                  </button>
                )}
              </div>
              <ul className="live-list">
                {recipient.parts.map(({ part, transfers, queued }) => transfers.length && part.status !== "queued"
                  ? transfers.map((transfer) => (
                    <TransferRow key={transfer.id} transfer={transfer} name={name} showName={false} online={online}
                      session={transfer.status === "active" && transfer.session_id ? sessions.get(transfer.session_id) : undefined}
                      entry={transfer.status === "paused" && transfer.resume_key ? saved.get(transfer.resume_key) : undefined}
                      samples={speeds.get(transfer.id)} />
                  )) : (
                    <li className="live-row transfer-row" key={part.id}>
                      <div className="transfer-heading">
                        <strong title={part.filename}>{part.filename}</strong>
                        <span className="transfer-status" data-status={part.status}>{part.error === "Transfer rejected by receiver"
                          ? transferStatus({ status: "failed", error: part.error, awaiting_receiver: false, phase: null,
                            file_count: null, percentage: 0, direction: "send" }) : labels[part.status]}</span>
                      </div>
                      {queued && <span className="field-note">{queueNote(queued)}</span>}
                      {part.error && <p className="error-text">{part.error}</p>}
                      {part.skipped > 0 && <span className="field-note">{formatFiles(part.skipped)} not wanted by the receiver</span>}
                    </li>
                  ))}
              </ul>
            </li>
          );
        })}
      </ul>}
    </li>
  );
}
