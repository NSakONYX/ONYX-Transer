import { useState } from "react";
import { ChevronRight, Link2, Network, Send, Smartphone, Trash2 } from "lucide-react";
import { PageHeader } from "../components/Brand.tsx";
import { ConnectSheet } from "../components/ConnectSheet.tsx";
import { Badge, DeviceRow } from "../components/DeviceRow.tsx";
import { Fingerprint } from "../components/Fingerprint.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Device } from "../services/core.ts";
import { availability } from "../services/transfers.ts";

function DeviceSheet({ device, onClose, onSend }: { device: Device; onClose: () => void; onSend: () => void }) {
  const { state, searching, act } = useCore();
  const [removing, setRemoving] = useState(false);
  const { label, tone } = availability(device, searching);
  const busy = state.transfers.some(({ peer_id, status }) => peer_id === device.fingerprint
    && !["paused", "interrupted", "failed", "unsaved"].includes(status));

  if (removing) {
    return (
      <Sheet title={`Remove ${device.name}?`} onClose={() => setRemoving(false)} actions={<>
        <button className="button" type="button" onClick={() => setRemoving(false)}>Keep</button>
        <button className="button danger" type="button" onClick={() => void act(core.removeDevice(device.fingerprint)).then((removed) => removed && onClose())}>Remove</button>
      </>}>
        <p>The device can no longer send files to this phone, and you can no longer send files to it. To undo this, pair it again.</p>
        <p className="note">Remove this phone on the other device too.</p>
      </Sheet>
    );
  }
  return (
    <Sheet title={device.name} onClose={onClose} actions={<>
      <button className="button danger" type="button" disabled={busy} onClick={() => setRemoving(true)}><Trash2 size={18} aria-hidden="true" />Remove</button>
      <button className="button primary" type="button" onClick={onSend}><Send size={18} aria-hidden="true" />Send files</button>
    </>}>
      <dl className="details">
        <div><dt>Status</dt><dd><Badge tone={tone}>{label}</Badge></dd></div>
        <div><dt>Address</dt><dd>{device.address ?? "Unknown"}</dd></div>
        <div><dt>Identity</dt><dd><Fingerprint value={device.fingerprint} /></dd></div>
      </dl>
      {device.pairing_unconfirmed && <p className="note">It is unknown whether the other device has finished the pairing. If sending does not work, pair again.</p>}
      {busy && <p className="note">The device cannot be removed while a transfer with it is running.</p>}
    </Sheet>
  );
}

export function DevicesPage({ onSend }: { onSend: (fingerprint: string) => void }) {
  const { state, act } = useCore();
  const [shown, setShown] = useState<string>();
  const [connecting, setConnecting] = useState(false);
  const [pairing, setPairing] = useState("");
  const { device: own, settings, devices, receiver } = state;
  const paired = devices.filter((device) => device.paired);
  const nearby = devices.filter((device) => !device.paired && device.online);
  const details = paired.find((device) => device.fingerprint === shown);

  async function pair(fingerprint: string) {
    setPairing(fingerprint);
    await act(core.pair(fingerprint));
    setPairing("");
  }

  return (
    <>
      <PageHeader title="Devices" />
      <section>
        <div className="section-heading"><h2>Paired</h2></div>
        {paired.length ? (
          <div className="card list">
            {paired.map((device) => (
              <DeviceRow key={device.fingerprint} device={device} onPress={() => setShown(device.fingerprint)}>
                <ChevronRight className="muted" size={20} aria-hidden="true" />
              </DeviceRow>
            ))}
          </div>
        ) : <p className="card note">No paired devices yet. Pair your computer below. You confirm it once with a code.</p>}
      </section>

      <section>
        <div className="section-heading"><h2>In this network</h2></div>
        <div className="card list">
          {nearby.map((device) => (
            <div className="row" key={device.fingerprint}>
              <span className="row-icon"><Link2 size={20} aria-hidden="true" /></span>
              <span className="row-text">
                <strong>{device.name}</strong>
                <small>{device.pairing_available === false ? "Does not accept pairing" : device.address}</small>
              </span>
              <button className="button primary small" type="button" disabled={device.pairing_available === false || pairing !== ""}
                aria-label={`Pair ${device.name}`} onClick={() => void pair(device.fingerprint)}>Pair</button>
            </div>
          ))}
          {!nearby.length && <p className="note row">{!own.addresses.length
            ? "Connect this phone to the same Wi-Fi as your computer."
            : settings.automatic_discovery
              ? "Looking for new devices. Open ONYX Transfer on your computer."
              : "Automatic discovery is turned off in the settings."}</p>}
          <button className="row" type="button" onClick={() => setConnecting(true)}>
            <span className="row-icon"><Network size={20} aria-hidden="true" /></span>
            <span className="row-text"><strong>Connect by IP</strong><small>If a device does not appear here</small></span>
            <ChevronRight className="muted" size={20} aria-hidden="true" />
          </button>
        </div>
      </section>

      <section>
        <div className="section-heading"><h2>This phone</h2></div>
        <div className="card">
          <div className="transfer-heading">
            <span className="row-icon"><Smartphone size={20} aria-hidden="true" /></span>
            <div className="row-text">
              <strong>{own.name}</strong>
              <Badge tone={receiver.running ? "good" : "warn"}>
                {receiver.running ? "Ready to receive" : !own.addresses.length ? "No local network"
                  : settings.incoming_transfers ? "Not ready to receive" : "Receiving is turned off"}
              </Badge>
            </div>
          </div>
          {settings.incoming_transfers && receiver.error && <p className="error">{receiver.error}</p>}
          <dl className="details">
            <div><dt>Address</dt><dd>{own.addresses.join(", ") || "—"}</dd></div>
            <div><dt>Identity</dt><dd><Fingerprint value={own.fingerprint} /></dd></div>
          </dl>
        </div>
      </section>

      {details && <DeviceSheet device={details} onClose={() => setShown(undefined)}
        onSend={() => { setShown(undefined); onSend(details.fingerprint); }} />}
      {connecting && <ConnectSheet onClose={() => setConnecting(false)} onChoose={onSend} />}
    </>
  );
}
