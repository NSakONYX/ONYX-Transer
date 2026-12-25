import { ArrowDownLeft, ArrowLeftRight, ArrowUpRight } from "lucide-react";
import { EmptyState } from "./EmptyState";
import { OpenLocation } from "./OpenLocation";
import { QueuedTransferRow } from "./QueuedTransferRow";
import { SavedTransferControls } from "./SavedTransferControls";
import { SessionControls } from "./SessionControls";
import { formatBytes, formatEta, formatFiles, formatFilesDone, formatProgress, formatSpeed, progressValue } from "../../services/format";
import { transferStatus } from "../../services/transfers";
import type { BackendView, Peer } from "../../types/backend";

export function TransferFeed({ view, peers }: { view: BackendView; peers: Peer[] }) {
  const transfers = view.snapshot?.transfers ?? [];
  const jobs = view.snapshot?.jobs ?? [];
  const online = view.status === "connected";
  const sessions = new Map(view.snapshot?.sessions.map((session) => [session.id, session]));
  const active = transfers.filter((transfer) => transfer.status === "active");
  const recent = transfers.filter((transfer) =>
    transfer.status !== "active" && transfer.status !== "paused").slice(-12).reverse();
  const queue = view.snapshot?.queue ?? [];
  const saved = new Map(view.snapshot?.resume_entries.map((entry) => [entry.id, entry]));
  const resuming = new Set(queue.filter((item) => item.kind === "resume").map((item) => item.resume_key));
  const paused = transfers.filter((transfer) => transfer.status === "paused" && !resuming.has(transfer.resume_key));
  const pausedKeys = new Set(paused.map((transfer) => transfer.resume_key));
  // The unsent files of a paused session belong to the card of its paused file.
  const unsent = new Map(queue.filter((item) => item.state === "paused" && pausedKeys.has(item.resume_key))
    .map((item) => [item.resume_key, item.file_count ?? 1]));
  const waiting = queue.filter((item) => item.state === "queued" || !unsent.has(item.resume_key));
  const names = new Map(peers.map((peer) => [peer.fingerprint, peer.name]));
  const sends = new Map(jobs.filter((job) => job.kind === "send").map((job) => [job.id, job]));
  const jobErrors = new Map<string, Set<string>>();
  const jobsWithTransfers = new Set<string>();
  for (const transfer of transfers) {
    const jobId = transfer.id.split(":", 1)[0] ?? transfer.id;
    jobsWithTransfers.add(jobId);
    if (!transfer.error) continue;
    const errors = jobErrors.get(jobId) ?? new Set<string>();
    errors.add(transfer.error);
    jobErrors.set(jobId, errors);
  }
  const sessionsWithFiles = new Set([
    ...active.map((transfer) => transfer.session_id),
    ...(view.snapshot?.pending_requests ?? []).map((request) => request.session_id),
  ]);
  const jobsWithSessions = new Set([...sessions.values()].map((session) => session.job_id));
  const idleSessions = [...sessions.values()].filter((session) => !sessionsWithFiles.has(session.id));
  const preparing = [...sends.values()].filter((job) =>
    (job.status === "starting" || job.status === "running") && !jobsWithTransfers.has(job.id)
    && !jobsWithSessions.has(job.id));
  const failures = jobs.filter((job) =>
    // The receiver reports its own status outside the transfer list.
    job.kind !== "server" && job.status === "failed" && job.error && !jobErrors.get(job.id)?.has(job.error)).slice(-6).reverse();

  return (
    <section className="page-section separated" aria-labelledby="transfers-heading">
      <div className="section-heading"><h2 id="transfers-heading">Transfers</h2></div>
      {active.length || waiting.length || paused.length || recent.length || preparing.length || idleSessions.length || failures.length ? (
        <ul className="live-list">
          {preparing.map((job) => (
            <li className="live-row" key={job.id}>
              <ArrowUpRight size={17} aria-hidden="true" />
              <div className="file-details">
                <strong>{job.filename ?? "Outgoing session"}</strong>
                <span>{(job.peer_id && names.get(job.peer_id)) || job.address}</span>
              </div>
              <span className="field-note">Connecting</span>
            </li>
          ))}
          {idleSessions.map((session) => (
            <li className="live-row transfer-row" key={session.id}>
              <div className="transfer-heading">
                <strong>{sends.get(session.job_id)?.filename ??
                  (session.direction === "send" ? "Outgoing session" : "Incoming session")}</strong>
                <span>{session.peer}</span>
              </div>
              <span className="field-note">
                {session.awaiting_receiver ? "Waiting for receiver"
                  : session.direction === "receive" ? "Waiting for data" : "Preparing transfer"}
              </span>
              <SessionControls session={session} online={online} />
            </li>
          ))}
          {[...active, ...waiting, ...paused, ...recent].map((transfer) => {
            if ("state" in transfer) {
              return <QueuedTransferRow key={transfer.id} item={transfer} online={online}
                peer={names.get(transfer.peer_id) ?? transfer.peer_name ?? transfer.address} />;
            }
            const receiving = transfer.direction === "receive";
            const job = sends.get(transfer.id.split(":", 1)[0] ?? transfer.id);
            const fingerprint = transfer.peer_id ?? job?.peer_id;
            const name = fingerprint && names.get(fingerprint);
            const progress = progressValue(transfer.percentage);
            const status = transferStatus(transfer);
            const moving = status === "Transferring";
            const session = transfer.status === "active" && transfer.session_id
              ? sessions.get(transfer.session_id) : undefined;
            const entry = transfer.status === "paused" && transfer.resume_key
              ? saved.get(transfer.resume_key) : undefined;
            const left = transfer.status === "paused" ? unsent.get(transfer.resume_key) ?? 0 : 0;
            const Icon = receiving ? ArrowDownLeft : ArrowUpRight;
            return (
              <li className="live-row transfer-row" key={transfer.id}>
                <div className="transfer-heading">
                  <strong title={transfer.filename}>{transfer.filename}</strong>
                  <span>{status}</span>
                </div>
                {progress !== undefined && !transfer.awaiting_receiver && (
                  <progress aria-label={`Progress for ${transfer.filename}`} max={100} value={progress} />
                )}
                <div className="transfer-heading">
                  <span title={transfer.peer}>
                    <Icon size={13} aria-hidden="true" /> {receiving ? "From " : "To "}{name || transfer.peer}
                  </span>
                  <span>{transfer.file_count !== null && `${formatFilesDone(transfer.files_done, transfer.file_count)} · `}{formatBytes(transfer.transferred_bytes)} / {formatBytes(transfer.total_bytes)} · {formatProgress(progress)}</span>
                </div>
                {moving && <span className="field-note">{formatSpeed(transfer.speed_bps)} · ETA {formatEta(transfer.eta_seconds, transfer.speed_bps)}</span>}
                {transfer.error && <p className="error-text">{transfer.error}</p>}
                {session && <SessionControls session={session} online={online} />}
                {left > 0 && <span className="field-note">{formatFiles(left)} of this session not sent yet</span>}
                {entry && !receiving && !entry.source_available && !entry.awaiting_receipt && (
                  <span className="field-note">The source is missing or unavailable.</span>
                )}
                {entry && <SavedTransferControls item={entry} online={online} unsent={left} />}
                <OpenLocation transfer={transfer} />
              </li>
            );
          })}
          {failures.map((job) => (
            <li className="live-row transfer-row" key={job.id}>
              <div className="transfer-heading">
                <strong>{job.filename ?? (job.kind === "send" ? "Outgoing session" : "Discovery")}</strong>
                <span>Failed</span>
              </div>
              {job.address && <span className="field-note">{(job.peer_id && names.get(job.peer_id)) || job.address}</span>}
              <p className="error-text">{job.error}</p>
            </li>
          ))}
        </ul>
      ) : (
        <EmptyState icon={ArrowLeftRight} label={view.status === "connected" ? "No transfers yet" : "Connect to view transfers."} />
      )}
    </section>
  );
}
