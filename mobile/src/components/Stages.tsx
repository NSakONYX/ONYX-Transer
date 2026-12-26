import { Check } from "lucide-react";
import { formatDuration } from "../../../frontend/src/services/format.ts";
import { activitiesOf, busiest, formatStage, stagesOf } from "../../../frontend/src/services/steps.ts";
import type { Transfer } from "../services/core.ts";
import { stagesNow, sum } from "../services/transfers.ts";

/** Where a running transfer is now. */
export function LiveStages({ transfer }: { transfer: Transfer }) {
  return (
    <ol className="live-stages" aria-label="Stages">
      {stagesNow(transfer).map(({ label, state }) => (
        <li key={label} data-state={state} aria-current={state === "current" ? "step" : undefined}>
          <i aria-hidden="true">{state === "done" && <Check size={11} />}</i>{label}
        </li>
      ))}
    </ol>
  );
}

/** How long every stage of a transfer took. */
export function StageBar({ transfer: { steps, saving_ms: saving, queued_ms: queued } }: { transfer: Transfer }) {
  if (!steps) return null;
  const stages = [
    ...stagesOf(steps),
    ...(saving > 0 ? [{ name: "save", label: "Saving on this phone", tone: "work", ms: saving }] : []),
  ];
  if (!stages.length) return null;
  const measured = sum(stages.map(({ ms }) => ms));
  const total = steps.total_ms + saving;
  const activities = activitiesOf(steps.during);
  const longest = Math.max(...activities.map(({ ms }) => ms), steps.transfer_ms ?? 0, 1);
  const most = busiest(steps);
  return (
    <section className="stages" aria-label="Transfer Inspector">
      <h3>Stages</h3>
      <div className="stage-bar" aria-hidden="true">
        {stages.map(({ name, tone, ms }) => <i key={name} data-stage={tone} style={{ flexGrow: Math.max(ms, 1) }} />)}
      </div>
      <dl>
        {queued >= 1000 && <div><dt>In the queue before</dt><dd>{formatDuration(queued / 1000)}</dd></div>}
        {stages.map(({ name, label, tone, ms }) => (
          <div key={name}><dt><i data-stage={tone} aria-hidden="true" />{label}</dt><dd>{formatStage(ms)}</dd></div>
        ))}
        {total > measured + 1 && <div><dt>Between the stages</dt><dd>{formatStage(total - measured)}</dd></div>}
        <div className="stage-total"><dt>Total</dt><dd>{formatStage(total)}</dd></div>
      </dl>
      {activities.length > 0 && <>
        <h3>During the transfer</h3>
        <dl>
          {activities.map(({ key, label, ms }) => (
            <div key={key} className="activity"><dt>{label}</dt><dd>{formatStage(ms)}</dd>
              <dd className="activity-bar" aria-hidden="true"><i style={{ width: `${Math.max(1, ms * 100 / longest)}%` }} /></dd></div>
          ))}
        </dl>
        <p className="note">These ran at the same time, so they do not add up.{most && ` Estimate: most of the time went into ${most}.`}</p>
      </>}
    </section>
  );
}
