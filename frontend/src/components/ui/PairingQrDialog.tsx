import { useEffect, useRef, useState } from "react";
import { useBackend } from "../../context/BackendProvider";
import { backendApi, describeError } from "../../services/backend";
import type { PairingInvitation } from "../../types/backend";
import { Dialog } from "./Dialog";
import { QrCode } from "./QrCode";

/** Shows a code that only tells a phone where this computer is and which identity it has. */
export function PairingQrDialog({ onClose }: { onClose: () => void }) {
  const { view } = useBackend();
  const [invitation, setInvitation] = useState<PairingInvitation | null>(null);
  const [error, setError] = useState("");
  const requests = (view.snapshot?.pairing.sessions ?? []).filter((session) => session.role === "receiver").map(({ id }) => id);
  const known = useRef(requests);
  // The request itself appears in the main window.
  const scanned = requests.some((id) => !known.current.includes(id));

  useEffect(() => {
    let active = true;
    void backendApi.pairingInvitation().then(
      (value) => { if (active) setInvitation(value); },
      (reason: unknown) => { if (active) setError(describeError(reason)); },
    );
    return () => { active = false; };
  }, []);

  useEffect(() => { if (scanned) onClose(); }, [scanned, onClose]);

  return (
    <Dialog title="Pair with QR code" onClose={onClose}>
      <p className="field-note">On the other device, open ONYX Transfer, go to Devices and choose <strong>Scan QR code</strong>.
        Both devices have to be in the same local network.</p>
      {error && <p className="error-text" role="alert">{error}</p>}
      {!invitation && !error && <p role="status">Creating the code…</p>}
      {invitation && <>
        <QrCode text={invitation.code} label={`Pairing code of ${invitation.name}`} />
        <p className="qr-owner"><strong>{invitation.name}</strong><span>{invitation.addresses.join(", ")}</span></p>
        <p className="field-note">The code contains only the name, the local address and the public identity of this device. After
          the scan you still accept the request here and enter the one-time code on the other device.</p>
      </>}
      <div className="button-group"><button className="button" type="button" onClick={onClose}>Close</button></div>
    </Dialog>
  );
}
