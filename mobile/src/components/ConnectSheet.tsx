import { useState } from "react";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Connection } from "../services/core.ts";
import { Fingerprint } from "./Fingerprint.tsx";
import { Sheet } from "./Sheet.tsx";

const notes: Record<Connection["status"], string> = {
  connecting: "Looking for the device…",
  paired: "This device is already paired. You can send files to it.",
  unknown: "Found. Pair it to send files. The other device shows a one-time code.",
  pairing_unavailable: "Found, but it does not accept pairing requests. Turn them on there, and keep ONYX Transfer open.",
  own: "This is the address of this phone.",
  busy: "The device is busy. Try again in a moment.",
  unavailable: "No device answers. Check the address, that both devices are in the same network, and that ONYX Transfer is open there.",
};

export function ConnectSheet({ onClose, onChoose }: { onClose: () => void; onChoose: (fingerprint: string) => void }) {
  const { state, act } = useCore();
  const { connection } = state;
  const [address, setAddress] = useState(connection?.address ?? "");
  const [error, setError] = useState("");
  const connecting = connection?.status === "connecting";
  const close = () => {
    void act(core.closeConnection());
    onClose();
  };
  const fingerprint = connection?.fingerprint;

  return (
    <Sheet title="Connect by IP" onClose={close} actions={<>
      {connection?.status === "paired" && fingerprint
        ? <button className="button primary" type="button" onClick={() => { close(); onChoose(fingerprint); }}>Send files</button>
        : connection?.status === "unknown" && fingerprint
          ? <button className="button primary" type="button" onClick={() => void act(core.pair(fingerprint)).then((started) => started && onClose())}>Pair</button>
          : <button className="button primary" type="submit" form="connect-form" disabled={!address.trim() || connecting}>{connecting ? "Connecting…" : "Connect"}</button>}
    </>}>
      <form id="connect-form" onSubmit={(event) => {
        event.preventDefault();
        setError("");
        core.connect(address.trim()).catch((reason: unknown) => setError(String(reason)));
      }}>
        <label htmlFor="address">Address of the other device</label>
        <input id="address" className="field" value={address} placeholder="192.168.1.20" inputMode="decimal"
          autoComplete="off" autoCapitalize="off" spellCheck={false} enterKeyHint="go"
          onChange={(event) => {
            // The number pad of some languages has only a comma.
            setAddress(event.target.value.replaceAll(",", "."));
            setError("");
            if (connection) void act(core.closeConnection());
          }} />
        <p className="note">You find the local IPv4 address in the network settings of the computer.</p>
      </form>
      {error && <p className="error" role="alert">{error}</p>}
      {connection && (
        <div className="card" role="status">
          {connection.name && <strong>{connection.name}</strong>}
          <p>{notes[connection.status]}</p>
          {connection.status === "unknown" && fingerprint && <Fingerprint value={fingerprint} />}
        </div>
      )}
    </Sheet>
  );
}
