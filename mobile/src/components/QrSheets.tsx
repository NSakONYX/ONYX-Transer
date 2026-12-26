import { useEffect, useRef, useState } from "react";
import { useCore } from "../hooks/useCore.tsx";
import { useScanner } from "../hooks/useScanner.ts";
import { core } from "../services/core.ts";
import { QrCode } from "./QrCode.tsx";
import { Sheet } from "./Sheet.tsx";

/** Reads the code of another device. The usual pairing with a one-time code follows. */
export function ScanSheet({ onClose }: { onClose: () => void }) {
  const { act } = useCore();
  const video = useRef<HTMLVideoElement>(null);
  const [error, setError] = useState("");
  const { state, scanAgain } = useScanner(video, (text) => {
    core.pairWithInvitation(text).then(() => {
      core.haptic("confirm");
      onClose();
    }, (reason: unknown) => setError(String(reason)));
  });

  return (
    <Sheet title="Scan QR code" onClose={onClose} actions={<>
      <button className="button" type="button" onClick={onClose}>Cancel</button>
      {error && <button className="button primary" type="button" onClick={() => { setError(""); scanAgain(); }}>Scan again</button>}
      {state === "denied" && <button className="button primary" type="button" onClick={() => void act(core.openSystemSettings("app"))}>Open settings</button>}
    </>}>
      {state === "denied" ? <p className="card note" role="alert">ONYX Transfer may not use the camera. Allow it in the settings of Android, or find the device under “In this network” or by its address.</p>
        : state === "unavailable" ? <p className="card note" role="alert">The camera cannot be used now. You can still find the device under “In this network” or by its address.</p>
          : <>
            <p className="note">On the computer, open Devices and choose “Pair with QR code”. Then point the camera at the code.</p>
            {error ? <p className="error" role="alert">{error}</p> : (
              <div className="viewfinder" data-running={state === "running"}>
                <video ref={video} muted playsInline aria-label="Camera" />
              </div>
            )}
            <p className="note">The picture stays on this phone. A scan alone pairs nothing. You confirm the pairing on both devices.</p>
          </>}
    </Sheet>
  );
}

/** Shows the code of this phone, so that another phone can scan it. */
export function InvitationSheet({ onClose }: { onClose: () => void }) {
  const { state } = useCore();
  const { name, addresses, invitation } = state.device;
  const requests = state.pairing.sessions.length;
  const known = useRef(requests);
  // The request itself is shown instead.
  useEffect(() => { if (requests > known.current) onClose(); }, [requests, onClose]);
  return (
    <Sheet title="QR code of this phone" onClose={onClose} actions={<button className="button primary" type="button" onClick={onClose}>Done</button>}>
      {invitation ? <>
        <p className="note">On the other phone, open Devices and choose “Scan QR code”. Keep this open meanwhile.</p>
        <QrCode text={invitation} label={`Pairing code of ${name}`} />
        <p className="qr-owner"><strong>{name}</strong><small>{addresses.join(", ")}</small></p>
        <p className="note">The code contains only the name, the local address and the public identity of this phone. You still confirm the pairing on both devices.</p>
      </> : <p className="card note">{addresses.length ? "Pairing requests are turned off in the settings." : "Connect this phone to the same Wi-Fi as the other device first."}</p>}
    </Sheet>
  );
}
