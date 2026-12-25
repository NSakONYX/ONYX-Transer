import { SavedTransferControls } from "./SavedTransferControls";
import { formatBytes, formatFiles, formatFilesDone } from "../../services/format";
import { shownInFeed } from "../../services/transfers";
import type { BackendView, Peer, ResumeEntry } from "../../types/backend";

function PartialTransfer({ item, peer, online }: { item: ResumeEntry; peer: string; online: boolean }) {
  const kind = item.file_count === null ? "file" : "folder";
  const files = item.file_count === null ? "" : `${formatFiles(item.file_count)} · `;
  const saved = item.file_count === null ? "" : `${formatFilesDone(item.files_done, item.file_count)} · `;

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
      <SavedTransferControls item={item} online={online} />
    </li>
  );
}

export function PartialTransfers({ view, peers }: { view: BackendView; peers: Peer[] }) {
  const elsewhere = shownInFeed(view.snapshot);
  const items = view.snapshot?.resume_entries.filter((item) => !elsewhere.has(item.id)) ?? [];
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
