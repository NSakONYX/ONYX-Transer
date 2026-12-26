import { useState } from "react";
import { Check, FolderDown, TriangleAlert, X } from "lucide-react";
import { formatBytes, formatFiles } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { useCountdown } from "../hooks/useCountdown.ts";
import { core, type IncomingRequest, type SaveTarget } from "../services/core.ts";
import { describeFiles } from "../services/transfers.ts";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";

export function saveTargetName(target: SaveTarget) {
  return target.kind === "downloads" ? "Downloads / ONYX Transfer" : target.label;
}

export function describeRequest({ files, folder }: IncomingRequest) {
  return folder ? `a folder with ${formatFiles(folder.files)}` : formatFiles(files.length);
}

/** Nothing is received before the user has accepted it here, or allowed it for the device. */
export function RequestSheet({ request, onClose }: { request: IncomingRequest; onClose: () => void }) {
  const { act } = useCore();
  const [answered, setAnswered] = useState(false);
  const seconds = useCountdown(request.expires_at);
  const inactive = answered || request.answered || !seconds;
  const { folder, taken, missing_space: missing, target_error: targetError, notice } = request;
  const items = request.files.map((file) => ({ ...file, folder }));
  const warnings = [
    missing && `This phone needs ${formatBytes(missing)} more free space. The files are checked in the app first and then saved, so they briefly need space twice.`,
    targetError && `The save folder is not available. The files would wait in the app until you save them. ${targetError}`,
    taken.length > 0 && `${describeFiles(taken.map((name) => ({ name })))} already ${taken.length > 1 ? "exist" : "exists"}. ${folder ? "The new folder gets" : "New files get"} another name, and nothing is replaced.`,
    notice,
  ].filter((warning) => typeof warning === "string");

  async function answer(accept: boolean) {
    setAnswered(true);
    core.haptic(accept ? "confirm" : "reject");
    if (!await act(core.answer(request.id, accept))) setAnswered(false);
    // The progress of a long transfer is useful outside of the app too.
    else if (accept) void core.requestNotifications().catch(() => false);
  }

  return (
    <Sheet title={request.resuming ? "Continue receiving?" : folder ? "Receive this folder?" : "Receive files?"} onClose={onClose} actions={<>
      <button className="button" type="button" disabled={inactive} onClick={() => void answer(false)}>
        <X size={18} aria-hidden="true" />Decline
      </button>
      <button className="button primary" type="button" disabled={inactive} onClick={() => void answer(true)}>
        <Check size={18} aria-hidden="true" />Accept
      </button>
    </>}>
      <p className="lead"><strong>{request.peer_name}</strong> wants to send you {describeRequest(request)} ({formatBytes(request.total_bytes)}).</p>
      <FileList files={items} />
      {warnings.map((warning) => (
        <p className="warning" key={warning}><TriangleAlert size={18} aria-hidden="true" /><span>{warning}</span></p>
      ))}
      <p className="note with-icon"><FolderDown size={18} aria-hidden="true" />Saved in {saveTargetName(request.target)}</p>
      <p className="note" role="timer">{seconds ? `This request ends in ${seconds} s.` : "This request has ended."}</p>
    </Sheet>
  );
}
