import { memo, useId, useState } from "react";
import { ArrowDownLeft, ArrowUpRight, ChevronDown } from "lucide-react";
import { OpenLocation } from "./OpenLocation";
import { SavedTransferControls } from "./SavedTransferControls";
import { SessionControls } from "./SessionControls";
import { SpeedChart } from "./SpeedChart";
import { LiveStages, StageBar } from "./StageBar";
import { UpdateDetails } from "./UpdateDetails";
import {
  formatBytes, formatDuration, formatEta, formatFiles, formatFilesDone, formatProgress, formatSpeed, progressValue,
} from "../../services/format";
import { ruleSummary } from "../../services/exclusions";
import { selectionNote } from "../../services/requests";
import { isMoving, stepProgress, transferStatus } from "../../services/transfers";
import type { SpeedSample } from "../../services/speed";
import type { ResumeEntry, Transfer, TransferSession } from "../../types/backend";

/** Shows or hides the details of a row. */
export function DetailsButton({ open, controls, label, onToggle }: {
  open: boolean;
  controls: string;
  label: string;
  onToggle: () => void;
}) {
  return (
    <button className="text-button details-button" type="button" aria-expanded={open} aria-controls={controls}
      aria-label={`Details of ${label}`} onClick={onToggle}>
      Details <ChevronDown size={13} aria-hidden="true" />
    </button>
  );
}

/** The bar of the current step. Local copying never looks like a network transfer. */
export function StepProgress({ transfer }: { transfer: Transfer }) {
  // A finished transfer needs no bar. An interrupted one shows how far it came.
  if (transfer.awaiting_receiver || transfer.status === "completed") return null;
  const value = stepProgress(transfer);
  return <progress aria-label={`${transferStatus(transfer)}: ${transfer.filename}`} max={100}
    value={progressValue(value) ?? undefined} data-local={transfer.phase !== null} />;
}

export const TransferRow = memo(function TransferRow({ transfer, name, session, entry, unsent = 0, online, samples, showName = true }: {
  transfer: Transfer;
  /** The other device. */
  name: string;
  session: TransferSession | undefined;
  /** The saved data of a paused transfer. */
  entry: ResumeEntry | undefined;
  /** Files of the same session that have not been sent yet. */
  unsent?: number;
  online: boolean;
  samples: SpeedSample[];
  /** Several devices are listed under their own names. */
  showName?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const details = useId();
  const receiving = transfer.direction === "receive";
  const Icon = receiving ? ArrowDownLeft : ArrowUpRight;
  const moving = isMoving(transfer);
  const active = transfer.status === "active";
  const started = Date.parse(transfer.started_at);
  const ended = transfer.finished_at ? Date.parse(transfer.finished_at) : Date.now();

  return (
    <li className="live-row transfer-row">
      <div className="transfer-heading">
        <strong title={transfer.filename}>{transfer.filename}</strong>
        <span className="transfer-status" data-status={transfer.status}>{transferStatus(transfer)}</span>
      </div>
      <StepProgress transfer={transfer} />
      <div className="transfer-heading">
        {showName && <span className="transfer-peer" title={transfer.peer}>
          <Icon size={13} aria-hidden="true" /> {receiving ? "From " : "To "}{name}
        </span>}
        <span>
          {transfer.phase ? transfer.phase.total_bytes > 0
            && `${formatBytes(transfer.phase.done_bytes)} / ${formatBytes(transfer.phase.total_bytes)} on this step`
            : transfer.status === "completed" ? formatBytes(transfer.total_bytes)
              : `${formatBytes(transfer.transferred_bytes)} / ${formatBytes(transfer.total_bytes)} · ${formatProgress(transfer.percentage)}`}
        </span>
      </div>
      {transfer.error && <p className="error-text">{transfer.error}</p>}
      {unsent > 0 && <span className="field-note">{formatFiles(unsent)} of this session not sent yet</span>}
      {entry && !receiving && !entry.source_available && !entry.awaiting_receipt && (
        <span className="field-note">The source is missing or unavailable.</span>
      )}
      <div className="row-actions">
        {moving && <span className="field-note">{formatSpeed(transfer.speed_bps)} · {formatEta(transfer.eta_seconds, transfer.speed_bps)} left</span>}
        <OpenLocation transfer={transfer} />
        <DetailsButton open={open} controls={details} label={transfer.filename} onToggle={() => setOpen(!open)} />
        {session && <SessionControls session={session} online={online} />}
        {entry && <SavedTransferControls item={entry} online={online} unsent={unsent} />}
      </div>
      {open && <div className="transfer-details" id={details}>
        {active && <LiveStages transfer={transfer} />}
        <dl className="detail-list">
          <dt>{receiving ? "From" : "To"}</dt><dd>{name}{name !== transfer.peer && ` · ${transfer.peer}`}</dd>
          {moving && <><dt>Speed</dt><dd>{formatSpeed(transfer.speed_bps)}</dd>
            <dt>Time left</dt><dd>{formatEta(transfer.eta_seconds, transfer.speed_bps)}</dd></>}
          <dt>{transfer.mode === "update" ? "Complete" : "Transferred"}</dt><dd>{formatBytes(transfer.transferred_bytes)} of {formatBytes(transfer.total_bytes)}</dd>
          {transfer.file_count !== null && <><dt>Files</dt><dd>{formatFilesDone(transfer.files_done, transfer.file_count)}</dd></>}
          {Number.isFinite(ended - started) && <><dt>Duration</dt><dd>{formatDuration((ended - started) / 1000)}{active && " so far"}</dd></>}
          {transfer.peak_bps !== null && <><dt>Highest speed</dt><dd>{formatSpeed(transfer.peak_bps)}</dd></>}
          {!active && transfer.active_seconds && transfer.network_bytes !== null ? <><dt>Average speed</dt>
            <dd>{formatSpeed(transfer.network_bytes / transfer.active_seconds)}</dd></> : null}
          {!active && transfer.network_bytes !== null && <><dt>Network data</dt><dd>{formatBytes(transfer.network_bytes)}</dd></>}
          {transfer.selection && <><dt>Chosen files</dt><dd>{selectionNote(transfer.selection, transfer.direction)}</dd></>}
          {transfer.exclusions && <><dt>Left out</dt><dd>{ruleSummary(transfer.exclusions)}</dd></>}
          {transfer.auto_accepted && <><dt>Approval</dt><dd>Accepted automatically</dd></>}
          {transfer.mode === "update" && <UpdateDetails summary={transfer.update_summary} total={transfer.total_bytes} />}
          {transfer.location && <><dt>Saved to</dt><dd>{transfer.location}</dd></>}
        </dl>
        <SpeedChart samples={samples} />
        {transfer.steps && <StageBar steps={transfer.steps} queued={transfer.queued_seconds} />}
      </div>}
    </li>
  );
});
