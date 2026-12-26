import { CircleAlert, CircleHelp, ShieldCheck } from "lucide-react";
import { formatBytes, formatDate, formatFiles } from "../../../frontend/src/services/format.ts";
import { integrityOutcomes } from "../../../frontend/src/services/requests.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";

function Names({ title, count, names }: { title: string; count: number; names: string[] }) {
  if (!count) return null;
  const rest = count - names.length;
  return (
    <details>
      <summary>{title}: {formatFiles(count)}</summary>
      <ul>{names.map((name) => <li key={name}>{name}</li>)}{rest > 0 && <li>and {rest} more</li>}</ul>
    </details>
  );
}

/** Compares received files with the digests of their transfer. */
export function IntegrityPanel({ transfer }: { transfer: Transfer }) {
  const { state, act } = useCore();
  const check = state.integrity?.transfer_id === transfer.id ? state.integrity : undefined;
  const saved = check ? undefined : transfer.integrity;
  const report = saved?.report;
  const outcome = report?.outcome;
  const several = transfer.files.length > 1 || Boolean(transfer.files[0]?.folder);
  const Icon = outcome === "verified" ? ShieldCheck : outcome === "unable" || !outcome ? CircleHelp : CircleAlert;
  return (
    <section className="card integrity" data-outcome={outcome} aria-label="Integrity">
      <h3><Icon size={19} aria-hidden="true" />{check ? "Verifying integrity…" : outcome ? integrityOutcomes[outcome].label : "Integrity"}</h3>
      {check ? <>
        <progress max={check.total_bytes || 1} value={check.done_bytes} aria-label="Checked" />
        <p className="note">{formatBytes(check.done_bytes)} of {formatBytes(check.total_bytes)}</p>
      </> : saved && report ? <>
        <p className="note">{report.reason ?? integrityOutcomes[report.outcome].text} Checked {formatDate(saved.checked_at)}.</p>
        {several && report.outcome !== "unable" && <p className="note">{[
          `${formatFiles(report.matching)} matching`, `${report.modified} changed`, `${report.missing} missing`,
          report.unreadable > 0 && `${report.unreadable} not readable`, report.extra !== null && `${report.extra} additional`,
        ].filter(Boolean).join(" · ")}</p>}
        <Names title="Changed" count={several ? report.modified : 0} names={report.modified_names} />
        <Names title="Missing" count={several ? report.missing : 0} names={report.missing_names} />
        <Names title="Additional" count={report.extra ?? 0} names={report.extra_names} />
      </> : <p className="note">Compare the saved files with the SHA-256 of the transfer. Nothing is changed.</p>}
      <div className="buttons">
        {check ? <button className="button" type="button" onClick={() => void act(core.cancelVerify())}>Cancel</button>
          : <button className="button" type="button" disabled={Boolean(state.integrity)} onClick={() => void act(core.verify(transfer.id))}>
            <ShieldCheck size={18} aria-hidden="true" />{saved ? "Verify again" : "Verify integrity"}
          </button>}
      </div>
    </section>
  );
}
