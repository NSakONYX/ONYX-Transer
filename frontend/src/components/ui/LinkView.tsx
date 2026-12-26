import { useEffect, useRef, useState } from "react";
import {
  Activity, ArrowDownLeft, ArrowLeft, ArrowUpRight, CircleAlert, FileDown, Gauge, HardDrive, Laptop, Monitor, RefreshCw, ShieldCheck,
  ShieldQuestion, Smartphone, Timer,
} from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { availabilityLabels } from "../../services/devices";
import type { PairedDevice } from "../../services/devices";
import { formatBytes, formatDate, formatSpeed } from "../../services/format";
import {
  addSpeed, explainProblem, formatBits, formatMilliseconds, latencyNote, likelyLimit, limitNotes, linkHealth, linkLimits, linkSigns,
  linkStages,
  localStages, noSpeeds, platformNames, protocolName, stabilityLabel,
} from "../../services/link";
import type { LiveSpeeds } from "../../services/link";
import { isMoving } from "../../services/transfers";
import { receiverStatusLabels } from "../../types/backend";
import type { LinkCheck, LocalTest, Measurement, Transfer } from "../../types/backend";
import { ReportDialog } from "./ReportDialog";
import { SpeedLines } from "./SpeedLines";

const MIB = 1024 ** 2;

/** Collects the speeds of the running test. The finished report has its own. */
function useLiveSpeeds(current: LinkCheck | null) {
  const [live, setLive] = useState<{ started: string; speeds: LiveSpeeds } | null>(null);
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
    <div className="link-tile" data-active={stage} data-direction={direction}>
      <dt><Icon size={14} aria-hidden="true" /> {direction === "upload" ? "Upload" : "Download"}</dt>
      <dd>{value ? formatSpeed(value) : "—"}
        <span>{stage ? "Measuring…" : measured ? `${formatBits(measured.average_bps)} · up to ${formatSpeed(measured.peak_bps)}`
          : "Not measured yet"}</span>
        {!stage && measured && stabilityLabel(measured.stability) && <span>{stabilityLabel(measured.stability)}</span>}
      </dd>
    </div>
  );
}

function LocalTestSection({ local, blocked, online }: { local: LocalTest | null; blocked: string | null; online: boolean }) {
  const { pending, error, run } = useAction();
  const report = local?.report;
  const failed = error || (!local?.active && local?.error);
  return (
    <section className="page-section separated" aria-labelledby="local-test-heading">
      <div className="section-heading">
        <h2 id="local-test-heading">This computer</h2>
        {local?.active ? (
          <button className="button" type="button" disabled={!online || pending !== null}
            onClick={() => void run("cancel", backendApi.cancelLocalTest)}>Cancel</button>
        ) : (
          <button className="button" type="button" disabled={!online || pending !== null || blocked !== null} title={blocked ?? undefined}
            onClick={() => void run("start", backendApi.startLocalTest)}>
            <HardDrive size={15} aria-hidden="true" /> Test this computer
          </button>
        )}
      </div>
      {report && <dl className="link-tiles">
        <div className="link-tile"><dt>Writing</dt><dd>{formatSpeed(report.write_bps)}<span>to the receive folder</span></dd></div>
        <div className="link-tile"><dt>Reading</dt><dd>{formatSpeed(report.read_bps)}
          <span>{report.read_cached ? "may come from memory" : "from the receive folder"}</span></dd></div>
        <div className="link-tile"><dt>SHA-256</dt><dd>{formatSpeed(report.hash_bps)}<span>on one processor core</span></dd></div>
        <div className="link-tile"><dt>Free space</dt><dd>{formatBytes(report.free_bytes)}<span>in the receive folder</span></dd></div>
      </dl>}
      {local?.active ? <p className="field-note" role="status">{localStages[report?.stage ?? "writing"]}…</p>
        : <p className="field-note">{report && local?.finished_at ? `Tested ${formatDate(local.finished_at)} with ${formatBytes(report.test_bytes)}. ` : ""}
          The test writes temporary data of up to 256 MiB to the receive folder and removes it again. No file of yours is read or changed.</p>}
      {failed && <p className="error-text" role="alert">{failed}</p>}
    </section>
  );
}

/** ONYX Link: how this computer and one paired device are connected, and how fast. */
export function LinkView({ device, onBack }: { device: PairedDevice; onBack: () => void }) {
  const { view } = useBackend();
  const { pending, error, run } = useAction();
  const [exporting, setExporting] = useState(false);
  const [notice, setNotice] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { heading.current?.focus(); }, []);

  const { snapshot } = view;
  const online = view.status === "connected";
  const link = snapshot?.link;
  const current = link?.current?.peer_id === device.fingerprint ? link.current : null;
  const elsewhere = link?.current && !current;
  const result = link?.results.find((item) => item.peer_id === device.fingerprint);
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

  const transfers = snapshot?.transfers.filter((transfer) => transfer.peer_id === device.fingerprint
    && transfer.status === "active") ?? [];
  const moving = transfers.filter((transfer) => isMoving(transfer) && transfer.speed_bps > 0);
  const speedOf = (direction: Transfer["direction"]) => moving.filter((transfer) => transfer.direction === direction)
    .reduce((sum, transfer) => sum + transfer.speed_bps, 0);
  const testing = stage === "upload" || stage === "download" ? current?.report?.current_bps ?? 0 : 0;
  const up = stage === "upload" ? testing : speedOf("send");
  const down = stage === "download" ? testing : speedOf("receive");

  const settings = snapshot?.settings;
  const limits = linkLimits({
    send_limit: settings?.send_limit ? settings.send_limit * MIB : null,
    receive_limit: settings?.receive_limit ? settings.receive_limit * MIB : null,
  }, remote);
  const local = link?.local;
  const measured = local && !local.active ? local.report : null;
  const estimates = current ? []
    : limitNotes(likelyLimit("upload", speed, measured, limits), likelyLimit("download", speed, measured, limits));
  const signs = current ? [] : linkSigns(latency, speed, measured);
  const active = Boolean(snapshot?.sessions.length);
  const disabled = !online || pending !== null;
  const blocked = active ? "A transfer is active. Run the test when it has finished." : elsewhere ? "Another check is running."
    : local?.active ? "The test of this computer is still running." : null;
  const RemoteIcon = remote?.platform === "android" || remote?.platform === "ios" ? Smartphone : remote ? Laptop : Monitor;
  const receiver = snapshot?.receiver;

  const status = current ? stage ? linkStages[stage] : "Starting the check"
    : moving.length ? "Transfer in progress"
      : health === "secure" ? "Connected securely" : health === "problem" ? "No connection"
        : result ? "Not confirmed" : "Not checked yet";

  function start(test: boolean) {
    setNotice("");
    void run(test ? "test" : "check", () => backendApi.checkLink(device.fingerprint, test));
  }

  return (
    <>
      <header className="page-header page-header-with-controls link-header">
        <div>
          <button className="text-button back-button" type="button" onClick={onBack}><ArrowLeft size={14} aria-hidden="true" /> Devices</button>
          <h1 ref={heading} tabIndex={-1}>ONYX Link</h1>
        </div>
        <div className="button-group">
          <button className="button" type="button" disabled={!online || !result || current !== null} onClick={() => setExporting(true)}>
            <FileDown size={15} aria-hidden="true" /> Export report
          </button>
          {current ? (
            <button className="button" type="button" disabled={disabled}
              onClick={() => void run("cancel", () => backendApi.cancelLink(device.fingerprint))}>
              {pending === "cancel" ? "Cancelling…" : "Cancel"}
            </button>
          ) : <>
            <button className="button" type="button" disabled={disabled || Boolean(elsewhere)} onClick={() => start(false)}>
              <RefreshCw size={15} aria-hidden="true" /> Check connection
            </button>
            <button className="button primary-button" type="button" disabled={disabled || blocked !== null} title={blocked ?? undefined}
              onClick={() => start(true)}>
              <Gauge size={15} aria-hidden="true" /> Run connection test
            </button>
          </>}
        </div>
      </header>

      <section className="link-stage" data-health={health} aria-label="Connection">
        <div className="link-node">
          <span className="link-icon"><Monitor size={26} aria-hidden="true" /></span>
          <strong title={settings?.device_name}>{settings?.device_name ?? "This computer"}</strong>
          <span>This computer</span>
          <span className="link-address">{report?.local_address ?? "Address not known"}</span>
        </div>
        <div className="link-path">
          <span className="link-status" role="status">
            {health === "secure" ? <ShieldCheck size={15} aria-hidden="true" />
              : health === "problem" ? <CircleAlert size={15} aria-hidden="true" />
                : health === "checking" ? <Activity size={15} aria-hidden="true" /> : <ShieldQuestion size={15} aria-hidden="true" />}
            {status}
          </span>
          {/* The lines only move while data does. */}
          <span className="link-line" data-tone="sent" data-flow={up > 0 ? "right" : undefined} aria-hidden="true" />
          <span className="link-line" data-tone="received" data-flow={down > 0 ? "left" : undefined} aria-hidden="true" />
          <span className="link-rates">
            {up > 0 && <span><ArrowUpRight size={13} aria-hidden="true" /> {formatSpeed(up)}</span>}
            {down > 0 && <span><ArrowDownLeft size={13} aria-hidden="true" /> {formatSpeed(down)}</span>}
            {!up && !down && <span>{health === "secure" ? "TLS 1.3 · Both identities verified"
              : health === "problem" ? "No verified connection" : "A check verifies the identity of the device"}</span>}
          </span>
        </div>
        <div className="link-node">
          <span className="link-icon"><RemoteIcon size={26} aria-hidden="true" /></span>
          <strong title={device.name}>{device.name}</strong>
          <span>{remote ? platformNames[remote.platform] ?? remote.platform : availabilityLabels[device.availability]}</span>
          <span className="link-address">{report?.address ?? device.address ?? "Address not known"}</span>
        </div>
      </section>
      {(error || notice) && <p className={error ? "error-text" : "field-note"} role={error ? "alert" : "status"}>{error || notice}</p>}
      {blocked && !current && <p className="field-note" role="status">{blocked}</p>}
      {stage === "waiting" && <p className="field-note" role="status">
        Someone has to allow the test on {device.name}. The question stays open for 45 seconds.</p>}

      {problem && !current && (
        <section className="link-problem" data-serious={problem.serious} aria-label="Result of the last check">
          <strong>{problem.title}</strong>
          <p>{problem.message}</p>
          {problem.causes.length > 0 && <>
            <h3>{problem.causes.length === 1 ? "Possible explanation" : "Possible explanations"}</h3>
            <ul>{problem.causes.map((cause) => <li key={cause}>{cause}</li>)}</ul>
          </>}
        </section>
      )}

      <dl className="link-tiles">
        <SpeedCard direction="upload" measured={upload} live={testing || null} stage={stage === "upload"} />
        <SpeedCard direction="download" measured={download} live={testing || null} stage={stage === "download"} />
        <div className="link-tile">
          <dt><Timer size={14} aria-hidden="true" /> Response time</dt>
          <dd>{latency ? formatMilliseconds(latency.median_ms) : "—"}
            <span>{latency ? latencyNote(latency) : "Not measured yet"}</span></dd>
        </div>
      </dl>
      {estimates.length > 0 && <div className="link-estimate">
        <strong>Estimate</strong>
        <span>{estimates.join(" ")}{!measured && " Test this computer as well to compare its storage."}
          {" "}Nothing is known about the storage of the other device.</span>
      </div>}

      {signs.length > 0 && <div className="link-estimate">
        <strong>Noticed</strong>
        <span>{signs.join(" ")}</span>
      </div>}

      {(current?.test || speed) && <section className="page-section link-chart">
        <SpeedLines running={current?.test ?? false} speeds={current?.test ? live
          : { upload: speed?.upload?.samples ?? [], download: speed?.download?.samples ?? [] }} />
        <p className="field-note">
          {!current && speed && `Tested ${formatDate(speed.tested_at)}. `}This is the speed of ONYX Transfer inside its encrypted
          connection, without any storage. It is not the speed of your internet access or the nominal speed of the Wi-Fi.
        </p>
      </section>}

      <section className="page-section separated" aria-labelledby="link-details-heading">
        <div className="section-heading"><h2 id="link-details-heading">Details</h2></div>
        <dl className="detail-list">
          <dt>Last contact</dt><dd>{result?.last_contact ? formatDate(result.last_contact)
            : device.profile.last_seen ? formatDate(device.profile.last_seen) : "Not recorded yet"}</dd>
          {result && <><dt>Last check</dt><dd>{formatDate(result.checked_at)}</dd></>}
          <dt>Discovery</dt><dd>{availabilityLabels[device.availability]}
            {settings?.automatic_discovery === false && " · Automatic discovery is off"}</dd>
          <dt>Receiving here</dt><dd>{receiver ? receiverStatusLabels[receiver.status] : "Unavailable"}</dd>
          {remote && <>
            <dt>Its version</dt><dd>ONYX Transfer {remote.app}</dd>
            <dt>Its transfers</dt><dd>{remote.active_transfers} of {remote.transfer_slots} at the same time</dd>
          </>}
          {report?.negotiated && <><dt>Negotiated protocol</dt><dd>{protocolName(report.negotiated)}</dd></>}
          {remote && <><dt>Its protocols</dt><dd>{remote.protocols.map(protocolName).join(", ")}</dd></>}
          {report?.connect_ms != null && <><dt>Secure connection in</dt><dd>{formatMilliseconds(report.connect_ms)}</dd></>}
          {limits.upload !== null && <><dt>Bandwidth limit for sending</dt><dd>{formatSpeed(limits.upload)}</dd></>}
          {limits.download !== null && <><dt>Bandwidth limit for receiving</dt><dd>{formatSpeed(limits.download)}</dd></>}
        </dl>
        <p className="field-note">The type of the network, such as Wi-Fi or cable, is not known to ONYX Transfer.</p>
      </section>

      <LocalTestSection local={local ?? null} online={online}
        blocked={active ? "A transfer is active." : current?.test ? "A connection test is running." : null} />

      {exporting && <ReportDialog fingerprint={device.fingerprint} onClose={() => setExporting(false)}
        onDone={(message) => { setNotice(message); setExporting(false); }} />}
    </>
  );
}
