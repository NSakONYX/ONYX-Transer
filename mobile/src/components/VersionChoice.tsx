import { useState } from "react";
import { FolderSearch } from "lucide-react";
import { formatBytes, formatDate, formatFiles } from "../../../frontend/src/services/format.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type FolderVersion, type IncomingRequest } from "../services/core.ts";
import { saveTargetName } from "../services/transfers.ts";

function describeVersion({ received_at, files, bytes, target, subfolder }: FolderVersion) {
  if (!target) return "Chosen by you";
  return [received_at && formatDate(received_at), files !== undefined && formatFiles(files), bytes !== undefined && formatBytes(bytes),
    [saveTargetName(target), ...subfolder.split("/").filter(Boolean)].join(" / ")].filter(Boolean).join(" · ");
}

interface VersionChoiceProps {
  request: IncomingRequest;
  /** The position of the version, or null for the whole folder. */
  value: number | null;
  disabled: boolean;
  onChange: (value: number | null) => void;
}

/** Lets the user choose which folder a Smart Folder Update may read. */
export function VersionChoice({ request, value, disabled, onChange }: VersionChoiceProps) {
  const { act } = useCore();
  const [picking, setPicking] = useState(false);
  const { versions } = request;
  const choices = [
    ...versions.map((version, index) => ({ index, name: version.name, note: describeVersion(version) })),
    { index: null, name: "Receive the whole folder", note: versions.length ? "Transfers all files again" : "No earlier version from this device was found" },
  ];

  async function pick() {
    setPicking(true);
    await act(core.pickVersion(request.id).then((picked) => { if (picked !== null) onChange(picked); }));
    setPicking(false);
  }

  return (
    <div>
      <h3 id="versions">Compare with an earlier version</h3>
      <ul className="file-choice" role="radiogroup" aria-labelledby="versions">
        {choices.map(({ index, name, note }) => (
          <li key={index ?? "whole"} role="presentation">
            <button type="button" role="radio" aria-checked={value === index} disabled={disabled} onClick={() => onChange(index)}>
              <span className="radio" aria-hidden="true" />
              <span className="row-text"><span className="file-name">{name}</span><small>{note}</small></span>
            </button>
          </li>
        ))}
      </ul>
      <button className="text-button" type="button" disabled={disabled || picking} onClick={() => void pick()}>
        <FolderSearch size={17} aria-hidden="true" />Choose another folder
      </button>
      <p className="note">{value === null
        ? "All files are transferred."
        : "This folder is only read. Identical files are copied from it, and only the others are transferred."} The new version is saved as a complete folder of its own, so it needs the space of the whole folder.</p>
    </div>
  );
}
