import { useState } from "react";
import { useBackend } from "../../context/BackendProvider";
import { describeError } from "../../services/backend";
import type { IdentityPreview, Peer } from "../../types/backend";
import { Dialog } from "./Dialog";
import { Fingerprint } from "./Fingerprint";

export type DeviceDialogState =
  | { kind: "pair"; identity: IdentityPreview }
  | { kind: "remove"; identity: Peer };

/** Adds or removes local trust. Both need an explicit confirmation. */
export function DeviceDialog({ state, onClose, onComplete }: {
  state: DeviceDialogState;
  onClose: () => void;
  onComplete: (message: string) => void;
}) {
  const { view, busy, pair, removePeer, actionError } = useBackend();
  const [expected, setExpected] = useState("");
  const [error, setError] = useState("");
  const { identity } = state;
  const removing = state.kind === "remove";
  const online = view.status === "connected";
  // Adding trust leaves running transfers alone. Removing it waits for them.
  const transferring = removing && Boolean(view.snapshot?.sessions.length
    || view.snapshot?.jobs.some((job) => job.kind === "send" && (job.status === "starting" || job.status === "running")));
  const fingerprintMatches = expected.trim().toLowerCase() === identity.fingerprint;
  const mutating = busy === "pair" || busy === "removePeer";

  async function confirm() {
    if (!online || busy || transferring) return;
    setError("");
    try {
      if (state.kind === "remove") {
        await removePeer(identity.fingerprint);
        onComplete("Device removed from local trust.");
      } else if (fingerprintMatches) {
        await pair(state.identity.id, expected);
        onComplete("Device added to local trust. Pair this device on the other side as well.");
      }
    } catch (reason) {
      setError(describeError(reason));
    }
  }

  return (
    <Dialog title={removing ? "Remove trust" : "Pair device"} busy={mutating} onClose={onClose} onSubmit={() => void confirm()}>
      <strong>{identity.name}</strong>
      <Fingerprint value={identity.fingerprint} />
      {removing ? (
        <p>Remove this device from the local trust list? Its settings, its Auto-Accept rule and its place in groups are
          removed as well. Future transfers require pairing again. Received files and the history stay.</p>
      ) : (
        <>
          <p>Open This device on the other device or ask its owner through a trusted channel. Enter the full fingerprint you verify there.</p>
          <label htmlFor="verified-fingerprint">Independently verified fingerprint</label>
          <input id="verified-fingerprint" className="fingerprint-field" value={expected} autoComplete="off" spellCheck={false} maxLength={70}
            onChange={(event) => setExpected(event.target.value)} />
          {expected.length > 0 && !fingerprintMatches && <p className="field-note">The entered fingerprint does not match the file.</p>}
          <p>For transfers, both devices must add each other's public identities.</p>
        </>
      )}
      {(!online || transferring) && (
        <p className="field-note" role="status">{online
          ? "Wait for active transfers to finish before removing trust."
          : "Connect to the backend before changing trust."}</p>
      )}
      {(error || actionError) && <p className="error-text" role="alert">{error || actionError}</p>}
      <div className="button-group">
        <button className="button" type="button" disabled={mutating} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit"
          disabled={!online || busy !== null || transferring || (!removing && !fingerprintMatches)}>
          {mutating ? "Saving…" : removing ? "Remove trust" : "Pair device"}
        </button>
      </div>
    </Dialog>
  );
}
