import { ArrowLeftRight, ChevronDown, File, Send, Upload, X } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { ReceiverControl } from "../components/ui/ReceiverControl";
import { useBackend } from "../context/BackendProvider";
import { formatBytes } from "../services/format";
import type { useFileSelection } from "../hooks/useFileSelection";

function fileName(path: string) {
  const separator = path.startsWith("/") ? "/" : /[/\\]/;
  return path.split(separator).pop() || path;
}

export function TransferPage({ selection }: { selection: ReturnType<typeof useFileSelection> }) {
  const { paths, isPicking, error, pickFiles, removeFile, clearFiles } = selection;
  const { view, peers, busy, decide } = useBackend();
  const active = view.snapshot?.transfers.filter((transfer) => transfer.status === "active") ?? [];
  const requests = view.snapshot?.pending_requests ?? [];

  return (
    <>
      <header className="page-header page-header-with-controls">
        <div>
          <h1>Transfer</h1>
          <p>Prepare files to send over your local network.</p>
        </div>
        <ReceiverControl />
      </header>

      {requests.length > 0 && (
        <section className="page-section" aria-labelledby="incoming-heading">
          <div className="section-heading"><h2 id="incoming-heading">Incoming requests</h2></div>
          <ul className="live-list">
            {requests.map((request) => (
              <li className="live-row" key={request.id}>
                <div className="file-details">
                  <strong title={request.filename}>{request.filename}</strong>
                  <span title={request.peer_id}>
                    {peers?.data?.find((peer) => peer.fingerprint === request.peer_id)?.name ?? request.peer_id.slice(0, 12)}
                    {" · "}{formatBytes(request.total_bytes)}
                  </span>
                </div>
                {request.status === "responded" ? <span className="field-note">Decision submitted</span> : (
                  <div className="button-group">
                    <button className="button" type="button" disabled={busy !== null}
                      aria-label={`Reject ${request.filename}`} onClick={() => void decide(request.id, false)}>Reject</button>
                    <button className="button primary-button" type="button" disabled={busy !== null}
                      aria-label={`Accept ${request.filename}`} onClick={() => void decide(request.id, true)}>Accept</button>
                  </div>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="page-section" aria-labelledby="files-heading">
        <div className="section-heading">
          <h2 id="files-heading">Files</h2>
          {paths.length > 0 && (
            <button type="button" className="text-button" onClick={clearFiles}>Clear all</button>
          )}
        </div>
        <button type="button" className="file-picker" onClick={pickFiles} disabled={isPicking}>
          <span className="picker-icon"><Upload size={23} aria-hidden="true" /></span>
          <strong>{isPicking ? "Opening file picker…" : paths.length ? "Add files" : "Select files"}</strong>
          <span>Choose one or more files</span>
        </button>
        {error && <p className="error-text" role="alert">{error}</p>}
        {paths.length > 0 && (
          <ul className="file-list" aria-label="Selected files">
            {paths.map((path) => (
              <li key={path} className="file-row">
                <File aria-hidden="true" size={18} />
                <div className="file-details">
                  <strong title={fileName(path)}>{fileName(path)}</strong>
                  <span title={path}>{path}</span>
                </div>
                <button
                  className="icon-button"
                  type="button"
                  aria-label={`Remove ${fileName(path)}`}
                  onClick={() => removeFile(path)}
                >
                  <X size={16} aria-hidden="true" />
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="page-section destination" aria-labelledby="destination-heading">
        <h2 id="destination-heading"><label htmlFor="transfer-destination">Destination</label></h2>
        <div className="destination-controls">
          <div className="select-field">
            <select id="transfer-destination" aria-describedby="destination-help" disabled>
              <option>Select a destination</option>
            </select>
            <ChevronDown aria-hidden="true" size={16} />
          </div>
          <button className="button primary-button" type="button" aria-describedby="destination-help" disabled>
            <Send size={15} aria-hidden="true" />
            Send files
          </button>
        </div>
        <p id="destination-help" className="field-note">Sending from this screen is planned for a later stage.</p>
      </section>

      <section className="page-section separated" aria-labelledby="active-transfers-heading">
        <div className="section-heading">
          <h2 id="active-transfers-heading">Active transfers</h2>
        </div>
        {active.length ? (
          <ul className="live-list">
            {active.map((transfer) => (
              <li className="live-row transfer-row" key={transfer.id}>
                <div className="transfer-heading">
                  <strong title={transfer.filename}>{transfer.filename}</strong>
                  <span>{formatBytes(transfer.transferred_bytes)} / {formatBytes(transfer.total_bytes)}</span>
                </div>
                <progress aria-label={`Progress for ${transfer.filename}`} max={100} value={transfer.percentage} />
                <span className="field-note">
                  {transfer.direction === "receive" ? "Receiving from " : "Sending to "}{transfer.peer}
                  {" · "}{formatBytes(transfer.speed_bps)}/s
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <EmptyState icon={ArrowLeftRight} label={view.status === "connected" ? "No active transfers" : "Connect to view active transfers."} />
        )}
      </section>
    </>
  );
}
