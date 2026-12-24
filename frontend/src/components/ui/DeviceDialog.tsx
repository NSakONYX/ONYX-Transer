import { useEffect, useRef, useState } from "react";
import { Copy, Send } from "lucide-react";
import { ReceiverControl } from "./ReceiverControl";
import { useBackend } from "../../context/BackendProvider";
import { describeError } from "../../services/backend";
import type { Destination, Device, IdentityPreview, Peer } from "../../types/backend";

export function Fingerprint({ value }: { value: string }) {
  const [message, setMessage] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      setMessage("Fingerprint copied.");
    } catch {
      const field = document.createElement("textarea");
      field.value = value;
      field.readOnly = true;
      field.className = "visually-hidden";
      const focused = document.activeElement;
      (document.querySelector("dialog[open]") ?? document.body).append(field);
      field.select();
      let copied = false;
      try {
        copied = document.execCommand("copy");
      } finally {
        field.remove();
        if (focused instanceof HTMLElement) focused.focus();
        setMessage(copied ? "Fingerprint copied." : "Select the fingerprint and copy it manually.");
      }
    }
  }

  return (
    <div>
      <div className="fingerprint-line">
        <code className="fingerprint">{value}</code>
        <button className="icon-button" type="button" aria-label="Copy fingerprint" title="Copy fingerprint"
          onClick={() => void copy().catch(() => setMessage("Select the fingerprint and copy it manually."))}>
          <Copy size={16} aria-hidden="true" />
        </button>
      </div>
      {message && <p className="field-note" role="status">{message}</p>}
    </div>
  );
}

export type DeviceDialogState =
  | { kind: "pair"; identity: IdentityPreview }
  | { kind: "details" | "remove"; identity: Peer };

export function DeviceDialog({ state, candidates, authenticated, onChoose, onClose, onComplete, onRemove }: {
  state: DeviceDialogState;
  candidates: Device[];
  authenticated: boolean;
  onChoose: (destination: Destination) => void;
  onClose: () => void;
  onComplete: (message: string) => void;
  onRemove: (peer: Peer) => void;
}) {
  const { view, busy, pair, removePeer, actionError } = useBackend();
  const element = useRef<HTMLDialogElement>(null);
  const [expected, setExpected] = useState("");
  const [error, setError] = useState("");
  const { identity } = state;
  const online = view.status === "connected";
  const jobs = view.snapshot?.jobs ?? [];
  const active = jobs.filter((job) => job.status === "starting" || job.status === "running" || job.status === "stopping");
  const receiverActive = active.some((job) => job.kind === "server");
  const fingerprintMatches = expected.trim().toLowerCase() === identity.fingerprint;
  const mutating = busy === "pair" || busy === "removePeer";
  const title = state.kind === "pair" ? "Pair device" : state.kind === "remove" ? "Remove trust" : "Device details";

  useEffect(() => {
    if (element.current && !element.current.open) element.current.showModal();
  }, []);

  async function confirm() {
    if (!online || busy || active.length) return;
    setError("");
    try {
      if (state.kind === "pair" && fingerprintMatches) {
        await pair(state.identity.id, expected);
        onComplete("Device added to local trust. Pair this device on the other side as well.");
      } else if (state.kind === "remove") {
        await removePeer(identity.fingerprint);
        onComplete("Device removed from local trust.");
      }
    } catch (error) {
      setError(describeError(error));
    }
  }

  return (
    <dialog className="device-dialog" ref={element} aria-labelledby="device-dialog-title"
      onCancel={(event) => { event.preventDefault(); if (!mutating) onClose(); }}>
      <form onSubmit={(event) => { event.preventDefault(); void confirm(); }}>
        <h2 id="device-dialog-title">{title}</h2>
        <strong>{identity.name}</strong>
        <Fingerprint value={identity.fingerprint} />
        {state.kind === "pair" && (
          <>
            <p>Open This device on the other device or ask its owner through a trusted channel. Enter the full fingerprint you verify there.</p>
            <label htmlFor="verified-fingerprint">Independently verified fingerprint</label>
            <input id="verified-fingerprint" value={expected} autoComplete="off" spellCheck={false} maxLength={70}
              onChange={(event) => setExpected(event.target.value)} />
            {expected.length > 0 && !fingerprintMatches && <p className="field-note">The entered fingerprint does not match the file.</p>}
            <p>For transfers, both devices must add each other's public identities.</p>
          </>
        )}
        {state.kind === "remove" && <p>Remove this device from the local trust list? Future transfers require pairing again.</p>}
        {state.kind === "details" && (
          <>
            {identity.pairing_unconfirmed && <p className="field-note">
              This device saved trust. Check pairing on the other device before retrying.
            </p>}
            <p>Trusted on this device. {authenticated ? "TLS verified for current activity." : "Discovered addresses are unverified until a transfer authenticates over TLS."}</p>
            {candidates.length ? (
              <ul className="live-list">
                {candidates.map((candidate) => (
                  <li className="live-row" key={candidate.address}>
                    <span className="file-details">{candidate.address}</span>
                    <button className="button" type="button" disabled={!online}
                      onClick={() => onChoose({ fingerprint: identity.fingerprint, address: candidate.address })}>
                      <Send size={14} aria-hidden="true" /> Use for transfer
                    </button>
                  </li>
                ))}
              </ul>
            ) : <p className="field-note">No usable address has been discovered.</p>}
          </>
        )}
        {state.kind !== "details" && (!online || active.length > 0) && (
          <p className="field-note" role="status">{online
            ? "Wait for active jobs and stop the receiver before changing trust."
            : "Connect to the backend before changing trust."}</p>
        )}
        {state.kind !== "details" && receiverActive && <ReceiverControl />}
        {(error || actionError) && state.kind !== "details" && <p className="error-text" role="alert">{error || actionError}</p>}
        <div className="button-group">
          <button className="button" type="button" disabled={mutating} onClick={onClose}>
            {state.kind === "details" ? "Close" : "Cancel"}
          </button>
          {state.kind === "details" ? (
            <button className="button" type="button" onClick={() => onRemove(identity)}>Remove trust</button>
          ) : (
            <button className="button primary-button" type="submit"
              disabled={!online || busy !== null || active.length > 0 || (state.kind === "pair" && !fingerprintMatches)}>
              {mutating ? "Saving…" : state.kind === "pair" ? "Pair device" : "Remove trust"}
            </button>
          )}
        </div>
      </form>
    </dialog>
  );
}
