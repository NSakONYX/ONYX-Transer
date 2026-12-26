import { CircleAlert, CircleHelp, ShieldCheck } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { formatBytes, formatDate, formatFiles } from "../../services/format";
import { integrityOutcomes } from "../../services/requests";
import type { HistoryItem, IntegrityReport } from "../../types/backend";

function Names({ title, count, names }: { title: string; count: number; names: string[] }) {
  if (!count) return null;
  const rest = count - names.length;
  return (
    <details className="integrity-names">
      <summary>{title}: {formatFiles(count)}</summary>
      <ul>{names.map((name) => <li key={name}>{name}</li>)}{rest > 0 && <li>and {rest} more</li>}</ul>
    </details>
  );
}

function Result({ report, folder }: { report: IntegrityReport; folder: boolean }) {
  return (
    <>
      <span>{report.reason ?? integrityOutcomes[report.outcome].text}</span>
      {folder && report.outcome !== "unable" && <span>{[
        `${formatFiles(report.matching)} matching`, `${report.modified} changed`, `${report.missing} missing`,
        report.unreadable > 0 && `${report.unreadable} not readable`,
        report.extra !== null && `${report.extra} additional`,
      ].filter(Boolean).join(" · ")}</span>}
      <Names title="Changed" count={report.modified} names={folder ? report.modified_names : []} />
      <Names title="Missing" count={folder ? report.missing : 0} names={report.missing_names} />
      <Names title="Additional" count={report.extra ?? 0} names={report.extra_names} />
    </>
  );
}

/** Compares received contents with the digests of their transfer. */
export function IntegrityPanel({ item }: { item: HistoryItem }) {
  const { view } = useBackend();
  const { pending, error, run } = useAction();
  const check = view.snapshot?.integrity;
  const own = check?.transfer_id === item.id ? check : null;
  const online = view.status === "connected";
  const report = own?.report;
  const saved = item.integrity;
  const outcome = report?.outcome ?? (own ? undefined : saved?.outcome);
  const Icon = outcome === "verified" ? ShieldCheck : outcome === "unable" || !outcome ? CircleHelp : CircleAlert;
  const start = () => void run("verify", () => backendApi.verifyTransfer(item.id));

  return (
    <section className="connection-result integrity-panel" data-outcome={outcome} aria-label="Integrity">
      <strong><Icon size={16} aria-hidden="true" /> {own?.active ? "Verifying integrity…"
        : outcome ? integrityOutcomes[outcome].label : "Integrity"}</strong>
      {own?.active ? <>
        <progress max={own.total_bytes || 1} value={own.done_bytes} aria-label="Checked" />
        <span>{formatBytes(own.done_bytes)} of {formatBytes(own.total_bytes)}</span>
      </> : report ? <Result report={report} folder={item.file_count !== null} />
        : own?.error ? <span className="error-text" role="alert">{own.error}</span>
          : saved ? <span>{saved.reason ?? integrityOutcomes[saved.outcome].text} Checked {formatDate(saved.checked_at)}.</span>
            : <span>Compare the saved contents with the SHA-256 of the transfer. Nothing is changed.</span>}
      {error && <span className="error-text" role="alert">{error}</span>}
      <div className="button-group">
        {own?.active ? <button className="button" type="button" disabled={!online || pending !== null}
          onClick={() => void run("cancel", backendApi.cancelVerification)}>Cancel</button>
          : <button className="button" type="button" disabled={!online || pending !== null || Boolean(check?.active)} onClick={start}>
            <ShieldCheck size={14} aria-hidden="true" /> {outcome || own?.error ? "Verify again" : "Verify integrity"}
          </button>}
      </div>
    </section>
  );
}
