import { useState } from "react";
import { ExternalLink, FolderOpen, RotateCcw, Share2, Trash2 } from "lucide-react";
import { formatBytes, formatDate } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { describeFiles, describeTransferred, sizeOf, statusOf, toneOf, wantedFiles } from "../services/transfers.ts";
import { Badge } from "./DeviceRow.tsx";
import { FileList } from "./FileList.tsx";
import { IntegrityPanel } from "./Integrity.tsx";
import { Sheet } from "./Sheet.tsx";
import { StageBar } from "./Stages.tsx";
import { ChoiceNotes, Direction, Measurements, peerNote, UpdateNumbers } from "./TransferCard.tsx";

interface DetailsProps {
  transfer: Transfer;
  onClose: () => void;
  onResend: (transfer: Transfer) => void;
}

function DetailsSheet({ transfer, onClose, onResend }: DetailsProps) {
  const { act } = useCore();
  const { files, message, notice, measured } = transfer;
  // Android only passes on files, and not whole folders.
  const shareable = files.flatMap((file) => (file.uri && !file.folder ? file.uri : []));
  const single = files.length === 1 ? files[0] : undefined;
  const received = transfer.direction === "receive" && files.some((file) => file.status === "done");
  const places = [...new Set(files.flatMap((file) => (file.uri && file.subfolder ? file.subfolder : [])))];
  return (
    <Sheet title={transfer.direction === "send" ? "Sent transfer" : "Received transfer"} onClose={onClose} actions={<>
      <button className="button" type="button" onClick={() => onResend(transfer)}>
        <RotateCcw size={18} aria-hidden="true" />{transfer.direction === "send" ? "Send again" : "Send"}
      </button>
      {shareable.length > 0 && (
        <button className="button primary" type="button" onClick={() => void act(core.shareFiles(shareable))}>
          <Share2 size={18} aria-hidden="true" />Share
        </button>
      )}
    </>}>
      <dl className="details">
        <div><dt>Status</dt><dd><Badge tone={toneOf(transfer.status)}>{statusOf(transfer)}</Badge></dd></div>
        <div><dt>{transfer.direction === "send" ? "Sent to" : "Received from"}</dt><dd>{transfer.peer_name}{transfer.auto_accepted ? " (Auto-Accept)" : ""}</dd></div>
        <div><dt>Date</dt><dd>{formatDate(transfer.finished_at ?? transfer.created_at)}</dd></div>
        <div><dt>Size</dt><dd>{formatBytes(sizeOf(transfer))}</dd></div>
        {places.length > 0 && <div><dt>{places.length === 1 ? "Subfolder" : "Subfolders"}</dt><dd>{places.join(", ")}</dd></div>}
      </dl>
      {message && <p className="note">{message}</p>}
      {notice && <p className="note">{notice}</p>}
      <ChoiceNotes transfer={transfer} />
      {measured && <Measurements transfer={transfer} />}
      <UpdateNumbers transfer={transfer} />
      <StageBar transfer={transfer} />
      {received && <IntegrityPanel transfer={transfer} />}
      <FileList files={files}
        note={(file) => (file.status === "done" || file.status === "skipped" ? describeTransferred(file) : `${formatBytes(file.bytes)} · Not transferred`)}
        action={({ uri, name, folder }) => uri && (
          <button className="icon-button" type="button" aria-label={folder ? `Show ${name}` : `Open ${name}`}
            onClick={() => void act(folder ? core.showFolder(uri) : core.openFile(uri))}>
            {folder ? <FolderOpen size={20} aria-hidden="true" /> : <ExternalLink size={20} aria-hidden="true" />}
          </button>
        )} />
      {single?.sha256 && !single.folder && (
        <dl className="details"><div><dt>SHA-256</dt><dd><code>{single.sha256}</code></dd></div></dl>
      )}
      <button className="text-button" type="button" onClick={() => void act(core.clearHistory(transfer.id)).then(onClose)}>
        <Trash2 size={16} aria-hidden="true" />Remove from the history
      </button>
      <p className="note">This does not delete any files.</p>
    </Sheet>
  );
}

/** Finished transfers. Each of them opens its details. */
export function HistoryList({ history, onResend }: { history: Transfer[]; onResend: (transfer: Transfer) => void }) {
  const [shown, setShown] = useState<string>();
  const details = history.find((transfer) => transfer.id === shown);
  return (
    <div className="card list">
      {history.map((transfer) => (
        <button className="row" type="button" key={transfer.id} onClick={() => setShown(transfer.id)}>
          <Direction transfer={transfer} />
          <span className="row-text">
            <strong className="one-line">{describeFiles(wantedFiles(transfer))}</strong>
            <small className="one-line">{peerNote(transfer)} · {formatBytes(sizeOf(transfer))}{transfer.selected ? " · Partly accepted" : ""}</small>
            <span className="row-status">
              <Badge tone={toneOf(transfer.status)}>{statusOf(transfer)}</Badge>
              <small>{formatDate(transfer.finished_at ?? transfer.created_at)}</small>
            </span>
          </span>
        </button>
      ))}
      {details && <DetailsSheet transfer={details} onClose={() => setShown(undefined)}
        onResend={(transfer) => { setShown(undefined); onResend(transfer); }} />}
    </div>
  );
}
