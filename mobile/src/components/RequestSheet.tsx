import { useState } from "react";
import { Check, FolderDown, X } from "lucide-react";
import { formatBytes, formatFiles } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { useCountdown } from "../hooks/useCountdown.ts";
import { core, type IncomingRequest, type SaveTarget } from "../services/core.ts";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";

export function saveTargetName(target: SaveTarget) {
  return target.kind === "downloads" ? "Downloads / ONYX Transfer" : target.label;
}

/** Nothing is received before the user has accepted it here. */
export function RequestSheet({ request, onClose }: { request: IncomingRequest; onClose: () => void }) {
  const { state, act } = useCore();
  const [answered, setAnswered] = useState(false);
  const seconds = useCountdown(request.expires_at);
  const inactive = answered || request.answered || !seconds;

  async function answer(accept: boolean) {
    setAnswered(true);
    if (!await act(core.answer(request.id, accept))) setAnswered(false);
    // The progress of a long transfer is useful outside of the app too.
    else if (accept) void core.requestNotifications().catch(() => false);
  }

  return (
    <Sheet title={request.resuming ? "Continue receiving?" : "Receive files?"} onClose={onClose} actions={<>
      <button className="button" type="button" disabled={inactive} onClick={() => void answer(false)}>
        <X size={18} aria-hidden="true" />Decline
      </button>
      <button className="button primary" type="button" disabled={inactive} onClick={() => void answer(true)}>
        <Check size={18} aria-hidden="true" />Accept
      </button>
    </>}>
      <p className="lead"><strong>{request.peer_name}</strong> wants to send you {formatFiles(request.files.length)} ({formatBytes(request.total_bytes)}).</p>
      <FileList files={request.files} />
      <p className="note with-icon"><FolderDown size={18} aria-hidden="true" />Saved in {saveTargetName(state.settings.save_target)}</p>
      <p className="note" role="timer">{seconds ? `This request ends in ${seconds} s.` : "This request has ended."}</p>
    </Sheet>
  );
}
