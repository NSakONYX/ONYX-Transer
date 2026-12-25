import { memo } from "react";
import { File, FilePlus, Folder, FolderPlus, Monitor, RefreshCw, Send, Upload, X } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { PartialTransfers } from "../components/ui/PartialTransfers";
import { priorityLabels } from "../components/ui/QueuedTransferRow";
import { ReceiverStatus } from "../components/ui/ReceiverStatus";
import { RecipientPicker } from "../components/ui/RecipientPicker";
import { Select } from "../components/ui/Select";
import { TransferFeed } from "../components/ui/TransferFeed";
import { useBackend } from "../context/BackendProvider";
import { useDevices } from "../hooks/useDevices";
import type { SendOptions, useFileSelection } from "../hooks/useFileSelection";
import { olderNote, recipientNote } from "../services/devices";
import { formatBytes, formatFiles } from "../services/format";
import type { SpeedLog } from "../services/speed";
import { sendBlocker } from "../services/transfers";
import type { Priority, SelectedFile, SelectedFolder } from "../types/backend";

type Selection = ReturnType<typeof useFileSelection>;
type FileQueueProps = Pick<Selection, "files" | "activity" | "error" | "pick" | "remove" | "clear"> & { dragging: boolean };

function skippedItems({ skipped, skipped_paths: paths }: SelectedFolder) {
  const rest = skipped - Math.min(skipped, 3);
  return `Skips ${skipped} ${skipped === 1 ? "link or special file" : "links or special files"}: `
    + paths.slice(0, 3).join(", ") + (rest ? ` and ${rest} more` : "");
}

function measure(files: SelectedFile[]) {
  return {
    bytes: files.reduce((bytes, file) => bytes + (file.bytes ?? 0), 0),
    count: files.reduce((sum, file) => sum + (file.folder ? file.folder.files : 1), 0),
  };
}

// Progress snapshots can arrive while the user is managing a large selection.
const FileQueue = memo(function FileQueue({ files, activity, dragging, error, pick, remove, clear }: FileQueueProps) {
  const { bytes, count } = measure(files);
  const unknownSize = files.some((file) => file.bytes === null);
  const folders = files.some((file) => file.folder);
  return (
    <section className="page-section" aria-labelledby="files-heading">
      <div className="section-heading">
        <h2 id="files-heading">Files and folders</h2>
        {files.length > 0 && (
          <button type="button" className="text-button" onClick={clear} disabled={activity !== null}>Clear all</button>
        )}
      </div>
      <div className="file-picker" data-dragging={dragging} data-compact={files.length > 0}>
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
          <p className="field-note">{folders && `${files.length} ${files.length === 1 ? "item" : "items"} · `}{formatFiles(count)} · {formatBytes(bytes)}
            {unknownSize && " measured"}</p>
        </>
      )}
    </section>
  );
});

export function TransferPage({
  selection, dragging, speeds, recipients, onRecipients, options, onOptions, onSent, onDevices,
}: {
  selection: Selection;
  dragging: boolean;
  speeds: SpeedLog;
  recipients: string[];
  onRecipients: (recipients: string[]) => void;
  options: SendOptions;
  onOptions: (options: SendOptions) => void;
  onSent: () => void;
  onDevices: () => void;
}) {
  const { files, activity, error, notice, pick, send, remove, clear } = selection;
  const { view, peers, busy, act } = useBackend();
  const { devices, loaded } = useDevices();
  const online = view.status === "connected";
  const discovering = busy === "discover" || view.snapshot?.jobs.some(
    (job) => job.kind === "discover" && (job.status === "starting" || job.status === "running"),
  );
  const chosen = devices.filter((device) => recipients.includes(device.fingerprint));
  const folders = files.filter((file) => file.folder).length;
  const update = options.update && folders > 0;
  const blocker = sendBlocker(view.status, files, chosen.length);
  const { bytes, count } = measure(files);
  const names = chosen.length > 2 ? `${chosen.length} devices` : chosen.map((device) => device.name).join(" and ");
  const summary = blocker ?? [
    `${formatFiles(count)} · ${formatBytes(bytes)} to ${names}`,
    chosen.length > 1 && !update && `${formatBytes(bytes * chosen.length)} in total`,
  ].filter(Boolean).join(" · ");
  const waiting = blocker ? null : recipientNote(chosen);
  const older = update ? olderNote(chosen) : null;

  return (
    <>
      <header className="page-header page-header-with-controls">
        <h1>Transfer</h1>
        <ReceiverStatus />
      </header>

      <FileQueue files={files} activity={activity} dragging={dragging}
        error={error} pick={pick} remove={remove} clear={clear} />

      <section className="page-section" aria-labelledby="destination-heading">
        <div className="section-heading">
          <h2 id="destination-heading">Send to{chosen.length > 1 && <span className="count">{chosen.length}</span>}</h2>
          <div className="button-group">
            {chosen.length > 0 && <button type="button" className="text-button" disabled={activity === "send"}
              onClick={() => onRecipients([])}>Clear</button>}
            <button className="button" type="button" disabled={!online || busy !== null || discovering}
              onClick={() => void act("discover")}>
              <RefreshCw size={15} aria-hidden="true" /> {discovering ? "Discovering…" : "Refresh devices"}
            </button>
          </div>
        </div>
        {devices.length ? <RecipientPicker selected={recipients} disabled={!online || activity === "send"} onChange={onRecipients} />
          : loaded ? (
            <div className="empty-state">
              <Monitor aria-hidden="true" size={18} />
              <span>No paired devices</span>
              <button type="button" className="button" onClick={onDevices}>Add a device</button>
            </div>
          ) : <EmptyState icon={Monitor} label={peers?.error ?? (online ? "Loading paired devices…" : "Connect to view paired devices.")} />}

        {folders > 0 && (
          <label className="option-row">
            <input type="checkbox" className="settings-checkbox" checked={options.update} disabled={activity === "send"}
              onChange={(event) => onOptions({ ...options, update: event.target.checked })} />
            <span><strong>Smart Folder Update</strong>
              <span className="field-note">Transfers only what changed since an earlier version. The receiver chooses that
                version, which stays as it is, and gets a complete new folder.{files.length > folders && " Files are sent as usual."}</span></span>
          </label>
        )}

        <div className="send-bar">
          <label className="inline-field">
            Priority
            <Select value={options.priority ?? ""} disabled={activity === "send"}
              onChange={(event) => onOptions({ ...options, priority: (event.target.value || null) as Priority | null })}>
              <option value="">Default of the device</option>
              {Object.entries(priorityLabels).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
            </Select>
          </label>
          <p id="destination-help" className="field-note" role="status">{notice || summary}</p>
          <button className="button primary-button" type="button" aria-describedby="destination-help"
            disabled={Boolean(blocker) || activity !== null}
            onClick={() => void send(view.status, chosen.map((device) => device.fingerprint), options, onSent)}>
            <Send size={15} aria-hidden="true" />
            {activity === "send" ? "Submitting…" : chosen.length > 1 ? `Send to ${chosen.length} devices` : "Send"}
          </button>
        </div>
        {older && <p className="field-note warning-note" role="status">{older}</p>}
        {waiting && <p className="field-note" role="status">{waiting}</p>}
      </section>

      <PartialTransfers view={view} />
      <TransferFeed view={view} speeds={speeds} />
    </>
  );
}
