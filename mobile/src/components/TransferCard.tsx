import { useState } from "react";
import { ArrowDownLeft, ArrowUpRight, ChevronDown, FilterX, ListChecks, Pause, Play, RotateCw, Save, X } from "lucide-react";
import { formatBytes, formatDuration, formatProgress, formatSpeed } from "../../../frontend/src/services/format.ts";
import { ruleSummary } from "../../../frontend/src/services/exclusions.ts";
import { selectionNote } from "../../../frontend/src/services/requests.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { currentFile, describeFiles, describeTransferred, progressOf, speedNote, statusOf, timeLeft, toneOf, wantedFiles } from "../services/transfers.ts";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";
import { SpeedChart } from "./SpeedChart.tsx";
import { LiveStages } from "./Stages.tsx";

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

/** The numbers of a transfer, also of a finished one. */
export function Measurements({ transfer }: { transfer: Transfer }) {
  const { status, speed, measured, files, resumes } = transfer;
  const { done } = progressOf(transfer);
  const average = measured && measured.seconds > 0 ? measured.bytes / measured.seconds : null;
  const running = status === "active";
  const folder = files.length === 1 ? files[0]?.folder : undefined;
  return (
    <dl className="numbers">
      {running && <div><dt>Current speed</dt><dd>{formatSpeed(speed)}</dd></div>}
      <div><dt>Average speed</dt><dd>{formatSpeed(average)}</dd></div>
      {!running && measured && measured.peak > 0 && <div><dt>Highest speed</dt><dd>{formatSpeed(measured.peak)}</dd></div>}
      <div><dt>Transfer time</dt><dd>{formatDuration(measured?.seconds)}</dd></div>
      {running && <div><dt>Time left</dt><dd>{timeLeft(transfer) ?? "—"}</dd></div>}
      {running && <div><dt>Complete</dt><dd>{formatBytes(done)}</dd></div>}
      {measured && <div><dt>Network data</dt><dd>{formatBytes(measured.bytes)}</dd></div>}
      {resumes > 0 && <div><dt>Resumed</dt><dd>{resumes === 1 ? "Once" : `${resumes} times`}</dd></div>}
      {folder?.unchanged !== undefined && <div><dt>Already there</dt><dd>{folder.unchanged} of {folder.files} files</dd></div>}
      {folder?.reused_bytes !== undefined && <div><dt>Saved by the update</dt><dd>{formatBytes(folder.reused_bytes)}</dd></div>}
    </dl>
  );
}

/** What the receiver has chosen, and what the sender has left out. */
export function ChoiceNotes({ transfer: { selected, files, direction } }: { transfer: Transfer }) {
  const rules = files.length === 1 ? files[0]?.folder?.rules : undefined;
  return (
    <>
      {selected && <p className="choice-note"><ListChecks size={18} aria-hidden="true" /><span>{selectionNote(selected, direction)}</span></p>}
      {rules && <p className="choice-note"><FilterX size={18} aria-hidden="true" /><span>Left out: {ruleSummary(rules)}</span></p>}
    </>
  );
}

/** A transfer that is running, that waits, or that needs a decision. */
export function TransferCard({ transfer }: { transfer: Transfer }) {
  const { act } = useCore();
  const [expanded, setExpanded] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const { id, status, message, wait } = transfer;
  const files = wantedFiles(transfer);
  const running = ["preparing", "connecting", "waiting", "active", "saving"].includes(status);
  const { total, done, percentage } = progressOf(transfer);
  // Only the sender can stop for a while and continue.
  const sending = transfer.direction === "send";
  const queued = status === "queued";
  const resumable = status === "paused" || status === "interrupted" || status === "failed";
  const ending = ["pausing", "cancelling", "saving", "completed", "cancelled", "declined"].includes(status);
  const update = files.some((file) => file.folder?.update);
  const cancel = () => {
    setConfirming(false);
    void act(core.cancel(id));
  };

  return (
    <article className="card transfer" id={`transfer-${id}`} data-waiting={queued || undefined}>
      <button className="transfer-heading" type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        <Direction transfer={transfer} />
        <span className="row-text">
          <strong className="one-line">{describeFiles(files)}</strong>
          <small className="one-line">{peerNote(transfer)}{update ? " · Only changes" : ""}{transfer.auto_accepted ? " · Auto-Accept" : ""}</small>
        </span>
        <ChevronDown className="chevron muted" size={20} aria-hidden="true" />
      </button>
      {!(queued && done === 0) && <>
        <progress max={100} value={percentage} aria-label={`Progress of ${describeFiles(files)}`} />
        <div className="transfer-numbers">
          <span>{formatBytes(done)} of {formatBytes(total)}</span>
          <span>{formatProgress(Math.floor(percentage))}</span>
        </div>
      </>}
      <p className="transfer-status" data-tone={toneOf(status, wait)}>
        <strong>{statusOf(transfer)}</strong>
        {speedNote(transfer) && <span>{speedNote(transfer)}</span>}
      </p>
      {status === "active" && currentFile(transfer) && <p className="note one-line">{currentFile(transfer)}</p>}
      {message && <p className="note">{message}</p>}
      {!sending && resumable && <p className="note">Continue this transfer on {transfer.peer_name}.</p>}
      {!expanded && transfer.selected && sending && <p className="note">{selectionNote(transfer.selected, "send")}</p>}
      {expanded && (
        <div className="transfer-details">
          {running && <LiveStages transfer={transfer} />}
          {transfer.measured && <Measurements transfer={transfer} />}
          {status === "active" && <SpeedChart id={id} />}
          <ChoiceNotes transfer={transfer} />
          <FileList files={transfer.files} note={describeTransferred} />
        </div>
      )}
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
          {queued && wait && wait !== "turn" && wait !== "heat" && (
            <button className="button" type="button" onClick={() => void act(core.resume(id))}>
              <RotateCw size={18} aria-hidden="true" />Try now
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
            : files.some((file) => file.folder)
              ? "A folder is only saved when all of it has arrived. What has been transferred so far is deleted."
              : "Files that are already complete stay. Everything else has to be transferred again from the beginning."}</p>
        </Sheet>
      )}
    </article>
  );
}
