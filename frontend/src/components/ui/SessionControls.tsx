import { useId, useRef, useState } from "react";
import { backendApi, describeError } from "../../services/backend";
import type { TransferSession } from "../../types/backend";

export function SessionControls({ session, online }: { session: TransferSession; online: boolean }) {
  const [submitted, setSubmitted] = useState({ pause: false, cancel: false });
  const [error, setError] = useState<string>();
  const locked = useRef({ pause: false, cancel: false });
  const scopeId = useId();
  const cancelling = submitted.cancel || session.cancel_requested;
  const pausing = submitted.pause || session.pause_requested;

  // A pausing session can still be cancelled. Each request stays locked until the session ends.
  async function submit(action: "pause" | "cancel") {
    if (locked.current[action] || session.cancel_requested || !online) return;
    locked.current[action] = true;
    setSubmitted((previous) => ({ ...previous, [action]: true }));
    setError(undefined);
    try {
      if (action === "pause") await backendApi.pauseSession(session.id);
      else await backendApi.cancelSession(session.id);
    } catch (reason) {
      locked.current[action] = false;
      setSubmitted((previous) => ({ ...previous, [action]: false }));
      setError(describeError(reason));
    }
  }

  return (
    <div className="session-controls">
      {session.file_count > 1 && (
        <span className="field-note" id={scopeId}>
          Cancel stops all remaining files in this {session.file_count}-file session.
        </span>
      )}
      {session.can_pause && !cancelling && (
        <button className="button" type="button" disabled={!online || pausing}
          onClick={() => void submit("pause")}>
          {pausing ? <span role="status">Pausing…</span> : "Pause"}
        </button>
      )}
      <button className="button" type="button" disabled={!online || cancelling}
        aria-describedby={session.file_count > 1 ? scopeId : undefined} onClick={() => void submit("cancel")}>
        {cancelling ? <span role="status">Cancelling…</span> : "Cancel"}
      </button>
      {error && !session.cancel_requested && <p className="error-text" role="alert">{error}</p>}
    </div>
  );
}
