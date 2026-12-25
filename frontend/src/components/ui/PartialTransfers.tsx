import { useRef, useState } from "react";
import { backendApi, describeError } from "../../services/backend";
import { formatBytes, formatFiles, formatFilesDone } from "../../services/format";
import type { BackendView, Peer, ResumeEntry } from "../../types/backend";

function PartialTransfer({ item, peer, online }: { item: ResumeEntry; peer: string; online: boolean }) {
  const [confirming, setConfirming] = useState(false);
  const [working, setWorking] = useState<"resume" | "discard" | null>(null);
  const [error, setError] = useState<string>();
  const locked = useRef(false);
  const disabled = !online || item.busy || working !== null;
  const kind = item.file_count === null ? "file" : "folder";
  const files = item.file_count === null ? "" : `${formatFiles(item.file_count)} · `;
  const saved = item.file_count === null ? "" : `${formatFilesDone(item.files_done, item.file_count)} · `;

  async function act(action: "resume" | "discard") {
    if (locked.current || disabled) return;
    locked.current = true;
    setWorking(action);
    setError(undefined);
    try {
      if (action === "resume") await backendApi.resumeTransfer(item.id);
      else await backendApi.discardTransfer(item.id);
      setConfirming(false);
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      locked.current = false;
      setWorking(null);
    }
  }

  return (
    <li className="live-row transfer-row">
      <div className="transfer-heading">
        <strong title={item.filename}>{item.filename}</strong>
        <span>{item.direction === "receive" ? "From " : "To "}{peer}</span>
      </div>
      <span className="field-note">
        {item.direction === "receive"
          ? `${saved}${formatBytes(item.offset)} / ${formatBytes(item.total_bytes)} saved. The sender can request to resume.`
          : item.source_available ? files + formatBytes(item.total_bytes)
            : item.awaiting_receipt ? `The receiver may already have the ${kind}.`
              : `Source ${kind} is missing or unavailable.`}
      </span>
      {confirming && <span className="field-note">Discard the saved transfer data on this device?</span>}
      <div className="button-group">
        {confirming && (
          <button type="button" className="button" disabled={disabled}
            onClick={() => setConfirming(false)}>Keep</button>
        )}
        {item.direction === "send" && (item.source_available || item.awaiting_receipt) && !confirming && (
          <button type="button" className="button" disabled={disabled}
            onClick={() => void act("resume")}>
            {item.busy || working === "resume" ? "Resuming…" : "Resume transfer"}
          </button>
        )}
        <button type="button" className="button" disabled={disabled}
          onClick={() => confirming ? void act("discard") : setConfirming(true)}>
          {working === "discard" ? "Discarding…" : "Discard"}
        </button>
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
    </li>
  );
}

export function PartialTransfers({ view, peers }: { view: BackendView; peers: Peer[] }) {
  const items = view.snapshot?.resume_entries ?? [];
  const error = view.snapshot?.resume_error;
  if (!items.length && !error) return null;
  const peerNames = new Map(peers.map(({ fingerprint, name }) => [fingerprint, name]));
  return (
    <section className="page-section separated" aria-labelledby="partials-heading">
      <div className="section-heading"><h2 id="partials-heading">Partial transfers</h2></div>
      {error && <p className="error-text" role="alert">{error}</p>}
      <ul className="live-list">
        {items.map((item) => <PartialTransfer key={item.id} item={item}
          peer={peerNames.get(item.peer_id) ?? item.peer_id.slice(0, 12)}
          online={view.status === "connected" && !error} />)}
      </ul>
    </section>
  );
}
