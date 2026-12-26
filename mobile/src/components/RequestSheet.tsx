import { useState } from "react";
import { Check, FolderDown, TriangleAlert, X } from "lucide-react";
import { formatBytes, formatFiles } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { useCountdown } from "../hooks/useCountdown.ts";
import { core, type IncomingRequest, type SaveTarget } from "../services/core.ts";
import { describeFiles, saveTargetName, sum } from "../services/transfers.ts";
import { FileIcon, FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";
import { VersionChoice } from "./VersionChoice.tsx";

export function describeRequest({ files, folder }: IncomingRequest) {
  return folder ? `${folder.update ? "a new version of a folder" : "a folder"} with ${formatFiles(folder.files)}` : formatFiles(files.length);
}

/** The real folder. Files can only differ in its last part, which is their type. */
function describePlace(target: SaveTarget, files: IncomingRequest["files"]) {
  const folders = [...new Set(files.map(({ subfolder }) => subfolder))].map((folder) => folder.split("/").filter(Boolean));
  const [first = []] = folders;
  const parts = folders.length > 1 ? first.slice(0, -1) : first;
  const types = folders.length > 1 ? folders.map((folder) => folder[folder.length - 1] ?? "") : [];
  return { folder: [saveTargetName(target), ...parts].join(" / "), types };
}

interface ChoiceProps {
  files: IncomingRequest["files"];
  /** The positions of the files that are wanted. */
  chosen: Set<number>;
  disabled: boolean;
  onChange: (chosen: Set<number>) => void;
}

/** Every file with a check mark. The list has at most 256 entries. */
function FileChoice({ files, chosen, disabled, onChange }: ChoiceProps) {
  const toggle = (index: number) => {
    const next = new Set(chosen);
    if (!next.delete(index)) next.add(index);
    onChange(next);
  };
  return (
    <div>
      <div className="choice-bar">
        <span role="status">{chosen.size} of {formatFiles(files.length)} · {formatBytes(sum([...chosen].map((index) => files[index]?.bytes ?? 0)))}</span>
        <button className="text-button" type="button" disabled={disabled || chosen.size === files.length}
          onClick={() => onChange(new Set(files.keys()))}>Select all</button>
        <button className="text-button" type="button" disabled={disabled || !chosen.size} onClick={() => onChange(new Set())}>Deselect all</button>
      </div>
      <ul className="file-choice">
        {files.map(({ name, bytes }, index) => (
          <li key={index}>
            <button type="button" role="checkbox" aria-checked={chosen.has(index)} disabled={disabled} onClick={() => toggle(index)}>
              <span className="check" aria-hidden="true">{chosen.has(index) && <Check size={15} strokeWidth={3} />}</span>
              <FileIcon name={name} />
              <span className="row-text"><span className="file-name">{name}</span><small>{formatBytes(bytes)}</small></span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Nothing is received before the user has accepted it here, or allowed it for the device. */
export function RequestSheet({ request, onClose }: { request: IncomingRequest; onClose: () => void }) {
  const { act } = useCore();
  const [answered, setAnswered] = useState(false);
  const [chosen, setChosen] = useState(() => new Set(request.files.keys()));
  // The newest version is suggested. Nothing is read before the user accepts.
  const [base, setBase] = useState(request.versions.length ? 0 : null);
  const seconds = useCountdown(request.expires_at);
  const inactive = answered || request.answered || !seconds;
  const { folder, target, taken, missing_space: missing, target_error: targetError, notice } = request;
  const items = request.files.map((file) => ({ ...file, folder }));
  const update = Boolean(folder?.update) && !request.resuming;
  const partial = request.selectable && chosen.size < request.files.length;
  const wanted = request.files.filter((_, index) => chosen.has(index));
  const place = describePlace(target, wanted);
  // A name that is taken only matters for a file that the user wants.
  const renamed = wanted.filter(({ name }) => taken.includes(name));
  const warnings = [
    // The number is for all files.
    missing && !partial && `This phone needs ${formatBytes(missing)} more free space. The files are checked in the app first and then saved, so they briefly need space twice.`,
    targetError && `The save folder is not available. The files would wait in the app until you save them. ${targetError}`,
    renamed.length > 0 && !update && `${describeFiles(renamed)} already ${renamed.length > 1 ? "exist" : "exists"}. ${folder ? "The new folder gets" : "New files get"} another name, and nothing is replaced.`,
    notice,
  ].filter((warning) => typeof warning === "string");

  async function answer(accept: boolean) {
    setAnswered(true);
    core.haptic(accept ? "confirm" : "reject");
    if (!await act(core.answer(request.id, accept, accept && partial ? [...chosen].sort((a, b) => a - b) : undefined,
      accept && update && base !== null ? base : undefined))) setAnswered(false);
    // The progress of a long transfer is useful outside of the app too.
    else if (accept) void core.requestNotifications().catch(() => false);
  }

  return (
    <Sheet title={request.resuming ? "Continue receiving?" : update ? "Update this folder?" : folder ? "Receive this folder?" : "Receive files?"} onClose={onClose} actions={<>
      <button className="button" type="button" disabled={inactive} onClick={() => void answer(false)}>
        <X size={18} aria-hidden="true" />Decline
      </button>
      <button className="button primary" type="button" disabled={inactive || !chosen.size} onClick={() => void answer(true)}>
        <Check size={18} aria-hidden="true" />{partial ? `Accept ${chosen.size || "selected"}` : "Accept"}
      </button>
    </>}>
      <p className="lead"><strong>{request.peer_name}</strong> wants to send you {describeRequest(request)} ({formatBytes(request.total_bytes)}).</p>
      {request.selectable
        ? <FileChoice files={request.files} chosen={chosen} disabled={inactive} onChange={setChosen} />
        : <FileList files={items} />}
      {partial && chosen.size > 0 && <p className="note">Only the selected files are transferred. {request.peer_name} is told how many you have accepted.</p>}
      {update && <VersionChoice request={request} value={base} disabled={inactive} onChange={setBase} />}
      {warnings.map((warning) => (
        <p className="warning" key={warning}><TriangleAlert size={18} aria-hidden="true" /><span>{warning}</span></p>
      ))}
      {wanted.length > 0 && (
        <div className="note with-icon"><FolderDown size={18} aria-hidden="true" />
          <span>Saved in {place.folder}{place.types.length > 0 && <>, sorted into <strong>{place.types.join(", ")}</strong></>}</span>
        </div>
      )}
      <p className="note" role="timer">{seconds ? `This request ends in ${seconds} s.` : "This request has ended."}</p>
    </Sheet>
  );
}
