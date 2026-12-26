import { formatSpeed } from "../../../frontend/src/services/format.ts";
import { speedsOf } from "../services/speeds.ts";

const WIDTH = 300;
const HEIGHT = 44;

/** The speed of the last three minutes. It only draws again with the numbers beside it. */
export function SpeedChart({ id }: { id: string }) {
  const samples = speedsOf(id);
  if (samples.length < 3) return null;
  const highest = Math.max(...samples);
  const points = samples.map((speed, index) => {
    const x = (index / (samples.length - 1)) * WIDTH;
    return `${x.toFixed(1)},${(HEIGHT - 2 - (speed / highest) * (HEIGHT - 4)).toFixed(1)}`;
  });
  return (
    <figure className="speed-chart">
      <figcaption><span>Speed of the last {samples.length < 90 ? `${samples.length} s` : `${Math.round(samples.length / 60)} min`}</span><span>Highest {formatSpeed(highest)}</span></figcaption>
      <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true">
        <polygon points={`0,${HEIGHT} ${points.join(" ")} ${WIDTH},${HEIGHT}`} />
        <polyline points={points.join(" ")} vectorEffect="non-scaling-stroke" />
      </svg>
    </figure>
  );
}
