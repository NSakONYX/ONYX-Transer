import { useId } from "react";
import { formatSpeed } from "../../services/format";
import type { SpeedSample } from "../../services/speed";

const WIDTH = 240;
const HEIGHT = 44;

/** The measured speed of the last minutes. It stops with the transfer and is not saved. */
export function SpeedChart({ samples }: { samples: SpeedSample[] }) {
  const title = useId();
  const [first] = samples;
  const last = samples[samples.length - 1];
  if (!first || !last || samples.length < 3) return null;
  const highest = Math.max(...samples.map((sample) => sample.bps));
  const span = last.time - first.time || 1;
  const minutes = Math.max(1, Math.round(span / 60000));
  const points = samples.map(({ time, bps }) =>
    `${((time - first.time) / span * WIDTH).toFixed(1)},${(HEIGHT - 2 - (highest ? bps / highest : 0) * (HEIGHT - 6)).toFixed(1)}`);
  return (
    <figure className="speed-chart">
      <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" role="img" aria-labelledby={title}>
        <title id={title}>{`Speed over the last ${Math.round(span / 1000)} seconds, up to ${formatSpeed(highest)}`}</title>
        <polygon points={`0,${HEIGHT} ${points.join(" ")} ${WIDTH},${HEIGHT}`} />
        <polyline points={points.join(" ")} />
      </svg>
      <figcaption>Up to {formatSpeed(highest)} in the last {minutes === 1 ? "minute" : `${minutes} minutes`}</figcaption>
    </figure>
  );
}
