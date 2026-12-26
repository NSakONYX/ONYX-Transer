import { useState } from "react";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import type { PairedDevice } from "../../services/devices";
import { Dialog } from "./Dialog";

/** Ask a device for files. The person there chooses them. */
export function RequestFilesDialog({ device, onDone, onClose }: {
  device: PairedDevice;
  onDone: () => void;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  const { pending, error, run } = useAction();

  async function submit() {
    if (await run("request", () => backendApi.createFileRequest(device.fingerprint, text))) onDone();
  }

  return (
    <Dialog title="Request files" busy={pending !== null} onClose={onClose} onSubmit={() => void submit()}>
      <p>Ask <strong>{device.name}</strong> to send you something.</p>
      <label htmlFor="request-text">Message (optional)</label>
      <textarea id="request-text" className="text-field" rows={3} maxLength={500} value={text} data-autofocus
        placeholder="For example: the photos from Saturday" disabled={pending !== null} onChange={(event) => setText(event.target.value)} />
      <p className="field-note">
        The person there decides what to send, or declines. This computer cannot see files of the other device. The files arrive
        as a normal transfer. The request is open for 24 hours.
      </p>
      {device.unconfirmed && <p className="error-text">Confirm the pairing of this device first.</p>}
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        <button className="button" type="button" disabled={pending !== null} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={pending !== null || device.unconfirmed}>
          {pending ? "Sending…" : "Send request"}
        </button>
      </div>
    </Dialog>
  );
}
