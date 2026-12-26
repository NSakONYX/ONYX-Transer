import { useState } from "react";
import { ChevronRight, Link2, Network, Smartphone } from "lucide-react";
import { PageHeader } from "../components/Brand.tsx";
import { ConnectSheet } from "../components/ConnectSheet.tsx";
import { Badge, DeviceRow } from "../components/DeviceRow.tsx";
import { DeviceSheet } from "../components/DeviceSheet.tsx";
import { Fingerprint } from "../components/Fingerprint.tsx";
import { PeerRequests } from "../components/PeerRequests.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core } from "../services/core.ts";

interface DevicesPageProps {
  onSend: (fingerprint: string) => void;
  onLink: (fingerprint: string) => void;
  /** Show a request of a device. */
  onShow: (target: string) => void;
}

export function DevicesPage({ onSend, onLink, onShow }: DevicesPageProps) {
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
      <PeerRequests all onShow={onShow} />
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
                {receiver.running ? (settings.keep_receiver ? "Ready to receive, also in the background" : "Ready to receive") : !own.addresses.length ? "No local network"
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

      {details?.profile && <DeviceSheet device={details} profile={details.profile} onClose={() => setShown(undefined)}
        onSend={() => { setShown(undefined); onSend(details.fingerprint); }}
        onLink={() => onLink(details.fingerprint)} />}
      {connecting && <ConnectSheet onClose={() => setConnecting(false)} onChoose={onSend} />}
    </>
  );
}
