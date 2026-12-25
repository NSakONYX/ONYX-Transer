import { useState } from "react";
import { FolderOpen } from "lucide-react";
import { backendApi, describeError } from "../../services/backend";
import type { Transfer } from "../../types/backend";

/** Shows a received file or folder in the file manager. It never opens the file itself. */
export function OpenLocation({ transfer, icon = false }: { transfer: Transfer; icon?: boolean }) {
  const [opening, setOpening] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  if (transfer.direction !== "receive" || transfer.status !== "completed" || !transfer.location) return null;

  async function openLocation() {
    setOpening(true);
    setNotice(null);
    try {
      if (await backendApi.openLocation(transfer.id) === "directory") {
        setNotice(`“${transfer.filename}” was moved or deleted. Its folder was opened instead.`);
      }
    } catch (error) {
      setNotice(describeError(error));
    } finally {
      setOpening(false);
    }
  }

  return (
    <div className="open-location">
      <button className={icon ? "icon-button" : "text-button"} type="button" disabled={opening}
        title={icon ? "Open location" : transfer.location} aria-label={`Open location of ${transfer.filename}`}
        onClick={() => void openLocation()}>
        <FolderOpen size={icon ? 15 : 13} aria-hidden="true" />{!icon && "Open location"}
      </button>
      {notice && <span className="field-note" role="status">{notice}</span>}
    </div>
  );
}
