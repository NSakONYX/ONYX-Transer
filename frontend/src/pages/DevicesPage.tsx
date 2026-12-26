import { useEffect, useState } from "react";
import { Activity, Download, FileInput, Link2, Monitor, Network, Pencil, Plus, QrCode, Radio, RefreshCw, Send, Star, Upload, Users } from "lucide-react";
import { AvailabilityBadge } from "../components/ui/AvailabilityBadge";
import { ConnectDialog } from "../components/ui/ConnectDialog";
import { DeviceDialog } from "../components/ui/DeviceDialog";
import type { DeviceDialogState } from "../components/ui/DeviceDialog";
import { DeviceProfileDialog } from "../components/ui/DeviceProfileDialog";
import { EmptyState } from "../components/ui/EmptyState";
import { Fingerprint } from "../components/ui/Fingerprint";
import { GroupDialog } from "../components/ui/GroupDialog";
import { LinkView } from "../components/ui/LinkView";
import { PairingQrDialog } from "../components/ui/PairingQrDialog";
import { ReceiverStatus } from "../components/ui/ReceiverStatus";
import { RequestFilesDialog } from "../components/ui/RequestFilesDialog";
import { useBackend } from "../context/BackendProvider";
import { useAction } from "../hooks/useAction";
import { useDevices } from "../hooks/useDevices";
import { backendApi, describeError } from "../services/backend";
import { groupNote, searchDevices } from "../services/devices";
import type { PairedDevice } from "../services/devices";
import { formatBytes, formatDate } from "../services/format";
import { groupDiscovered, localAddress } from "../services/transfers";
import type { DeviceGroup, Peer } from "../types/backend";

type OpenDialog =
  | { kind: "qr" }
  | { kind: "connect"; initial?: string; expected?: string }
  | { kind: "group"; group: DeviceGroup | null }
  | { kind: "request"; device: PairedDevice }
  | DeviceDialogState;

function DeviceRow({ device, over, disabled, onFavorite, onLink, onRequest, onOpen, onSend }: {
  device: PairedDevice;
  /** Files are dragged over the device. */
  over: boolean;
  disabled: boolean;
  onFavorite: () => void;
  onLink: () => void;
  onRequest: () => void;
  onOpen: () => void;
  onSend: () => void;
}) {
  const { name, realName, profile, fingerprint } = device;
  return (
    <li className="live-row device-row" data-drop-target={`device:${fingerprint}`} data-over={over}>
      <button className="icon-button favorite-button" type="button" aria-pressed={profile.favorite} disabled={disabled}
        aria-label={`Favorite: ${name}`} title={profile.favorite ? "Remove from favorites" : "Add to favorites"} onClick={onFavorite}>
        <Star size={16} aria-hidden="true" />
      </button>
      <div className="file-details">
        <strong title={name}>{name}</strong>
        <span title={fingerprint}><AvailabilityBadge value={device.availability} />
          {name !== realName && ` · ${realName}`}{device.address && ` · ${device.address}`}</span>
        {profile.auto_accept && <span className="rule-note">Auto-Accept up to {formatBytes(profile.auto_accept_limit)}</span>}
        {device.unconfirmed && <span>Mutual pairing unconfirmed</span>}
      </div>
      <div className="button-group">
        <button className="icon-button" type="button" aria-label={`ONYX Link with ${name}`} title="ONYX Link: check the connection"
          onClick={onLink}><Activity size={16} aria-hidden="true" /></button>
        <button className="icon-button" type="button" aria-label={`Request files from ${name}`} title="Request files"
          disabled={disabled} onClick={onRequest}><FileInput size={16} aria-hidden="true" /></button>
        <button className="button" type="button" aria-label={`Details of ${name} ${fingerprint.slice(0, 12)}`} onClick={onOpen}>Details</button>
        <button className="button" type="button" aria-label={`Send to ${name}`} onClick={onSend}>
          <Send size={14} aria-hidden="true" /> Send
        </button>
      </div>
    </li>
  );
}

export function DevicesPage({ dropTarget, profile, onProfile, link, onLink, onChoose }: {
  dropTarget: string | null;
  /** The device whose profile is open. */
  profile: string | null;
  onProfile: (fingerprint: string | null) => void;
  /** The device whose connection is shown instead of the list. */
  link: string | null;
  onLink: (fingerprint: string | null) => void;
  onChoose: (recipients: string[]) => void;
}) {
  const { view, peers, busy, act, clearActionError } = useBackend();
  const { devices, groups } = useDevices();
  const [identity, setIdentity] = useState<{ connection: number; data?: Peer; error?: string } | null>(null);
  const [dialog, setDialog] = useState<OpenDialog | null>(null);
  const [search, setSearch] = useState("");
  const [notice, setNotice] = useState("");
  const { pending, error, setError, run } = useAction();
  const outgoingPairing = view.snapshot?.pairing.sessions.some((session) => session.role === "initiator");
  const online = view.status === "connected";
  const connection = online ? view.connection : 0;
  const local = identity?.connection === connection ? identity : null;
  const discovery = view.snapshot?.jobs.filter((job) => job.kind === "discover").pop();
  const discovering = busy === "discover" || discovery?.status === "starting" || discovery?.status === "running";
  const discovered = groupDiscovered((view.snapshot?.devices ?? []).filter((device) => device.peer_id !== local?.data?.fingerprint));
  const unpaired = peers?.data ? [...discovered].filter(([fingerprint]) =>
    !devices.some((device) => device.fingerprint === fingerprint)) : [];
  const found = searchDevices(devices, search);
  const favorites = found.filter((device) => device.profile.favorite);
  const others = found.filter((device) => !device.profile.favorite);
  const opened = devices.find((device) => device.fingerprint === profile);
  const automatic = view.snapshot?.settings.automatic_discovery ?? true;

  useEffect(() => {
    if (!connection) return;
    let current = true;
    void backendApi.identity().then(
      (data) => { if (current) setIdentity({ connection, data }); },
      (reason: unknown) => { if (current) setIdentity({ connection, error: describeError(reason) }); },
    );
    return () => { current = false; };
  }, [connection]);

  function show(next: OpenDialog) {
    clearActionError();
    setNotice("");
    setError("");
    onProfile(null);
    setDialog(next);
  }

  function exportIdentity() {
    setNotice("");
    void run("export", async () => { if (await backendApi.exportIdentity()) setNotice("Public identity exported."); });
  }

  function importIdentity() {
    setNotice("");
    clearActionError();
    void run("import", async () => {
      const imported = await backendApi.importIdentity();
      if (!imported) return;
      if (imported.fingerprint === local?.data?.fingerprint) throw new Error("This file belongs to this device.");
      if (devices.some((device) => device.fingerprint === imported.fingerprint)) {
        throw new Error("This device is already paired. Remove trust before pairing again.");
      }
      setDialog({ kind: "pair", identity: imported });
    });
  }

  function deviceList(list: PairedDevice[]) {
    return (
      <ul className="live-list">
        {list.map((device) => (
          <DeviceRow key={device.fingerprint} device={device} disabled={!online || pending !== null}
            over={dropTarget === `device:${device.fingerprint}`}
            onFavorite={() => void run("favorite", () =>
              backendApi.changeProfile(device.fingerprint, { favorite: !device.profile.favorite }))}
            onLink={() => onLink(device.fingerprint)} onRequest={() => show({ kind: "request", device })}
            onOpen={() => { setNotice(""); setError(""); onProfile(device.fingerprint); }}
            onSend={() => onChoose([device.fingerprint])} />
        ))}
      </ul>
    );
  }

  const linked = devices.find((device) => device.fingerprint === link);
  if (linked) return <LinkView key={linked.fingerprint} device={linked} onBack={() => onLink(null)} />;

  return (
    <>
      <header className="page-header page-header-with-controls">
        <h1>Devices</h1>
        <div className="button-group">
          <button className="button" type="button" disabled={!online || busy !== null || discovering}
            onClick={() => void act("discover")}>
            <RefreshCw size={15} aria-hidden="true" /> {discovering ? "Discovering…" : "Refresh devices"}
          </button>
          <button className="button" type="button" disabled={!online} onClick={() => show({ kind: "qr" })}>
            <QrCode size={15} aria-hidden="true" /> Pair with QR code
          </button>
          <button className="button" type="button" disabled={!online} onClick={() => show({ kind: "connect" })}>
            <Network size={15} aria-hidden="true" /> Connect by IP
          </button>
        </div>
      </header>
      {(error || notice) && <p className="connection-notice" role={error ? "alert" : "status"}>{error || notice}</p>}

      <section className="page-section" aria-labelledby="this-device-heading">
        <div className="section-heading">
          <h2 id="this-device-heading">This device</h2>
          <button className="button" type="button" disabled={!online || !local?.data || pending !== null} onClick={exportIdentity}>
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

      {favorites.length > 0 && (
        <section className="page-section separated" aria-labelledby="favorites-heading">
          <div className="section-heading"><h2 id="favorites-heading">Favorites</h2></div>
          {deviceList(favorites)}
        </section>
      )}

      <section className="page-section separated" aria-labelledby="paired-heading">
        <div className="section-heading">
          <h2 id="paired-heading">Paired devices</h2>
          <div className="button-group">
            {devices.length > 4 && <input type="search" className="text-field" placeholder="Search devices" maxLength={128}
              aria-label="Search paired devices" value={search} onChange={(event) => setSearch(event.target.value)} />}
            <button className="button" type="button" disabled={!online || pending !== null || busy !== null} onClick={importIdentity}>
              <Upload size={15} aria-hidden="true" /> Import public identity
            </button>
          </div>
        </div>
        {others.length ? deviceList(others) : <EmptyState icon={Monitor} label={
          !online && !devices.length ? "Connect to view paired devices."
            : peers?.error ?? (!peers ? "Loading paired devices…"
              : search && !found.length ? "No matching devices"
                : devices.length ? "All shown devices are favorites" : "No paired devices")} />}
        {devices.length > 0 && <p className="field-note">Drop files or folders on a device or a group to prepare a transfer.</p>}
      </section>

      <section className="page-section separated" aria-labelledby="groups-heading">
        <div className="section-heading">
          <h2 id="groups-heading">Groups</h2>
          <button className="button" type="button" disabled={!online || !devices.length} onClick={() => show({ kind: "group", group: null })}>
            <Plus size={15} aria-hidden="true" /> New group
          </button>
        </div>
        {groups.length ? (
          <ul className="live-list">
            {groups.map((group) => (
              <li className="live-row device-row" key={group.id} data-drop-target={`group:${group.id}`}
                data-over={dropTarget === `group:${group.id}`}>
                <Users aria-hidden="true" size={17} />
                <div className="file-details">
                  <strong title={group.name}>{group.name}</strong>
                  <span title={devices.filter((device) => group.members.includes(device.fingerprint)).map((device) => device.name).join(", ")}>
                    {groupNote(group, devices)}</span>
                </div>
                <div className="button-group">
                  <button className="button" type="button" disabled={!online} aria-label={`Edit ${group.name}`}
                    onClick={() => show({ kind: "group", group })}><Pencil size={14} aria-hidden="true" /> Edit</button>
                  <button className="button" type="button" disabled={!group.members.length} aria-label={`Send to ${group.name}`}
                    onClick={() => onChoose(group.members)}><Send size={14} aria-hidden="true" /> Send</button>
                </div>
              </li>
            ))}
          </ul>
        ) : <EmptyState icon={Users} label="Create a group to send to several devices at once" />}
      </section>

      <section className="page-section separated" aria-labelledby="discovered-heading">
        <div className="section-heading"><h2 id="discovered-heading">Discovered devices</h2></div>
        {discovery?.status === "failed" && <p className="error-text" role="alert">{discovery.error ?? "Discovery failed."}</p>}
        {unpaired.length ? (
          <ul className="live-list">
            {unpaired.map(([fingerprint, reports]) => {
              const latest = reports[0];
              if (!latest) return null;
              const pairable = reports.find((report) => report.pairing_available && localAddress(report.address));
              return (
                <li className="live-row device-row" key={fingerprint}>
                  <Radio aria-hidden="true" size={16} />
                  <div className="file-details">
                    <strong title={latest.name}>{latest.name}</strong>
                    <span title={fingerprint}>{fingerprint.slice(0, 12)} · Not paired · Unverified announcement</span>
                    <ul className="discovered-addresses">
                      {reports.map((report) => <li key={report.address}>{report.address}{report.last_seen ? ` · ${formatDate(report.last_seen)}` : ""}</li>)}
                    </ul>
                  </div>
                  {pairable && <button className="button primary-button" type="button"
                    disabled={!online || pending !== null || outgoingPairing}
                    onClick={() => void run("pair", () => backendApi.startLanPairing(fingerprint, pairable.address))}>
                    <Link2 size={15} aria-hidden="true" /> Pair device
                  </button>}
                </li>
              );
            })}
          </ul>
        ) : (
          <EmptyState icon={Radio} label={!online ? "Connect to discover devices." : discovering ? "Looking for devices…"
            : automatic ? "No unpaired devices discovered" : "Automatic discovery is off. Refresh or connect by IP."} />
        )}
      </section>

      {opened && !dialog && <DeviceProfileDialog key={opened.fingerprint} device={opened} onClose={() => onProfile(null)}
        onLink={() => { onProfile(null); onLink(opened.fingerprint); }} onRequest={() => show({ kind: "request", device: opened })}
        onCheck={() => show({ kind: "connect", initial: opened.profile.address?.replace(/:7878$/, ""), expected: opened.fingerprint })}
        onRemove={() => show({ kind: "remove", identity: { name: opened.name, fingerprint: opened.fingerprint } })} />}
      {dialog?.kind === "qr" && <PairingQrDialog onClose={() => setDialog(null)} />}
      {dialog?.kind === "connect" && <ConnectDialog initial={dialog.initial} expected={dialog.expected}
        onUse={(fingerprint) => onChoose([fingerprint])} onClose={() => setDialog(null)} />}
      {dialog?.kind === "request" && <RequestFilesDialog device={dialog.device} onClose={() => setDialog(null)}
        onDone={() => setDialog(null)} />}
      {dialog?.kind === "group" && <GroupDialog group={dialog.group} onClose={() => setDialog(null)} />}
      {(dialog?.kind === "pair" || dialog?.kind === "remove") && (
        <DeviceDialog key={`${dialog.kind}:${dialog.identity.fingerprint}`} state={dialog} onClose={() => setDialog(null)}
          onComplete={(message) => { setNotice(message); setDialog(null); }} />
      )}
    </>
  );
}
