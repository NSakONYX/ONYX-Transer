import { useState } from "react";
import { ListChecks, X } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useDeviceNames } from "../../hooks/useDevices";
import { selectionNote } from "../../services/requests";

/** Tells that a receiver has accepted only some of the files. */
export function PartialNotices() {
  const { view } = useBackend();
  const names = useDeviceNames();
  const [dismissed, setDismissed] = useState<string[]>([]);
  const shown = (view.snapshot?.selections ?? []).filter((item) => item.direction === "send" && !dismissed.includes(item.id));
  if (!shown.length) return null;
  return (
    <ul className="live-list partial-notices" aria-label="Partly accepted transfers">
      {[...shown].reverse().map((item) => (
        <li className="live-row" key={item.id}>
          <ListChecks size={17} aria-hidden="true" />
          <div className="file-details" role="status">
            <strong>{(item.peer_id && names.get(item.peer_id)) || "The receiver"} accepted only some files</strong>
            <span className="wrap">{selectionNote(item, "send")}</span>
            <details><summary>Files that were not sent</summary>
              <ul>{item.skipped.map((name) => <li key={name}>{name}</li>)}</ul></details>
          </div>
          <button type="button" className="icon-button" aria-label="Dismiss notice" onClick={() => setDismissed([...dismissed, item.id])}>
            <X size={15} aria-hidden="true" />
          </button>
        </li>
      ))}
    </ul>
  );
}
