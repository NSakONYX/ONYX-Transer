import { Check } from "lucide-react";
import { formatDuration } from "../../services/format";
import { activitiesOf, busiest, formatStage, liveStages, stagesOf } from "../../services/steps";
import type { Steps, Transfer } from "../../types/backend";

/** Where an active transfer is now. */
export function LiveStages({ transfer }: { transfer: Transfer }) {
  return (
    <ol className="live-stages" aria-label="Stages">
      {liveStages(transfer).map(({ label, state }) => (
        <li key={label} data-state={state} aria-current={state === "current" ? "step" : undefined}>
          <i aria-hidden="true">{state === "done" && <Check size={10} />}</i>{label}
        </li>
      ))}
    </ol>
  );
}

/** How long every stage of a finished transfer took. */
export function StageBar({ steps, queued }: { steps: Steps; queued?: number | null }) {
  const stages = stagesOf(steps);
  if (!stages.length) return null;
  const measured = stages.reduce((sum, { ms }) => sum + ms, 0);
  const activities = activitiesOf(steps.during);
  const longest = Math.max(...activities.map(({ ms }) => ms), steps.transfer_ms ?? 0, 1);
  const most = busiest(steps);
  return (
    <section className="stages" aria-label="Transfer Inspector">
      <h3>Stages</h3>
      <div className="stage-bar" aria-hidden="true">
        {stages.map(({ name, label, tone, ms }) => <i key={name} data-stage={tone} title={`${label}: ${formatStage(ms)}`} style={{ flexGrow: Math.max(ms, 1) }} />)}
      </div>
      <dl className="stage-list">
        {queued != null && queued >= 1 && <div><dt>In the queue before</dt><dd>{formatDuration(queued)}</dd></div>}
        {stages.map(({ name, label, tone, ms }) => (
          <div key={name}><dt><i data-stage={tone} aria-hidden="true" />{label}</dt><dd>{formatStage(ms)}</dd></div>
        ))}
        {steps.total_ms > measured + 1 && <div><dt>Between the stages</dt><dd>{formatStage(steps.total_ms - measured)}</dd></div>}
        <div><dt>Total</dt><dd>{formatStage(steps.total_ms)}</dd></div>
      </dl>
      {activities.length > 0 && <>
        <h3>During the transfer</h3>
        <dl className="activity-list">
          {activities.map(({ key, label, ms }) => (
            <div key={key}><dt>{label}</dt>
              <dd><span className="activity-bar" aria-hidden="true"><i style={{ width: `${Math.max(1, ms * 100 / longest)}%` }} /></span>{formatStage(ms)}</dd></div>
          ))}
        </dl>
        <p className="field-note">These ran at the same time, so they do not add up.
          {most && ` Estimate: most of the time went into ${most}.`}</p>
      </>}
    </section>
  );
}
