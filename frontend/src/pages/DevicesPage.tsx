import { Monitor, Radio, RefreshCw, Link2 } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { useBackend } from "../context/BackendProvider";

export function DevicesPage() {
  const { view, peers, busy, act } = useBackend();
  const online = view.status === "connected";
  const discovering = view.snapshot?.jobs.some(
    (job) => job.kind === "discover" && (job.status === "starting" || job.status === "running"),
  );
  const devices = view.snapshot?.devices ?? [];

  return (
    <>
      <header className="page-header">
        <h1>Devices</h1>
        <p>Discover and manage devices on your local network.</p>
      </header>
      <section className="page-section" aria-labelledby="discovered-heading">
        <div className="section-heading">
          <h2 id="discovered-heading">Discovered devices</h2>
          <button className="button" type="button" disabled={!online || busy !== null || discovering}
            onClick={() => void act("discover")}>
            <RefreshCw size={15} aria-hidden="true" /> {discovering ? "Discovering…" : "Discover"}
          </button>
        </div>
        {devices.length ? (
          <ul className="live-list">
            {devices.map((device) => (
              <li className="live-row" key={device.address}>
                <Monitor aria-hidden="true" size={17} />
                <div className="file-details">
                  <strong>{device.name}</strong>
                  <span>{device.address}</span>
                </div>
                {peers?.data?.some((peer) => peer.fingerprint === device.peer_id) && <span className="row-status">Paired</span>}
              </li>
            ))}
          </ul>
        ) : (
          <EmptyState icon={Radio} label={!online ? "Connect to discover devices." : discovering ? "Looking for devices…" : "No discovered devices"} />
        )}
      </section>
      <section className="page-section separated" aria-labelledby="paired-heading">
        <div className="section-heading">
          <h2 id="paired-heading">Paired devices</h2>
          <button className="button" type="button" title="Pairing is planned for a later stage" disabled>
            <Link2 size={16} aria-hidden="true" /> Pair device
          </button>
        </div>
        {peers?.data?.length ? (
          <ul className="live-list">
            {peers.data.map((peer) => (
              <li className="live-row" key={peer.fingerprint}>
                <Monitor aria-hidden="true" size={17} />
                <div className="file-details">
                  <strong>{peer.name}</strong>
                  <span title={peer.fingerprint}>{peer.fingerprint}</span>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <EmptyState icon={Monitor} label={!online ? "Connect to view paired devices." : peers?.error ?? (peers ? "No paired devices" : "Loading paired devices…")} />
        )}
      </section>
    </>
  );
}
