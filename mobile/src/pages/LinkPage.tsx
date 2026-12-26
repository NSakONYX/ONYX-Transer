import { useEffect, useState } from "react";
import {
  Activity, ArrowDownLeft, ArrowLeft, ArrowUpRight, CircleAlert, FileDown, Gauge, HardDrive, Laptop, Monitor, RefreshCw, Save, Share2,
  ShieldCheck, ShieldQuestion, Smartphone, Timer, type LucideIcon,
} from "lucide-react";
import { formatBytes, formatDate, formatSpeed } from "../../../frontend/src/services/format.ts";
import {
  addSpeed, explainProblem, formatBits, formatMilliseconds, latencyNote, likelyLimit, limitNotes, linkHealth, linkLimits, linkSigns,
  linkStages,
  localStages, noSpeeds, platformNames, protocolName, stabilityLabel, type LinkHealth, type LiveSpeeds,
} from "../../../frontend/src/services/link.ts";
import type { LinkCheck, LocalTest, Measurement } from "../../../frontend/src/types/backend.ts";
import { Switch } from "../components/Controls.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { SpeedLines } from "../components/SpeedLines.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Device, type NetworkInfo, type Transfer } from "../services/core.ts";
import { availability, isMoving, sum } from "../services/transfers.ts";

/** Collects the speeds of the running test. The finished report has its own. */
function useLiveSpeeds(current: LinkCheck | null) {
  const [live, setLive] = useState<{ started: string; speeds: LiveSpeeds }>();
  const report = current?.report;
  const started = current?.started_at;
  useEffect(() => {
    if (!report || !started) return;
    setLive((previous) => {
      const known = previous?.started === started ? previous.speeds : noSpeeds;
      const speeds = addSpeed(known, report);
      return previous?.started === started && speeds === known ? previous : { started, speeds };
    });
  }, [report, started]);
  return live?.started === started ? live?.speeds ?? noSpeeds : noSpeeds;
}

/** What Android tells about the network. It is read again when the addresses change. */
function useNetwork(addresses: string) {
  const [network, setNetwork] = useState<NetworkInfo>();
  useEffect(() => {
    let active = true;
    core.network().then((value) => { if (active) setNetwork(value); }, () => undefined);
    return () => { active = false; };
  }, [addresses]);
  return network;
}

function describeNetwork({ kind, megahertz }: NetworkInfo) {
  if (kind === "ethernet") return "Cable";
  if (kind !== "wifi") return null;
  const band = !megahertz ? null : megahertz < 3000 ? "2.4 GHz" : megahertz < 5925 ? "5 GHz" : megahertz < 7125 ? "6 GHz" : "60 GHz";
  return band ? `Wi-Fi, ${band}` : "Wi-Fi";
}

const healthIcons: Record<LinkHealth, LucideIcon> = {
  secure: ShieldCheck, problem: CircleAlert, checking: Activity, unknown: ShieldQuestion,
};

function SpeedCard({ direction, measured, live, stage }: {
  direction: "upload" | "download";
  measured: Measurement | null | undefined;
  /** The speed at this moment. */
  live: number | null;
  /** The test measures this direction now. */
  stage: boolean;
}) {
  const Icon = direction === "upload" ? ArrowUpRight : ArrowDownLeft;
  const value = stage ? live : measured?.average_bps;
  return (
    <div className="card link-tile" data-active={stage} data-direction={direction}>
      <dt><Icon size={17} aria-hidden="true" />{direction === "upload" ? "Upload" : "Download"}</dt>
      <dd>{value ? formatSpeed(value) : "—"}</dd>
      {stage ? <dd className="tile-note">Measuring…</dd> : measured ? <>
        <dd className="tile-note">{formatBits(measured.average_bps)}</dd>
        <dd className="tile-note">Up to {formatSpeed(measured.peak_bps)}</dd>
        {stabilityLabel(measured.stability) && <dd className="tile-note">{stabilityLabel(measured.stability)}</dd>}
      </> : <dd className="tile-note">Not measured yet</dd>}
    </div>
  );
}

function LocalTestSection({ local, blocked }: { local: LocalTest | null; blocked: string | null }) {
  const { act } = useCore();
  const report = local?.report;
  const tiles = report && [
    { label: "Writing", value: formatSpeed(report.write_bps), note: "to the app storage" },
    { label: "Reading", value: formatSpeed(report.read_bps), note: report.read_cached ? "may come from memory" : "from the app storage" },
    { label: "SHA-256", value: formatSpeed(report.hash_bps), note: "on one processor core" },
    { label: "Free space", value: formatBytes(report.free_bytes), note: "on this phone" },
  ];
  return (
    <section>
      <div className="section-heading">
        <h2>This phone</h2>
        {local?.active
          ? <button className="text-button" type="button" onClick={() => void act(core.cancelStorageTest())}>Cancel</button>
          : <button className="text-button" type="button" disabled={blocked !== null} onClick={() => void act(core.testStorage())}>
            <HardDrive size={17} aria-hidden="true" />{report ? "Test again" : "Test"}</button>}
      </div>
      {tiles && <dl className="tiles">
        {tiles.map(({ label, value, note }) => <div className="card" key={label}><dt>{label}</dt><dd>{value}</dd><dd className="tile-note">{note}</dd></div>)}
      </dl>}
      {!local?.active && local?.error && <p className="error" role="alert">{local.error}</p>}
      {local?.active ? <p className="note spaced" role="status">{localStages[report?.stage ?? "writing"]}…</p>
        : <p className="note spaced">{report && local?.finished_at ? `Tested ${formatDate(local.finished_at)}. ` : ""}
          The test writes 64 MiB of temporary data inside the app and removes it again. None of your files is read or changed.</p>}
    </section>
  );
}

function ReportSheet({ device, onClose }: { device: Device; onClose: () => void }) {
  const { act, tell } = useCore();
  const [json, setJson] = useState(false);
  const [details, setDetails] = useState(false);
  const [saving, setSaving] = useState(false);

  async function save(share: boolean) {
    setSaving(true);
    const saved = await act(core.saveLinkReport(device.fingerprint, json, !details).then(async ({ uri, name }) => {
      if (share) await core.shareFiles([uri]);
      else tell(`Saved as ${name} in the save location.`);
    }));
    setSaving(false);
    if (saved) onClose();
  }

  return (
    <Sheet title="Diagnostic report" onClose={onClose} actions={<>
      <button className="button" type="button" disabled={saving} onClick={() => void save(true)}><Share2 size={18} aria-hidden="true" />Share</button>
      <button className="button primary" type="button" disabled={saving} onClick={() => void save(false)}><Save size={18} aria-hidden="true" />Save</button>
    </>}>
      <div className="segments" role="radiogroup" aria-label="Format">
        <button type="button" role="radio" aria-checked={!json} onClick={() => setJson(false)}>Text to read</button>
        <button type="button" role="radio" aria-checked={json} onClick={() => setJson(true)}>JSON</button>
      </div>
      <div className="card list">
        <Switch label="Include names and addresses" checked={details} onChange={setDetails}
          note="Leave this off if you share the report. It then contains only versions, results, limits and errors." />
      </div>
      <p className="note">The report is saved on this phone, also before you share it. It never contains keys, tokens or pairing codes.</p>
    </Sheet>
  );
}

/** Before a check, only an address in the network of the other device can be told apart from the rest. */
function ownAddresses(addresses: string[], other?: string) {
  const network = other?.replace(/\d+(:\d+)?$/, "");
  const near = network ? addresses.filter((address) => address.replace(/\d+$/, "") === network) : [];
  return (near.length ? near : addresses).join(", ") || "No local network";
}

/** ONYX Link: how this phone and one paired device are connected, and how fast. */
export function LinkPage({ device, onClose }: { device: Device; onClose: () => void }) {
  const { state, searching, act } = useCore();
  const [exporting, setExporting] = useState(false);
  const { settings, link, receiver, device: own } = state;
  const network = useNetwork(own.addresses.join());

  const current = link.current?.peer_id === device.fingerprint ? link.current : null;
  const elsewhere = link.current && !current;
  const result = link.results.find((item) => item.peer_id === device.fingerprint);
  const report = current ? current.report : result?.report;
  const live = useLiveSpeeds(current);
  const speed = result?.speed;
  const stage = current?.report?.stage;
  // The report of a running test already has the direction that is done.
  const upload = current?.test ? current.report?.upload : speed?.upload;
  const download = current?.test ? current.report?.download : speed?.download;
  const latency = report?.latency ?? speed?.latency;
  // Between two checks, the last answer of the device still says who it is.
  const remote = report?.remote ?? (current ? result?.report.remote : null);
  const health = linkHealth(current !== null, report);
  const problem = report?.problem ? { ...report.problem, ...explainProblem(report.problem) } : null;

  const moving = state.transfers.filter((transfer) => transfer.peer_id === device.fingerprint && transfer.status === "active" && transfer.speed > 0);
  const speedOf = (direction: Transfer["direction"]) => sum(moving.filter((transfer) => transfer.direction === direction).map((transfer) => transfer.speed));
  const testing = stage === "upload" || stage === "download" ? current?.report?.current_bps ?? 0 : 0;
  const up = stage === "upload" ? testing : speedOf("send");
  const down = stage === "download" ? testing : speedOf("receive");

  const limits = linkLimits(settings, remote);
  const { local } = link;
  const measured = local && !local.active ? local.report : null;
  const estimates = current ? []
    : limitNotes(likelyLimit("upload", speed, measured, limits), likelyLimit("download", speed, measured, limits));
  const signs = current ? [] : linkSigns(latency, speed, measured);
  const active = state.transfers.some((transfer) => isMoving(transfer) && transfer.status !== "queued");
  const blocked = active ? "A transfer is active. Run the test when it has finished." : elsewhere ? "Another check is running."
    : local?.active ? "The test of this phone is still running." : null;
  const RemoteIcon = remote?.platform === "android" || remote?.platform === "ios" ? Smartphone : remote ? Laptop : Monitor;
  const HealthIcon = healthIcons[health];
  const seen = availability(device, searching).label;
  const status = current ? stage ? linkStages[stage] : "Starting the check"
    : moving.length ? "Transfer in progress"
      : health === "secure" ? "Connected securely" : health === "problem" ? "No connection"
        : result ? "Not confirmed" : "Not checked yet";
  const contact = result?.last_contact ?? device.last_contact;
  const start = (test: boolean) => void act(core.checkLink(device.fingerprint, test));

  const wifi = network && describeNetwork(network);
  const details: [string, string | null | undefined | false][] = [
    ["Last contact", contact ? formatDate(contact) : "Not recorded yet"],
    ["Last check", result && formatDate(result.checked_at)],
    ["Discovery", settings.automatic_discovery ? seen : `${seen} · Automatic discovery is off`],
    ["Network of this phone", wifi],
    ["Nominal Wi-Fi speed", network?.send_mbps ? [network.send_mbps, network.receive_mbps].filter(Boolean).map((value) => `${value} Mbit/s`).join(" / ") : null],
    ["Receiving here", receiver.running ? settings.keep_receiver ? "Ready, also in the background" : "Ready while the app is open"
      : receiver.error ?? "Not ready"],
    ["Its version", remote && `ONYX Transfer ${remote.app}`],
    ["Its transfers", remote && `${remote.active_transfers} of ${remote.transfer_slots} at the same time`],
    ["Negotiated protocol", report?.negotiated && protocolName(report.negotiated)],
    ["Its protocols", remote?.protocols.map(protocolName).join(", ")],
    ["Secure connection in", report?.connect_ms != null && formatMilliseconds(report.connect_ms)],
    ["Bandwidth limit for sending", limits.upload !== null && formatSpeed(limits.upload)],
    ["Bandwidth limit for receiving", limits.download !== null && formatSpeed(limits.download)],
  ];

  return (
    <>
      <header className="page-header">
        <button className="icon-button back" type="button" aria-label="Back to the devices" onClick={onClose}><ArrowLeft size={22} aria-hidden="true" /></button>
        <h1>ONYX Link</h1>
        <button className="icon-button" type="button" aria-label="Export a report" disabled={!result || current !== null} onClick={() => setExporting(true)}>
          <FileDown size={21} aria-hidden="true" /></button>
      </header>

      <section className="link-stage" data-health={health} aria-label="Connection">
        <div className="link-node">
          <span className="link-icon"><Smartphone size={28} aria-hidden="true" /></span>
          <strong className="file-name">{own.name}</strong>
          <small>This phone</small>
          <small className="link-address">{report?.local_address ?? ownAddresses(own.addresses, device.address)}</small>
        </div>
        {/* The lines only move while data does. */}
        <div className="link-path" aria-hidden="true">
          <span className="link-line" data-tone="sent" data-flow={up > 0 ? "right" : undefined} />
          <span className="link-line" data-tone="received" data-flow={down > 0 ? "left" : undefined} />
          <span className="link-badge"><HealthIcon size={18} /></span>
        </div>
        <div className="link-node">
          <span className="link-icon"><RemoteIcon size={28} aria-hidden="true" /></span>
          <strong className="file-name">{device.name}</strong>
          <small>{remote ? platformNames[remote.platform] ?? remote.platform : seen}</small>
          <small className="link-address">{report?.address ?? device.address ?? "Unknown address"}</small>
        </div>
        <div className="link-status" role="status">
          <strong>{status}</strong>
          <small>
            {up > 0 && <span><ArrowUpRight size={14} aria-hidden="true" /> {formatSpeed(up)}</span>}
            {down > 0 && <span><ArrowDownLeft size={14} aria-hidden="true" /> {formatSpeed(down)}</span>}
            {!up && !down && (stage === "waiting" ? `Allow the test on ${device.name}. The question stays open for 45 seconds.`
              : health === "secure" ? "TLS 1.3 · Both identities verified"
                : health === "problem" ? "The last check did not reach the device" : "A check verifies the identity of the device")}
          </small>
        </div>
      </section>

      <div className="buttons link-actions">
        {current ? <button className="button" type="button" onClick={() => void act(core.cancelLinkCheck())}>Cancel</button> : <>
          <button className="button" type="button" disabled={Boolean(elsewhere)} onClick={() => start(false)}><RefreshCw size={18} aria-hidden="true" />Check</button>
          <button className="button primary" type="button" disabled={blocked !== null} onClick={() => start(true)}><Gauge size={18} aria-hidden="true" />Run connection test</button>
        </>}
      </div>
      {blocked && !current && <p className="note spaced" role="status">{blocked}</p>}

      {problem && !current && (
        <section className="card link-problem" data-serious={problem.serious} aria-label="Result of the last check">
          <strong>{problem.title}</strong>
          <p className="note">{problem.message}</p>
          {problem.causes.length > 0 && <>
            <h3>{problem.causes.length === 1 ? "Possible explanation" : "Possible explanations"}</h3>
            <ul className="bullets">{problem.causes.map((cause) => <li key={cause}>{cause}</li>)}</ul>
          </>}
        </section>
      )}

      <section>
        <dl className="link-tiles">
          <SpeedCard direction="upload" measured={upload} live={testing || null} stage={stage === "upload"} />
          <SpeedCard direction="download" measured={download} live={testing || null} stage={stage === "download"} />
          <div className="card link-tile link-latency">
            <dt><Timer size={17} aria-hidden="true" />Response time</dt>
            <dd>{latency ? formatMilliseconds(latency.median_ms) : "—"}</dd>
            <dd className="tile-note">{latency ? latencyNote(latency) : "Not measured yet"}</dd>
          </div>
        </dl>
        {estimates.length > 0 && <p className="link-estimate"><strong>Estimate</strong> {estimates.join(" ")}
          {!measured && " Test this phone as well to compare its storage."} Nothing is known about the storage of the other device.</p>}
        {signs.length > 0 && <p className="link-estimate"><strong>Noticed</strong> {signs.join(" ")}</p>}
      </section>

      {(current?.test || speed) && <section>
        <SpeedLines running={current?.test ?? false} speeds={current?.test ? live
          : { upload: speed?.upload?.samples ?? [], download: speed?.download?.samples ?? [] }} />
        <p className="note spaced">{!current && speed && `Tested ${formatDate(speed.tested_at)}. `}This is the speed of ONYX Transfer inside its
          encrypted connection, without any storage. It is not the speed of your internet access or the nominal speed of the Wi-Fi.</p>
      </section>}

      <section>
        <div className="section-heading"><h2>Details</h2></div>
        <dl className="card details link-details">
          {details.map(([label, value]) => value && <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}
        </dl>
      </section>

      <LocalTestSection local={local} blocked={active ? "A transfer is active." : current?.test ? "A connection test is running." : null} />
      {exporting && <ReportSheet device={device} onClose={() => setExporting(false)} />}
    </>
  );
}
