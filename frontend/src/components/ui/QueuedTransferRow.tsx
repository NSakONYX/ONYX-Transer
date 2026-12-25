import { ArrowDown, ArrowUp, ArrowUpRight, ChevronsUp } from "lucide-react";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { formatFiles } from "../../services/format";
import { queueNote } from "../../services/transfers";
import type { Priority, QueuedTransfer } from "../../types/backend";
import { Select } from "./Select";

export const priorityLabels: Record<Priority, string> = { high: "High", normal: "Normal", low: "Low" };

export function QueuedTransferRow({ item, peer, online }: { item: QueuedTransfer; peer: string; online: boolean }) {
  const { pending, error, run } = useAction();
  const disabled = !online || pending !== null;
  const queued = item.state === "queued";
  const moves = [
    { direction: "first", label: "Move to the front", icon: ChevronsUp, possible: item.can_move_up },
    { direction: "up", label: "Move up", icon: ArrowUp, possible: item.can_move_up },
    { direction: "down", label: "Move down", icon: ArrowDown, possible: item.can_move_down },
  ] as const;

  return (
    <li className="live-row transfer-row">
      <div className="transfer-heading">
        <strong title={item.filename}>{item.filename}</strong>
        <span className="transfer-status">{queued ? "Waiting" : "Paused"}</span>
      </div>
      <div className="transfer-heading">
        <span className="transfer-peer"><ArrowUpRight size={13} aria-hidden="true" /> To {peer}</span>
        <span>{item.kind === "files" && item.file_count !== null && item.file_count > 1 && `${formatFiles(item.file_count)} · `}
          {item.mode === "update" && "Smart Folder Update · "}{queueNote(item)}</span>
      </div>
      <div className="row-actions">
        {queued && <>
          <label className="inline-field">
            Priority
            <Select value={item.priority} disabled={disabled} aria-label={`Priority of ${item.filename}`}
              onChange={(event) => void run("priority", () =>
                backendApi.prioritizeQueued(item.id, event.target.value as Priority))}>
              {Object.entries(priorityLabels).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
            </Select>
          </label>
          <span className="icon-group">
            {moves.map(({ direction, label, icon: Icon, possible }) => (
              <button key={direction} type="button" className="icon-button" disabled={disabled || !possible}
                title={label} aria-label={`${label}: ${item.filename}`}
                onClick={() => void run("move", () => backendApi.moveQueued(item.id, direction))}>
                <Icon size={15} aria-hidden="true" />
              </button>
            ))}
          </span>
        </>}
        {!queued && (
          <button type="button" className="button" disabled={disabled}
            onClick={() => void run("resume", () => backendApi.resumeQueued(item.id))}>
            {pending === "resume" ? "Resuming…" : "Resume"}
          </button>
        )}
        <button type="button" className="button" disabled={disabled}
          aria-label={`Remove ${item.filename} from the queue`}
          onClick={() => void run("remove", () => backendApi.removeQueued(item.id))}>
          {pending === "remove" ? "Removing…" : "Remove"}
        </button>
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
    </li>
  );
}
