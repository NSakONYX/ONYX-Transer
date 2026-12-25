import { useId, useState } from "react";
import type { PropsWithChildren, ReactNode } from "react";
import { ArrowLeftRight, ArrowUpRight } from "lucide-react";
import { useAction } from "../../hooks/useAction";
import { useDeviceNames } from "../../hooks/useDevices";
import { backendApi } from "../../services/backend";
import { arrangeFeed, jobOf } from "../../services/transfers";
import type { SpeedLog } from "../../services/speed";
import type { BackendView, Snapshot, Transfer } from "../../types/backend";
import { EmptyState } from "./EmptyState";
import { OperationRow } from "./OperationRow";
import { QueuedTransferRow } from "./QueuedTransferRow";
import { SessionControls } from "./SessionControls";
import { TransferRow } from "./TransferRow";

function FeedGroup({ title, count, actions, children }: PropsWithChildren<{ title: string; count: number; actions?: ReactNode }>) {
  const heading = useId();
  if (!count) return null;
  return (
    <section className="feed-group" aria-labelledby={heading}>
      <div className="section-heading">
        <h3 id={heading}>{title} <span className="count">{count}</span></h3>
        {actions}
      </div>
      <ul className="live-list">{children}</ul>
    </section>
  );
}

function ClearQueue({ count, online }: { count: number; online: boolean }) {
  const [confirming, setConfirming] = useState(false);
  const { pending, error, run } = useAction();
  const disabled = !online || pending !== null;
  if (!confirming) {
    return <button className="text-button" type="button" disabled={disabled} onClick={() => setConfirming(true)}>Remove all</button>;
  }
  return (
    <div className="button-group confirmation" role="group" aria-label="Remove all waiting transfers">
      <span className={error ? "error-text" : "field-note"} role={error ? "alert" : undefined}>
        {error || (count === 1 ? "Remove the waiting transfer?" : `Remove all ${count} waiting transfers?`)}
      </span>
      <button className="button" type="button" disabled={disabled} onClick={() => setConfirming(false)}>Keep</button>
      <button className="button" type="button" disabled={disabled}
        onClick={() => void run("clear", async () => { await backendApi.clearQueue(); setConfirming(false); })}>
        {pending ? "Removing…" : "Remove all"}
      </button>
    </div>
  );
}

function Feed({ snapshot, online, speeds }: { snapshot: Snapshot; online: boolean; speeds: SpeedLog }) {
  const names = useDeviceNames();
  const feed = arrangeFeed(snapshot);
  const jobs = new Map(snapshot.jobs.map((job) => [job.id, job]));
  const sessions = new Map(snapshot.sessions.map((session) => [session.id, session]));
  const saved = new Map(snapshot.resume_entries.map((entry) => [entry.id, entry]));
  const running = feed.connecting.length + feed.idle.length + feed.running.length + feed.active.length;
  const finished = feed.finished.length + feed.recent.length + feed.failures.length;

  function row(transfer: Transfer) {
    const fingerprint = transfer.peer_id ?? jobs.get(jobOf(transfer.id))?.peer_id;
    const paused = transfer.status === "paused";
    return <TransferRow key={transfer.id} transfer={transfer} online={online}
      name={(fingerprint && names.get(fingerprint)) || transfer.peer}
      session={transfer.status === "active" && transfer.session_id ? sessions.get(transfer.session_id) : undefined}
      entry={paused && transfer.resume_key ? saved.get(transfer.resume_key) : undefined}
      unsent={paused ? feed.unsent.get(transfer.resume_key) ?? 0 : 0}
      samples={speeds.get(transfer.id)} />;
  }

  const operation = (item: Snapshot["operations"][number]) =>
    <OperationRow key={item.id} operation={item} snapshot={snapshot} names={names} online={online} speeds={speeds} />;
  const queued = (item: Snapshot["queue"][number]) => <QueuedTransferRow key={item.id} item={item} online={online}
    peer={names.get(item.peer_id) ?? item.peer_name ?? item.address ?? item.peer_id.slice(0, 12)} />;

  if (!running && !feed.waiting.length && !feed.paused.length && !finished) {
    return <EmptyState icon={ArrowLeftRight} label="No transfers yet" />;
  }
  return (
    <>
      <FeedGroup title="Active" count={running}>
        {feed.running.map(operation)}
        {feed.connecting.map((job) => (
          <li className="live-row" key={job.id}>
            <ArrowUpRight size={17} aria-hidden="true" />
            <div className="file-details">
              <strong>{job.filename ?? "Outgoing session"}</strong>
              <span>{(job.peer_id && names.get(job.peer_id)) || job.address}</span>
            </div>
            <span className="field-note">Connecting</span>
          </li>
        ))}
        {feed.idle.map((session) => (
          <li className="live-row transfer-row" key={session.id}>
            <div className="transfer-heading">
              <strong>{jobs.get(session.job_id)?.filename ??
                (session.direction === "send" ? "Outgoing session" : "Incoming session")}</strong>
              <span>{session.peer}</span>
            </div>
            <div className="row-actions">
              <span className="field-note">
                {session.awaiting_receiver ? "Waiting for receiver"
                  : session.direction === "receive" ? "Waiting for data" : "Preparing transfer"}
              </span>
              <SessionControls session={session} online={online} />
            </div>
          </li>
        ))}
        {feed.active.map(row)}
      </FeedGroup>
      <FeedGroup title="Waiting" count={feed.waiting.length}
        actions={<ClearQueue count={feed.waiting.length} online={online} />}>
        {feed.waiting.map(queued)}
      </FeedGroup>
      <FeedGroup title="Paused" count={feed.paused.length}>
        {feed.paused.map((item) => "state" in item ? queued(item) : row(item))}
      </FeedGroup>
      <FeedGroup title="Recent" count={finished}>
        {feed.finished.map(operation)}
        {feed.recent.map(row)}
        {feed.failures.map((job) => (
          <li className="live-row transfer-row" key={job.id}>
            <div className="transfer-heading">
              <strong>{job.filename ?? (job.kind === "send" ? "Outgoing session" : "Discovery")}</strong>
              <span className="transfer-status" data-status="failed">Failed</span>
            </div>
            {(job.peer_id || job.address) && (
              <span className="field-note">{(job.peer_id && names.get(job.peer_id)) || job.address}</span>
            )}
            <p className="error-text">{job.error}</p>
          </li>
        ))}
      </FeedGroup>
    </>
  );
}

export function TransferFeed({ view, speeds }: { view: BackendView; speeds: SpeedLog }) {
  return (
    <section className="page-section separated" aria-labelledby="transfers-heading">
      <div className="section-heading"><h2 id="transfers-heading">Transfers</h2></div>
      {view.snapshot ? <Feed snapshot={view.snapshot} online={view.status === "connected"} speeds={speeds} />
        : <EmptyState icon={ArrowLeftRight} label="Connect to view transfers." />}
    </section>
  );
}
