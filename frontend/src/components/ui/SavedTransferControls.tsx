import { useRef, useState } from "react";
import { backendApi, describeError } from "../../services/backend";
import { formatFiles } from "../../services/format";
import type { ResumeEntry } from "../../types/backend";

/** Resume or discard the saved data of a transfer. */
export function SavedTransferControls({ item, online, unsent = 0 }: {
  item: ResumeEntry;
  online: boolean;
  /** Files of the same session that continue or disappear together with this one. */
  unsent?: number;
}) {
  const [confirming, setConfirming] = useState(false);
  const [working, setWorking] = useState<"resume" | "discard" | null>(null);
  const [error, setError] = useState<string>();
  const locked = useRef(false);
  const disabled = !online || item.busy || working !== null;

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
    <>
      {confirming && (
        <span className="field-note">
          Discard the saved transfer data on this device?
          {unsent > 0 && ` The ${unsent === 1 ? "unsent file" : `${formatFiles(unsent)} not sent yet`} will be removed too.`}
        </span>
      )}
      <div className="button-group">
        {confirming && (
          <button type="button" className="button" disabled={disabled}
            onClick={() => setConfirming(false)}>Keep</button>
        )}
        {item.direction === "send" && (item.source_available || item.awaiting_receipt) && !confirming && (
          <button type="button" className="button" disabled={disabled}
            onClick={() => void act("resume")}>
            {item.busy || working === "resume" ? "Resuming…" : "Resume"}
          </button>
        )}
        <button type="button" className="button" disabled={disabled}
          onClick={() => confirming ? void act("discard") : setConfirming(true)}>
          {working === "discard" ? "Discarding…" : "Discard"}
        </button>
      </div>
      {error && <p className="error-text" role="alert">{error}</p>}
    </>
  );
}
