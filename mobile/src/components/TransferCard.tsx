import { useState } from "react";
import { ArrowDownLeft, ArrowUpRight, ChevronDown, Pause, Play, Save, X } from "lucide-react";
import { formatBytes, formatProgress } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { currentFile, describeFiles, progressOf, speedNote, statusOf, toneOf } from "../services/transfers.ts";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";

export function Direction({ transfer }: { transfer: Transfer }) {
  const sending = transfer.direction === "send";
  const Icon = sending ? ArrowUpRight : ArrowDownLeft;
  return (
    <span className="row-icon" role="img" aria-label={sending ? "Sent" : "Received"}>
      <Icon size={20} aria-hidden="true" />
    </span>
  );
}

export function peerNote({ direction, peer_name }: Transfer) {
  return `${direction === "send" ? "To" : "From"} ${peer_name}`;
}

/** A transfer that is running or needs a decision. */
export function TransferCard({ transfer }: { transfer: Transfer }) {
  const { act } = useCore();
  const [expanded, setExpanded] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const { id, status, files, message } = transfer;
  const { total, done, percentage } = progressOf(transfer);
  // Only the sender can stop for a while and continue.
  const sending = transfer.direction === "send";
  const resumable = status === "paused" || status === "interrupted" || status === "failed";
  const ending = status === "pausing" || status === "cancelling" || status === "saving";
  const cancel = () => {
    setConfirming(false);
    void act(core.cancel(id));
  };

  return (
    <article className="card transfer" data-running={status === "active" || undefined}>
      <div className="transfer-heading">
        <Direction transfer={transfer} />
        <div className="row-text">
          <strong className="file-name">{describeFiles(files)}</strong>
          <small>{peerNote(transfer)}</small>
        </div>
        {files.length > 1 && (
          <button className="icon-button" type="button" aria-expanded={expanded} aria-label="Files" onClick={() => setExpanded(!expanded)}>
            <ChevronDown className="chevron" size={20} aria-hidden="true" />
          </button>
        )}
      </div>
      <progress max={100} value={percentage} aria-label={`Progress of ${describeFiles(files)}`} />
      <div className="transfer-numbers">
        <span>{formatBytes(done)} of {formatBytes(total)}</span>
        <span>{formatProgress(Math.floor(percentage))}</span>
      </div>
      <p className="transfer-status" data-tone={toneOf(status)}>
        <strong>{statusOf(transfer)}</strong>
        {speedNote(transfer) && <span>{speedNote(transfer)}</span>}
      </p>
      {status === "active" && currentFile(transfer) && <p className="note file-name">{currentFile(transfer)}</p>}
      {message && <p className="note">{message}</p>}
      {!sending && resumable && <p className="note">Continue this transfer on {transfer.peer_name}.</p>}
      {expanded && <FileList files={files} note={(file) =>
        file.status === "done" ? `${formatBytes(file.bytes)} · Verified` : `${formatBytes(file.transferred)} of ${formatBytes(file.bytes)}`} />}
      {!ending && (
        <div className="buttons">
          <button className="button" type="button" onClick={() => (done > 0 ? setConfirming(true) : cancel())}>
            <X size={18} aria-hidden="true" />{status === "unsaved" ? "Discard" : "Cancel"}
          </button>
          {sending && status === "active" && (
            <button className="button" type="button" onClick={() => void act(core.pause(id))}>
              <Pause size={18} aria-hidden="true" />Pause
            </button>
          )}
          {sending && resumable && (
            <button className="button primary" type="button" onClick={() => void act(core.resume(id))}>
              <Play size={18} aria-hidden="true" />{done > 0 ? "Resume" : "Try again"}
            </button>
          )}
          {status === "unsaved" && (
            <button className="button primary" type="button" onClick={() => void act(core.saveAgain(id))}>
              <Save size={18} aria-hidden="true" />Save again
            </button>
          )}
        </div>
      )}
      {confirming && (
        <Sheet title={status === "unsaved" ? "Discard the received files?" : "Cancel this transfer?"} onClose={() => setConfirming(false)}
          actions={<>
            <button className="button" type="button" onClick={() => setConfirming(false)}>Keep</button>
            <button className="button danger" type="button" onClick={cancel}>
              {status === "unsaved" ? "Discard" : "Cancel transfer"}
            </button>
          </>}>
          <p>{status === "unsaved"
            ? "They will be deleted from this phone. The other device keeps its own files."
            : "Files that are already complete stay. Everything else has to be transferred again from the beginning."}</p>
        </Sheet>
      )}
    </article>
  );
}
