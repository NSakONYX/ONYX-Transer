import { useState } from "react";
import { Send, Trash2 } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { formatBytes, formatDate, formatDuration, formatFilesDone, formatSpeed } from "../../services/format";
import { directionLabels, elapsedSeconds, historyDevice, historyStatuses, historyType } from "../../services/history";
import { ruleSummary } from "../../services/exclusions";
import { selectionNote } from "../../services/requests";
import type { HistoryItem, HistorySource, Rules } from "../../types/backend";
import { Dialog } from "./Dialog";
import { IntegrityPanel } from "./IntegrityPanel";
import { OpenLocation } from "./OpenLocation";
import { StageBar } from "./StageBar";
import { UpdateDetails } from "./UpdateDetails";

export interface Resend {
  /** Missing if the user has to choose the file or folder again. */
  path: string | null;
  peerId: string | null;
  update: boolean;
  exclusions: Rules | null;
}

/** Everything that was recorded about a transfer. Values that older versions did not measure are left out. */
export function HistoryDetails({ item, onResend, onClose }: {
  item: HistoryItem;
  onResend: (request: Resend) => void;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const { pending, error, run } = useAction();
  const [source, setSource] = useState<HistorySource | null>(null);
  const [confirming, setConfirming] = useState(false);
  const online = view.status === "connected";
  const disabled = !online || pending !== null;
  const finished = item.status !== "active" && item.status !== "paused";
  const resendable = finished && item.direction === "send" && item.source !== null;
  const elapsed = elapsedSeconds(item);
  const device = historyDevice(item);

  function again(checked: HistorySource, withPath: boolean) {
    onResend({ path: withPath ? checked.path : null, peerId: checked.peer_id, update: checked.mode === "update",
      exclusions: checked.exclusions });
  }

  async function remove() {
    if (await run("remove", () => backendApi.deleteHistoryEntry(item.id))) onClose();
  }

  return (
    <Dialog title="Transfer details" wide busy={pending === "remove"} onClose={onClose}>
      <dl className="detail-list">
        <dt>{item.file_count === null ? "File" : "Folder"}</dt><dd>{item.filename}</dd>
        <dt>Device</dt><dd>{device}{item.peer !== device && ` · ${item.peer}`}</dd>
        <dt>Direction</dt><dd>{directionLabels[item.direction]}{item.auto_accepted && " · Accepted automatically"}</dd>
        <dt>Type</dt><dd>{historyType(item)}</dd>
        <dt>Size</dt><dd>{formatBytes(item.total_bytes)}</dd>
        {item.file_count !== null && <><dt>Files</dt><dd>{formatFilesDone(item.files_done, item.file_count)}</dd></>}
        <dt>Status</dt><dd>{historyStatuses[item.status]}</dd>
        {item.error && <><dt>Error</dt><dd className="error-text">{item.error}</dd></>}
        <dt>Started</dt><dd>{formatDate(item.started_at, true)}</dd>
        {item.finished_at && <><dt>Finished</dt><dd>{formatDate(item.finished_at, true)}</dd></>}
        {elapsed !== null && <><dt>Duration</dt><dd>{formatDuration(elapsed)}</dd></>}
        {item.attempts !== null && item.attempts > 1 && <><dt>Resumed</dt>
          <dd>{item.attempts === 2 ? "Once" : `${item.attempts - 1} times`}</dd></>}
        {item.average_bps !== null && <><dt>Average speed</dt><dd>{formatSpeed(item.average_bps)}</dd></>}
        {item.peak_bps !== null && <><dt>Highest speed</dt><dd>{formatSpeed(item.peak_bps)}</dd></>}
        {item.network_bytes !== null && <><dt>Network data</dt><dd>{formatBytes(item.network_bytes)}</dd></>}
        {item.selection && <><dt>Chosen files</dt><dd>{selectionNote(item.selection, item.direction)}</dd></>}
        {item.exclusions && <><dt>Left out</dt><dd>{ruleSummary(item.exclusions)}</dd></>}
        {item.mode === "update" && <UpdateDetails summary={item.update_summary} total={item.total_bytes} />}
        {item.location && <><dt>Saved to</dt><dd>{item.location}</dd></>}
        {item.source && <><dt>Sent from</dt><dd>{item.source}</dd></>}
        {item.file_count !== null && item.status === "completed" && <><dt>SHA-256</dt><dd>Verified for every file</dd></>}
        {item.sha256 && <><dt>SHA-256</dt><dd><code>{item.sha256}</code></dd></>}
      </dl>
      {item.steps && <StageBar steps={item.steps} queued={item.queued_seconds} />}
      {item.direction === "receive" && item.status === "completed" && <IntegrityPanel item={item} />}
      {source && (
        <div className="connection-result" role="status">
          <strong>{source.available ? "Ready to send again" : "The source is not available"}</strong>
          <span>{!source.available ? "It was moved, renamed or deleted. Choose the file or folder again."
            : source.changed === true ? "It has changed since this transfer. The current version would be sent."
              : source.changed === false ? "It has the same size and modification date as before."
                : "It may have changed since this transfer. The current version would be sent."}</span>
          <span>Nothing is sent before you check the recipients and press Send.</span>
          <div className="button-group">
            <button className="button" type="button" onClick={() => again(source, false)}>Choose again</button>
            {source.available && <button className="button primary-button" type="button"
              onClick={() => again(source, true)}>Prepare transfer</button>}
          </div>
        </div>
      )}
      {error && <p className="error-text" role="alert">{error}</p>}
      {confirming && <p className="field-note" role="status">
        Remove this entry from the history and the statistics? The file itself is not touched.
      </p>}
      <div className="button-group">
        <OpenLocation transfer={item} />
        {finished && (confirming ? (
          <button className="button danger-button leading" type="button" disabled={disabled} onClick={() => void remove()}>
            {pending === "remove" ? "Removing…" : "Confirm removal"}
          </button>
        ) : (
          <button className="button leading" type="button" disabled={disabled} onClick={() => setConfirming(true)}>
            <Trash2 size={14} aria-hidden="true" /> Remove entry
          </button>
        ))}
        {resendable && !source && (
          <button className="button" type="button" disabled={disabled}
            onClick={() => void run("source", async () => setSource(await backendApi.historySource(item.id)))}>
            <Send size={14} aria-hidden="true" /> {pending === "source" ? "Checking…" : "Send again"}
          </button>
        )}
        <button className="button" type="button" disabled={pending === "remove"} onClick={onClose}>Close</button>
      </div>
    </Dialog>
  );
}
