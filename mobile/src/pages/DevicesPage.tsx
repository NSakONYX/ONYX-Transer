import { useState } from "react";
import { ChevronRight, Link2, Network, Plus, QrCode, ScanLine, Smartphone, Users } from "lucide-react";
import { PageHeader } from "../components/Brand.tsx";
import { ConnectSheet } from "../components/ConnectSheet.tsx";
import { Badge, DeviceRow } from "../components/DeviceRow.tsx";
import { DeviceSheet } from "../components/DeviceSheet.tsx";
import { Fingerprint } from "../components/Fingerprint.tsx";
import { GroupSheet } from "../components/GroupSheet.tsx";
import { PeerRequests } from "../components/PeerRequests.tsx";
import { InvitationSheet, ScanSheet } from "../components/QrSheets.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core } from "../services/core.ts";

interface DevicesPageProps {
  onSend: (recipients: string[]) => void;
  onLink: (fingerprint: string) => void;
  /** Show a request of a device. */
  onShow: (target: string) => void;
}

export function DevicesPage({ onSend, onLink, onShow }: DevicesPageProps) {
  const { state, act } = useCore();
  const [shown, setShown] = useState<string>();
  /** The group that is shown. Null is a new one. */
  const [group, setGroup] = useState<string | null>();
  const [connecting, setConnecting] = useState(false);
  const [code, setCode] = useState<"scan" | "show">();
  const [pairing, setPairing] = useState("");
  const { device: own, settings, devices, receiver, groups } = state;
  const paired = devices.filter((device) => device.paired);
  const nearby = devices.filter((device) => !device.paired && device.online);
  const details = paired.find((device) => device.fingerprint === shown);
  const shownGroup = groups.find(({ id }) => id === group);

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

      {(paired.length > 0 || groups.length > 0) && (
        <section>
          <div className="section-heading">
            <h2>Groups</h2>
            <button className="button small" type="button" onClick={() => setGroup(null)}><Plus size={16} aria-hidden="true" />New group</button>
          </div>
          {groups.length ? (
            <div className="card list">
              {groups.map(({ id, name, members }) => {
                const online = devices.filter((device) => members.includes(device.fingerprint) && device.online).length;
                return (
                  <button className="row" type="button" key={id} onClick={() => setGroup(id)}>
                    <span className="row-icon"><Users size={20} aria-hidden="true" /></span>
                    <span className="row-text">
                      <strong>{name}</strong>
                      <small>{members.length ? `${members.length} ${members.length === 1 ? "device" : "devices"} · ${online} online` : "No devices"}</small>
                    </span>
                    <ChevronRight className="muted" size={20} aria-hidden="true" />
                  </button>
                );
              })}
            </div>
          ) : <p className="card note">Put devices into a group to send to all of them at once.</p>}
        </section>
      )}

      <section>
        <div className="section-heading"><h2>Pair a device</h2></div>
        <div className="card list">
          <button className="row" type="button" onClick={() => setCode("scan")}>
            <span className="row-icon"><ScanLine size={20} aria-hidden="true" /></span>
            <span className="row-text"><strong>Scan QR code</strong><small>Your computer shows it under Devices</small></span>
            <ChevronRight className="muted" size={20} aria-hidden="true" />
          </button>
          <button className="row" type="button" onClick={() => setCode("show")}>
            <span className="row-icon"><QrCode size={20} aria-hidden="true" /></span>
            <span className="row-text"><strong>Show QR code</strong><small>For another phone with ONYX Transfer</small></span>
            <ChevronRight className="muted" size={20} aria-hidden="true" />
          </button>
        </div>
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
        onSend={() => { setShown(undefined); onSend([details.fingerprint]); }}
        onLink={() => onLink(details.fingerprint)} />}
      {code === "scan" && <ScanSheet onClose={() => setCode(undefined)} />}
      {code === "show" && <InvitationSheet onClose={() => setCode(undefined)} />}
      {connecting && <ConnectSheet onClose={() => setConnecting(false)} onChoose={(fingerprint) => onSend([fingerprint])} />}
      {(group === null || shownGroup) && <GroupSheet key={group} group={shownGroup} onClose={() => setGroup(undefined)}
        onSend={(members) => { setGroup(undefined); onSend(members); }} />}
    </>
  );
}
