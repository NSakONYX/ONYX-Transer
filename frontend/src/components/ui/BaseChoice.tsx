import { useEffect, useId, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { backendApi, describeError } from "../../services/backend";
import { formatBytes, formatDate, formatFiles } from "../../services/format";
import type { FolderVersion, IncomingRequest } from "../../types/backend";

/** The folder to compare with, or null to receive the whole folder. It is undefined until the versions are known. */
export type Base = string | null | undefined;

/** Lets the receiver choose which local folder a Smart Folder Update may read. */
export function BaseChoice({ request, value, disabled, onChange }: {
  request: IncomingRequest;
  value: Base;
  disabled: boolean;
  onChange: (base: string | null) => void;
}) {
  const name = useId();
  const [versions, setVersions] = useState<FolderVersion[] | null>(null);
  const [other, setOther] = useState<string | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    let current = true;
    void backendApi.folderVersions(request.id).then((found) => {
      if (!current) return;
      setVersions(found);
      // The newest version is suggested. Nothing is read before the user accepts.
      onChange(found[0]?.path ?? null);
    }, (reason: unknown) => {
      if (!current) return;
      setVersions([]);
      setError(describeError(reason));
      onChange(null);
    });
    return () => { current = false; };
    // The versions belong to the request and are read once.
  }, [request.id]);

  async function browse() {
    try {
      const directory = await open({ directory: true, multiple: false, title: "Choose the earlier version of the folder",
        defaultPath: request.receive_directory ?? undefined });
      if (directory === null) return;
      setOther(directory);
      setError("");
      onChange(directory);
    } catch (reason) {
      setError(describeError(reason));
    }
  }

  if (!versions) return <span role="status">Looking for earlier versions…</span>;
  return (
    <fieldset className="base-choice" disabled={disabled}>
      <legend>Compare with an earlier version</legend>
      {versions.map((version) => (
        <label key={version.path}>
          <input type="radio" name={name} checked={value === version.path} onChange={() => onChange(version.path)} />
          <span><strong title={version.path}>{version.path}</strong>
            <span>{[version.received_at && `Received ${formatDate(version.received_at)}`,
              version.file_count !== null && formatFiles(version.file_count), formatBytes(version.total_bytes)]
              .filter(Boolean).join(" · ")}</span></span>
        </label>
      ))}
      {other && !versions.some((version) => version.path === other) && (
        <label>
          <input type="radio" name={name} checked={value === other} onChange={() => onChange(other)} />
          <span><strong title={other}>{other}</strong><span>Chosen folder</span></span>
        </label>
      )}
      <label>
        <input type="radio" name={name} checked={value === null} onChange={() => onChange(null)} />
        <span><strong>Receive the whole folder</strong>
          <span>{versions.length ? "Transfers all files again" : "No earlier version of this folder was received from this device"}</span></span>
      </label>
      <button className="text-button" type="button" onClick={() => void browse()}>Choose another folder…</button>
      <span className="field-note">The chosen folder is only read. Identical files are copied from it into a new folder.</span>
      {error && <span className="error-text" role="alert">{error}</span>}
    </fieldset>
  );
}
