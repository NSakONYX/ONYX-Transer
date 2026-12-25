import { useEffect, useRef, useState } from "react";
import { Download, Link2, Monitor, Radio, RefreshCw, Send, Upload } from "lucide-react";
import { DeviceDialog, Fingerprint } from "../components/ui/DeviceDialog";
import type { DeviceDialogState } from "../components/ui/DeviceDialog";
import { EmptyState } from "../components/ui/EmptyState";
import { ReceiverStatus } from "../components/ui/ReceiverStatus";
import { useBackend } from "../context/BackendProvider";
import { backendApi, describeError } from "../services/backend";
import { formatDate } from "../services/format";
import { authenticatedPeers, groupDiscovered, localAddress, localCandidates } from "../services/transfers";
import type { Destination, Peer } from "../types/backend";

export function DevicesPage({ onChoose }: { onChoose: (destination: Destination) => void }) {
  const { view, peers, busy, act, clearActionError } = useBackend();
  const [identity, setIdentity] = useState<{ connection: number; data?: Peer; error?: string } | null>(null);
  const [dialog, setDialog] = useState<DeviceDialogState | null>(null);
  const [fileBusy, setFileBusy] = useState(false);
  const fileOperation = useRef(false);
  const [notice, setNotice] = useState("");
  const [fileError, setFileError] = useState("");
  const [startingPairing, setStartingPairing] = useState(false);
  const outgoingPairing = view.snapshot?.pairing.sessions.some((session) => session.role === "initiator");
  const online = view.status === "connected";
  const connection = online ? view.connection : 0;
  const local = identity?.connection === connection ? identity : null;
  const discovery = view.snapshot?.jobs.filter((job) => job.kind === "discover").pop();
  const discovering = busy === "discover" || discovery?.status === "starting" || discovery?.status === "running";
  const devices = view.snapshot?.devices ?? [];
  const groups = groupDiscovered(devices.filter((device) => device.peer_id !== local?.data?.fingerprint));
  const trusted = peers?.data ?? [];
  const unpaired = peers?.data ? [...groups].filter(([fingerprint]) =>
    !trusted.some((peer) => peer.fingerprint === fingerprint)) : [];
  const authenticated = authenticatedPeers(view.snapshot);

  useEffect(() => {
    if (!connection) return;
    let current = true;
    void backendApi.identity().then(
      (data) => { if (current) setIdentity({ connection, data }); },
      (error: unknown) => { if (current) setIdentity({ connection, error: describeError(error) }); },
    );
    return () => { current = false; };
  }, [connection]);

  async function useIdentityFile(action: "import" | "export") {
    if (fileOperation.current) return;
    fileOperation.current = true;
    setFileBusy(true);
    setFileError("");
    setNotice("");
    clearActionError();
    try {
      if (action === "import") {
        const imported = await backendApi.importIdentity();
        if (!imported) return;
        if (imported.fingerprint === local?.data?.fingerprint) {
          setFileError("This file belongs to this device.");
        } else if (trusted.some((peer) => peer.fingerprint === imported.fingerprint)) {
          setFileError("This device is already paired. Remove trust before pairing again.");
        } else {
          setDialog({ kind: "pair", identity: imported });
        }
      } else if (await backendApi.exportIdentity()) {
        setNotice("Public identity exported.");
      }
    } catch (error) {
      setFileError(describeError(error));
    } finally {
      fileOperation.current = false;
      setFileBusy(false);
    }
  }

  function showDialog(next: DeviceDialogState) {
    clearActionError();
    setNotice("");
    setDialog(next);
  }

  async function startPairing(fingerprint: string, address: string) {
    setStartingPairing(true);
    setFileError("");
    setNotice("");
    try {
      await backendApi.startLanPairing(fingerprint, address);
    } catch (error) {
      setFileError(describeError(error));
    } finally {
      setStartingPairing(false);
    }
  }

  return (
    <>
      <header className="page-header"><h1>Devices</h1></header>
      {(fileError || notice) && <p className="connection-notice" role={fileError ? "alert" : "status"}>{fileError || notice}</p>}

      <section className="page-section" aria-labelledby="this-device-heading">
        <div className="section-heading">
          <h2 id="this-device-heading">This device</h2>
          <button className="button" type="button" disabled={!online || !local?.data || fileBusy}
            onClick={() => void useIdentityFile("export")}>
            <Download size={15} aria-hidden="true" /> Export public identity
          </button>
        </div>
        <div className="local-device">
          <div className="file-details">
            {local?.data ? (
              <>
                <strong>{view.snapshot?.settings.device_name ?? local.data.name}</strong>
                <Fingerprint key={local.data.fingerprint} value={local.data.fingerprint} />
              </>
            ) : <p className="field-note">{online ? local?.error ?? "Loading identity…" : "Connect to view this device's identity."}</p>}
          </div>
          <ReceiverStatus />
        </div>
      </section>

      <section className="page-section separated" aria-labelledby="paired-heading">
        <div className="section-heading">
          <h2 id="paired-heading">Paired devices</h2>
          <button className="button" type="button" disabled={!online || fileBusy || busy === "pair" || busy === "removePeer"}
            onClick={() => void useIdentityFile("import")}>
            <Upload size={15} aria-hidden="true" /> Import public identity
          </button>
        </div>
        {trusted.length ? (
          <ul className="live-list">
            {trusted.map((peer) => {
              const reports = groups.get(peer.fingerprint) ?? [];
              const destination = localCandidates(peer.fingerprint, devices)[0];
              const reachable = reports.length > 0 || authenticated.has(peer.fingerprint);
              return (
                <li className="live-row device-row" key={peer.fingerprint}>
                  <Monitor aria-hidden="true" size={17} />
                  <div className="file-details">
                    <strong>{peer.name}</strong>
                    <span title={peer.fingerprint}>{peer.fingerprint.slice(0, 12)} · Trusted · {reachable ? "Online" : "Offline"}</span>
                    {peer.pairing_unconfirmed && <span>Mutual pairing unconfirmed</span>}
                    {reports.length > 0 && <span>{reports.map((report) => report.address).join(", ")} · Unverified</span>}
                    {reports.length > 0 && !destination && <span>Receiver unavailable</span>}
                    {authenticated.has(peer.fingerprint) && <span>TLS verified for current activity</span>}
                  </div>
                  <div className="button-group">
                    <button className="button" type="button" aria-label={`Details for ${peer.name} ${peer.fingerprint.slice(0, 12)}`}
                      onClick={() => showDialog({ kind: "details", identity: peer })}>Details</button>
                    <button className="button" type="button" disabled={!destination}
                      onClick={() => onChoose({ fingerprint: peer.fingerprint })}>
                      <Send size={14} aria-hidden="true" /> Use for transfer
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        ) : <EmptyState icon={Monitor} label={!online ? "Connect to view paired devices." : peers?.error ?? (peers ? "No paired devices" : "Loading paired devices…")} />}
      </section>

      <section className="page-section separated" aria-labelledby="discovered-heading">
        <div className="section-heading">
          <h2 id="discovered-heading">Discovered devices</h2>
          <button className="button" type="button" disabled={!online || busy !== null || discovering}
            onClick={() => void act("discover")}>
            <RefreshCw size={15} aria-hidden="true" /> {discovering ? "Discovering…" : "Refresh devices"}
          </button>
        </div>
        {discovery?.status === "failed" && <p className="error-text" role="alert">{discovery.error ?? "Discovery failed."}</p>}
        {unpaired.length ? (
          <ul className="live-list">
            {unpaired.map(([fingerprint, reports]) => {
              const latest = reports[0];
              if (!latest) return null;
              const pairable = reports.find((report) => report.pairing_available && localAddress(report.address));
              return (
                <li className="live-row" key={fingerprint}>
                  <Radio aria-hidden="true" size={16} />
                  <div className="file-details">
                    <strong>{latest.name}</strong>
                    <span title={fingerprint}>{fingerprint.slice(0, 12)} · Unpaired · Online · Unverified announcement</span>
                    <ul className="discovered-addresses">
                      {reports.map((report) => <li key={report.address}>{report.address}{report.last_seen ? ` · ${formatDate(report.last_seen)}` : ""}</li>)}
                    </ul>
                  </div>
                  {pairable && <button className="button primary-button" type="button"
                    disabled={!online || startingPairing || outgoingPairing}
                    onClick={() => void startPairing(fingerprint, pairable.address)}>
                    <Link2 size={15} aria-hidden="true" /> Pair device
                  </button>}
                </li>
              );
            })}
          </ul>
        ) : (
          <EmptyState icon={Radio} label={!online ? "Connect to discover devices." : discovering ? "Looking for devices…" : "No unpaired devices discovered"} />
        )}
      </section>
      {dialog && (
        <DeviceDialog key={`${dialog.kind}:${dialog.identity.fingerprint}`} state={dialog}
          candidates={localCandidates(dialog.identity.fingerprint, devices)}
          authenticated={authenticated.has(dialog.identity.fingerprint)}
          onChoose={onChoose} onClose={() => setDialog(null)}
          onComplete={(message) => { setNotice(message); setDialog(null); }}
          onRemove={(peer) => showDialog({ kind: "remove", identity: peer })} />
      )}
    </>
  );
}
