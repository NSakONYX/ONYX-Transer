import { useEffect, useRef, useState } from "react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { useDeviceNames } from "../../hooks/useDevices";
import { backendApi } from "../../services/backend";
import type { DirectConnection } from "../../types/backend";
import { Dialog } from "./Dialog";
import { Fingerprint } from "./Fingerprint";

const headings: Record<DirectConnection["status"], string> = {
  connecting: "Connecting…",
  paired: "Paired device found",
  unknown: "Unknown device found",
  mismatch: "A different device answers here",
  unavailable: "Device not available",
  older: "Unsupported version or settings",
  self: "This is your own device",
  cancelled: "The attempt was cancelled",
};

/** Finds a device by its address. The address itself never establishes trust. */
export function ConnectDialog({ initial = "", expected, onUse, onClose }: {
  initial?: string;
  /** The paired device that the user wants to reach. */
  expected?: string;
  onUse: (fingerprint: string) => void;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const names = useDeviceNames();
  const [address, setAddress] = useState(initial);
  const [attempt, setAttempt] = useState<string | null>(null);
  const { pending, error, setError, run } = useAction();
  const online = view.status === "connected";
  const reported = view.snapshot?.connection;
  const result = online && attempt && reported?.id === attempt ? reported : null;
  // The state can arrive a moment after the answer.
  const connecting = pending === "connect" || (online && attempt !== null && (!result || result.status === "connecting"));
  const pairable = result?.status === "unknown" || result?.status === "mismatch" ? result : null;
  const name = result?.fingerprint ? names.get(result.fingerprint) ?? result.name : null;
  const pairing = view.snapshot?.pairing.sessions.some((session) => session.role === "initiator");

  // An attempt that nobody sees any more has no use.
  const started = useRef(false);
  started.current = attempt !== null;
  useEffect(() => () => {
    if (started.current) void backendApi.dismissConnection().catch(() => undefined);
  }, []);

  function connect() {
    if (connecting || !address.trim()) return;
    setAttempt(null);
    void run("connect", async () => setAttempt(await backendApi.connectByIp(address, expected)));
  }

  async function pair({ fingerprint, endpoint }: DirectConnection) {
    if (fingerprint && endpoint && await run("pair", () => backendApi.startLanPairing(fingerprint, endpoint))) onClose();
  }

  return (
    <Dialog title="Connect by IP" busy={pending === "pair"} onClose={onClose} onSubmit={connect}>
      <p className="field-note">Enter the local address of a device that runs ONYX Transfer. Its identity is verified as usual,
        and an unknown device has to be paired first.</p>
      <label htmlFor="direct-address">Local IP address</label>
      <input id="direct-address" value={address} placeholder="192.168.1.20" autoComplete="off" spellCheck={false}
        data-autofocus maxLength={64} disabled={connecting} aria-invalid={Boolean(error)}
        onChange={(event) => { setAddress(event.target.value); setAttempt(null); setError(""); }} />
      {error && <p className="error-text" role="alert">{error}</p>}
      {connecting && (
        <div className="connection-result" role="status">
          <strong>{headings.connecting}</strong>
          <progress aria-label="Connecting" />
        </div>
      )}
      {result && result.status !== "connecting" && (
        <div className="connection-result" data-status={result.status} role={result.status === "mismatch" ? "alert" : "status"}>
          <strong>{headings[result.status]}</strong>
          {name && <span>{name}{result.status === "paired" ? " · Identity verified" : " · Name not verified"}</span>}
          {result.message && <span>{result.message}</span>}
          {pairable?.fingerprint && <>
            <span>Compare the fingerprint, or pair with a one-time code that the other device shows.</span>
            <Fingerprint value={pairable.fingerprint} />
          </>}
        </div>
      )}
      <div className="button-group">
        {connecting && attempt ? (
          <button className="button" type="button" disabled={pending !== null}
            onClick={() => void run("cancel", backendApi.cancelConnection)}>Cancel attempt</button>
        ) : <button className="button" type="button" disabled={pending === "pair"} onClick={onClose}>Close</button>}
        {result?.status === "paired" && result.fingerprint && (
          <button className="button primary-button" type="button" onClick={() => { onUse(result.fingerprint ?? ""); }}>Use for transfer</button>
        )}
        {pairable && (
          <button className="button primary-button" type="button" disabled={pending !== null || pairing}
            onClick={() => void pair(pairable)}>{pending === "pair" ? "Starting…" : "Pair device"}</button>
        )}
        {result?.status !== "paired" && !pairable && (
          <button className="button primary-button" type="submit" disabled={!online || connecting || !address.trim()}>
            {connecting ? "Connecting…" : attempt ? "Try again" : "Connect"}
          </button>
        )}
      </div>
    </Dialog>
  );
}
