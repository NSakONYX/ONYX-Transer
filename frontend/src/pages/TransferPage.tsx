import { memo } from "react";
import { ChevronDown, File, FilePlus, Folder, FolderPlus, RefreshCw, Send, Upload, X } from "lucide-react";
import { ReceiverStatus } from "../components/ui/ReceiverStatus";
import { TransferFeed } from "../components/ui/TransferFeed";
import { PartialTransfers } from "../components/ui/PartialTransfers";
import { useBackend } from "../context/BackendProvider";
import { formatBytes, formatFiles } from "../services/format";
import { findDestination, localCandidates, sendBlocker } from "../services/transfers";
import type { Destination, SelectedFolder } from "../types/backend";
import type { useFileSelection } from "../hooks/useFileSelection";

type Selection = ReturnType<typeof useFileSelection>;
type FileQueueProps = Pick<Selection, "files" | "activity" | "dragging" | "error" | "pick" | "remove" | "clear">;

function skippedItems({ skipped, skipped_paths: paths }: SelectedFolder) {
  const rest = skipped - Math.min(skipped, 3);
  return `Skips ${skipped} ${skipped === 1 ? "link or special file" : "links or special files"}: `
    + paths.slice(0, 3).join(", ") + (rest ? ` and ${rest} more` : "");
}

// Progress snapshots can arrive while the user is managing a large selection.
const FileQueue = memo(function FileQueue({ files, activity, dragging, error, pick, remove, clear }: FileQueueProps) {
  const total = files.reduce((bytes, file) => bytes + (file.bytes ?? 0), 0);
  const unknownSize = files.some((file) => file.bytes === null);
  const folders = files.some((file) => file.folder);
  const count = files.reduce((sum, file) => sum + (file.folder ? file.folder.files : 1), 0);
  return (
    <section className="page-section" aria-labelledby="files-heading">
      <div className="section-heading">
        <h2 id="files-heading">Files and folders</h2>
        {files.length > 0 && (
          <button type="button" className="text-button" onClick={clear} disabled={activity !== null}>Clear all</button>
        )}
      </div>
      <div className="file-picker" data-dragging={dragging}>
        <span className="picker-icon"><Upload size={23} aria-hidden="true" /></span>
        <strong role="status">{activity === "select" ? "Reading the selection…" : "Drop files and folders here"}</strong>
        <div className="button-group">
          <button type="button" className="button" disabled={activity !== null} onClick={() => void pick(false)}>
            <FilePlus size={15} aria-hidden="true" /> Select files
          </button>
          <button type="button" className="button" disabled={activity !== null} onClick={() => void pick(true)}>
            <FolderPlus size={15} aria-hidden="true" /> Select folders
          </button>
        </div>
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
      {files.length > 0 && (
        <>
          <ul className="file-list" aria-label="Selected files and folders">
            {files.map((file) => (
              <li key={file.id} className="file-row">
                {file.folder ? <Folder aria-label="Folder" size={18} /> : <File aria-hidden="true" size={18} />}
                <div className="file-details">
                  <strong title={file.name}>{file.name}</strong>
                  <span title={file.path}>{file.path}</span>
                  {file.folder && file.folder.skipped > 0 && (
                    <span className="skipped-note" title={file.folder.skipped_paths.join("\n")}>{skippedItems(file.folder)}</span>
                  )}
                  {file.error && <span className="error-text" title={file.error}>{file.error}</span>}
                </div>
                <span className="field-note">
                  {file.folder && !file.error && `${formatFiles(file.folder.files)} · `}{formatBytes(file.bytes)}
                </span>
                <button className="icon-button" type="button" title={file.path} disabled={activity !== null}
                  aria-label={`Remove ${file.name}`} onClick={() => remove(file.id)}>
                  <X size={16} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
          <p className="field-note">{folders && `${files.length} ${files.length === 1 ? "item" : "items"} · `}{formatFiles(count)} · {formatBytes(total)}
            {unknownSize && " measured"}</p>
        </>
      )}
    </section>
  );
});

export function TransferPage({ selection, target, onTarget }: {
  selection: Selection;
  target: Destination | null;
  onTarget: (target: Destination | null) => void;
}) {
  const { files, activity, dragging, error, notice, pick, send, remove, clear } = selection;
  const { view, peers, busy, act } = useBackend();
  const fingerprint = target?.fingerprint ?? "";
  const devices = view.snapshot?.devices ?? [];
  const trusted = peers?.data ?? [];
  const destination = findDestination(fingerprint, devices, trusted, target?.address);
  const addresses = destination ? localCandidates(fingerprint, devices) : [];
  const online = view.status === "connected";
  const discovering = busy === "discover" || view.snapshot?.jobs.some(
    (job) => job.kind === "discover" && (job.status === "starting" || job.status === "running"),
  );
  const maxSessions = view.snapshot?.settings.max_outgoing_sessions;
  const blocker = sendBlocker(view.status, files, destination, maxSessions);

  return (
    <>
      <header className="page-header page-header-with-controls">
        <h1>Transfer</h1>
        <ReceiverStatus />
      </header>

      <FileQueue files={files} activity={activity} dragging={dragging}
        error={error} pick={pick} remove={remove} clear={clear} />

      <section className="page-section destination" aria-labelledby="destination-heading">
        <div className="section-heading">
          <h2 id="destination-heading"><label htmlFor="transfer-destination">Destination</label></h2>
          <button className="button" type="button" disabled={!online || busy !== null || discovering}
            onClick={() => void act("discover")}>
            <RefreshCw size={15} aria-hidden="true" /> {discovering ? "Discovering…" : "Refresh devices"}
          </button>
        </div>
        <div className="destination-controls">
          <div className="select-field">
            <select id="transfer-destination" aria-describedby="destination-help"
              value={trusted.some((peer) => peer.fingerprint === fingerprint) ? fingerprint : ""}
              disabled={!online || activity === "send"} onChange={(event) =>
                onTarget(event.target.value ? { fingerprint: event.target.value } : null)}>
              <option value="">Select a destination</option>
              {trusted.map((peer) => {
                const device = findDestination(peer.fingerprint, devices, trusted);
                return <option key={peer.fingerprint} value={peer.fingerprint} disabled={!device}>
                  {peer.name} · {peer.fingerprint.slice(0, 12)} · {device
                    ? device.address : devices.some((report) => report.peer_id === peer.fingerprint)
                      ? "Receiver unavailable" : "Offline"}
                </option>;
              })}
            </select>
            <ChevronDown aria-hidden="true" size={16} />
          </div>
          <button className="button primary-button" type="button" aria-describedby="destination-help"
            disabled={Boolean(blocker) || activity !== null}
            onClick={() => void send(view.status, destination, maxSessions)}>
            <Send size={15} aria-hidden="true" />
            {activity === "send" ? "Submitting…" : files.some((file) => file.folder) ? "Send" : "Send files"}
          </button>
        </div>
        {destination && (addresses.length > 1 ? (
          <div className="settings-row destination-address">
            <label htmlFor="transfer-address">Discovered address</label>
            <div className="select-field">
              <select id="transfer-address" value={destination.address} disabled={activity === "send"}
                onChange={(event) => onTarget({ fingerprint, address: event.target.value })}>
                {addresses.map((device) => <option key={device.address}>{device.address}</option>)}
              </select>
              <ChevronDown aria-hidden="true" size={16} />
            </div>
          </div>
        ) : <p className="field-note">Discovered address {destination.address}</p>)}
        <p id="destination-help" className="field-note" role="status">
          {peers?.error ?? (online && !peers ? "Loading paired devices…" : (notice || blocker))}
        </p>
      </section>

      <PartialTransfers view={view} peers={trusted} />
      <TransferFeed view={view} peers={trusted} />
    </>
  );
}
