import { ArrowLeftRight, ChevronDown, File, Send, Upload, X } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import type { useFileSelection } from "../hooks/useFileSelection";

function fileName(path: string) {
  const separator = path.startsWith("/") ? "/" : /[/\\]/;
  return path.split(separator).pop() || path;
}

export function TransferPage({ selection }: { selection: ReturnType<typeof useFileSelection> }) {
  const { paths, isPicking, error, pickFiles, removeFile, clearFiles } = selection;

  return (
    <>
      <header className="page-header">
        <h1>Transfer</h1>
        <p>Prepare files to send over your local network.</p>
      </header>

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
              <option>No devices available</option>
            </select>
            <ChevronDown aria-hidden="true" size={16} />
          </div>
          <button className="button primary-button" type="button" aria-describedby="destination-help" disabled>
            <Send size={15} aria-hidden="true" />
            Send files
          </button>
        </div>
        <p id="destination-help" className="field-note">Sending is unavailable while the backend is disconnected.</p>
      </section>

      <section className="page-section separated" aria-labelledby="active-transfers-heading">
        <div className="section-heading">
          <h2 id="active-transfers-heading">Active transfers</h2>
        </div>
        <EmptyState icon={ArrowLeftRight} label="No active transfers" />
      </section>
    </>
  );
}
