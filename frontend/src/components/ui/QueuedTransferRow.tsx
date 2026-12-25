import { ArrowUpRight } from "lucide-react";
import { useRef, useState } from "react";
import { backendApi, describeError } from "../../services/backend";
import { queueNote } from "../../services/transfers";
import type { QueuedTransfer } from "../../types/backend";

export function QueuedTransferRow({ item, peer, online }: { item: QueuedTransfer; peer: string; online: boolean }) {
  const [working, setWorking] = useState<"resume" | "remove" | null>(null);
  const [error, setError] = useState<string>();
  const locked = useRef(false);
  const disabled = !online || working !== null;

  async function act(action: "resume" | "remove") {
    if (locked.current || disabled) return;
    locked.current = true;
    setWorking(action);
    setError(undefined);
    try {
      if (action === "resume") await backendApi.resumeQueued(item.id);
      else await backendApi.removeQueued(item.id);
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
        <span>{item.state === "queued" ? "Queued" : "Paused"}</span>
      </div>
      <div className="transfer-heading">
        <span><ArrowUpRight size={13} aria-hidden="true" /> To {peer}</span>
        <span>{queueNote(item)}</span>
      </div>
      <div className="button-group">
        {item.state === "paused" && (
          <button type="button" className="button" disabled={disabled} onClick={() => void act("resume")}>
            {working === "resume" ? "Resuming…" : "Resume"}
          </button>
        )}
        <button type="button" className="button" disabled={disabled}
          aria-label={`Remove ${item.filename} from the queue`} onClick={() => void act("remove")}>
          {working === "remove" ? "Removing…" : "Remove"}
        </button>
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
    </li>
  );
}
