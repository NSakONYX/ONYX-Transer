import { memo } from "react";
import { ChevronDown, File, RefreshCw, Send, Upload, X } from "lucide-react";
import { ReceiverControl } from "../components/ui/ReceiverControl";
import { TransferFeed } from "../components/ui/TransferFeed";
import { PartialTransfers } from "../components/ui/PartialTransfers";
import { useBackend } from "../context/BackendProvider";
import { formatBytes } from "../services/format";
import { findDestination, groupDiscovered, localCandidates, sendBlocker } from "../services/transfers";
import type { Destination } from "../types/backend";
import type { useFileSelection } from "../hooks/useFileSelection";

type Selection = ReturnType<typeof useFileSelection>;
type FileQueueProps = Pick<Selection, "files" | "activity" | "dragging" | "error" | "pickFiles" | "remove" | "clear">;

// Progress snapshots can arrive while the user is managing a large selection.
const FileQueue = memo(function FileQueue({ files, activity, dragging, error, pickFiles, remove, clear }: FileQueueProps) {
  const total = files.reduce((bytes, file) => bytes + (file.bytes ?? 0), 0);
  const unknownSize = files.some((file) => file.bytes === null);
  return (
    <section className="page-section" aria-labelledby="files-heading">
      <div className="section-heading">
        <h2 id="files-heading">Files</h2>
        {files.length > 0 && (
          <button type="button" className="text-button" onClick={clear} disabled={activity !== null}>Clear all</button>
        )}
      </div>
      <button type="button" className="file-picker" data-dragging={dragging}
        onClick={() => void pickFiles()} disabled={activity !== null}>
        <span className="picker-icon"><Upload size={23} aria-hidden="true" /></span>
        <strong>{activity === "select" ? "Selecting files…" : files.length ? "Add files" : "Select files"}</strong>
        <span>Choose or drop files</span>
      </button>
      {error && <p className="error-text" role="alert">{error}</p>}
      {files.length > 0 && (
        <>
          <ul className="file-list" aria-label="Selected files">
            {files.map((file) => (
              <li key={file.id} className="file-row">
                <File aria-hidden="true" size={18} />
                <div className="file-details">
                  <strong title={file.name}>{file.name}</strong>
                  <span title={file.path}>{file.path}</span>
                  {file.error && <span className="error-text" title={file.error}>{file.error}</span>}
                </div>
                <span className="field-note">{formatBytes(file.bytes)}</span>
                <button className="icon-button" type="button" title={file.path} disabled={activity !== null}
                  aria-label={`Remove ${file.name}`} onClick={() => remove(file.id)}>
                  <X size={16} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
          <p className="field-note">{files.length} {files.length === 1 ? "file" : "files"} · {formatBytes(total)}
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
  const { files, activity, dragging, error, notice, pickFiles, send, remove, clear } = selection;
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
  const blocker = sendBlocker(view.status, files, destination);
  const unpaired = peers?.data && [...groupDiscovered(devices)].filter(([id]) =>
    !trusted.some((peer) => peer.fingerprint === id));

  return (
    <>
      <header className="page-header page-header-with-controls">
        <h1>Transfer</h1>
        <ReceiverControl />
      </header>

      <FileQueue files={files} activity={activity} dragging={dragging}
        error={error} pickFiles={pickFiles} remove={remove} clear={clear} />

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
                  {peer.name} · {peer.fingerprint.slice(0, 12)} · {device ? "Address found" : "No known address"}
                </option>;
              })}
              {unpaired && unpaired.length > 0 && (
                <optgroup label="Unpaired announcements">
                  {unpaired.map(([id, reports]) => <option key={id} disabled>
                    {reports[0]?.name} · {id.slice(0, 12)}
                  </option>)}
                </optgroup>
              )}
            </select>
            <ChevronDown aria-hidden="true" size={16} />
          </div>
          <button className="button primary-button" type="button" aria-describedby="destination-help"
            disabled={Boolean(blocker) || activity !== null}
            onClick={() => void send(view.status, destination)}>
            <Send size={15} aria-hidden="true" />
            {activity === "send" ? "Submitting…" : "Send files"}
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
