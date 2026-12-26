import { useState } from "react";
import { ExternalLink, Share2, Trash2 } from "lucide-react";
import { formatBytes, formatDate } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { describeFiles, statusOf, sum, toneOf } from "../services/transfers.ts";
import { Badge } from "./DeviceRow.tsx";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";
import { Direction, peerNote } from "./TransferCard.tsx";

function DetailsSheet({ transfer, onClose }: { transfer: Transfer; onClose: () => void }) {
  const { act } = useCore();
  const saved = transfer.files.flatMap((file) => file.uri ?? []);
  return (
    <Sheet title={describeFiles(transfer.files)} onClose={onClose} actions={<>
      <button className="button" type="button" onClick={() => void act(core.clearHistory(transfer.id)).then(onClose)}>
        <Trash2 size={18} aria-hidden="true" />Forget
      </button>
      {saved.length > 0 && (
        <button className="button primary" type="button" onClick={() => void act(core.shareFiles(saved))}>
          <Share2 size={18} aria-hidden="true" />Share
        </button>
      )}
    </>}>
      <dl className="details">
        <div><dt>Status</dt><dd><Badge tone={toneOf(transfer.status)}>{statusOf(transfer)}</Badge></dd></div>
        <div><dt>{transfer.direction === "send" ? "Sent to" : "Received from"}</dt><dd>{transfer.peer_name}</dd></div>
        <div><dt>Date</dt><dd>{formatDate(transfer.finished_at ?? transfer.created_at)}</dd></div>
        <div><dt>Size</dt><dd>{formatBytes(sum(transfer.files.map((file) => file.bytes)))}</dd></div>
      </dl>
      {transfer.message && <p className="note">{transfer.message}</p>}
      <FileList files={transfer.files}
        note={(file) => `${formatBytes(file.bytes)} · ${file.status === "done" ? "Verified" : "Not transferred"}`}
        action={({ uri, name }) => uri && (
          <button className="icon-button" type="button" aria-label={`Open ${name}`} onClick={() => void act(core.openFile(uri))}>
            <ExternalLink size={20} aria-hidden="true" />
          </button>
        )} />
    </Sheet>
  );
}

/** Finished transfers. Each of them opens its details. */
export function HistoryList({ history }: { history: Transfer[] }) {
  const [shown, setShown] = useState<string>();
  const details = history.find((transfer) => transfer.id === shown);
  return (
    <div className="card list">
      {history.map((transfer) => (
        <button className="row" type="button" key={transfer.id} onClick={() => setShown(transfer.id)}>
          <Direction transfer={transfer} />
          <span className="row-text">
            <strong className="file-name">{describeFiles(transfer.files)}</strong>
            <small>{peerNote(transfer)} · {formatBytes(sum(transfer.files.map((file) => file.bytes)))}</small>
            <span className="row-status">
              <Badge tone={toneOf(transfer.status)}>{statusOf(transfer)}</Badge>
              <small>{formatDate(transfer.finished_at ?? transfer.created_at)}</small>
            </span>
          </span>
        </button>
      ))}
      {details && <DetailsSheet transfer={details} onClose={() => setShown(undefined)} />}
    </div>
  );
}
