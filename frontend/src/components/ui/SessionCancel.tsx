import { useId, useRef, useState } from "react";
import { backendApi, describeError } from "../../services/backend";
import type { TransferSession } from "../../types/backend";

export function SessionCancel({ session, online }: { session: TransferSession; online: boolean }) {
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string>();
  const locked = useRef(false);
  const scopeId = useId();
  const cancelling = submitting || session.cancel_requested;

  async function cancel() {
    if (locked.current || session.cancel_requested || !online) return;
    locked.current = true;
    setSubmitting(true);
    setError(undefined);
    try {
      await backendApi.cancelSession(session.id);
    } catch (reason) {
      locked.current = false;
      setSubmitting(false);
      setError(describeError(reason));
    }
  }

  return (
    <div className="session-cancel">
      {session.file_count > 1 && (
        <span className="field-note" id={scopeId}>
          Cancel stops all remaining files in this {session.file_count}-file session.
        </span>
      )}
      <button className="button" type="button" disabled={!online || cancelling}
        aria-describedby={session.file_count > 1 ? scopeId : undefined} onClick={() => void cancel()}>
        {cancelling ? <span role="status">Cancelling…</span> : "Cancel"}
      </button>
      {error && !session.cancel_requested && <p className="error-text" role="alert">{error}</p>}
    </div>
  );
}
