import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";
import { byteAxis } from "../../services/charts";
import { formatSpeed } from "../../services/format";
import { SAMPLE_SECONDS } from "../../services/link";
import type { LiveSpeeds } from "../../services/link";

const HEIGHT = 190;
const TOP = 10;
const BOTTOM = 24;
const LEFT = 64;
const RIGHT = 8;

const lines = [{ key: "upload", label: "Upload", tone: "sent" }, { key: "download", label: "Download", tone: "received" }] as const;

/** The measured speeds of both directions of a test. Each direction starts at zero seconds. */
export function SpeedLines({ speeds, running }: { speeds: LiveSpeeds; running: boolean }) {
  const heading = useId();
  const plot = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [active, setActive] = useState<number | null>(null);

  useEffect(() => {
    const element = plot.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => { if (entry) setWidth(Math.floor(entry.contentRect.width)); });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const shown = lines.filter(({ key }) => speeds[key].length);
  // Twenty samples are five seconds, the length of a usual test.
  const count = Math.max(running ? 20 : 2, ...shown.map(({ key }) => speeds[key].length));
  const axis = byteAxis(Math.max(0, ...shown.flatMap(({ key }) => speeds[key])));
  const maximum = axis.values[axis.values.length - 1] || 1;
  const base = HEIGHT - BOTTOM;
  const inner = Math.max(1, width - LEFT - RIGHT);
  const x = (index: number) => LEFT + (index + 1) / count * inner;
  const y = (value: number) => base - value / maximum * (base - TOP);
  const seconds = count * SAMPLE_SECONDS;
  const step = seconds > 6 ? 2 : seconds > 1.5 ? 1 : 0.5;
  const ticks = Array.from({ length: Math.floor(seconds / step) + 1 }, (_, index) => index * step);
  const last = Math.max(0, ...shown.map(({ key }) => speeds[key].length)) - 1;
  const selected = active !== null && active <= last ? active : null;

  function point(event: PointerEvent) {
    const left = event.currentTarget.getBoundingClientRect().left + LEFT;
    const index = Math.round((event.clientX - left) / inner * count) - 1;
    setActive(last < 0 ? null : Math.min(last, Math.max(0, index)));
  }

  function move(event: KeyboardEvent) {
    const next = {
      ArrowLeft: Math.max(0, (active ?? last + 1) - 1), ArrowRight: Math.min(last, (active ?? -1) + 1), Home: 0, End: last,
    }[event.key];
    if (event.key === "Escape") setActive(null);
    if (next === undefined || last < 0) return;
    event.preventDefault();
    setActive(next);
  }

  return (
    <figure className="chart" aria-labelledby={heading}>
      <figcaption id={heading}>
        <h3>Throughput during the test</h3>
        <span className="chart-legend">
          {shown.map(({ key, label, tone }) => <span key={key}><i data-tone={tone} aria-hidden="true" />{label}</span>)}
        </span>
      </figcaption>
      <div className="chart-plot line-plot" ref={plot} tabIndex={0} role="group"
        aria-label="Throughput during the test. Use the arrow keys to read single values."
        onKeyDown={move} onBlur={() => setActive(null)} onPointerMove={point} onPointerLeave={() => setActive(null)}>
        {width > 0 && <svg width={width} height={HEIGHT} aria-hidden="true">
          {axis.values.map((value, index) => (
            <g key={value}>
              <line x1={LEFT} x2={width} y1={y(value) + 0.5} y2={y(value) + 0.5} data-base={index === 0} />
              <text x={LEFT - 8} y={y(value) + 4} textAnchor="end">{axis.labels[index]}{index > 0 && "/s"}</text>
            </g>
          ))}
          {ticks.map((value) => (
            <text key={value} x={LEFT + value / seconds * inner} y={HEIGHT - 6}
              textAnchor={value === 0 ? "start" : value === seconds ? "end" : "middle"}>{value} s</text>
          ))}
          {shown.map(({ key, tone }) => {
            const points = speeds[key].map((value, index) => `${x(index).toFixed(1)},${y(value).toFixed(1)}`);
            return (
              <g key={key} className="speed-line" data-tone={tone}>
                <polygon points={`${x(0)},${base} ${points.join(" ")} ${x(points.length - 1)},${base}`} />
                <polyline points={points.join(" ")} />
              </g>
            );
          })}
          {selected !== null && <line className="crosshair" x1={x(selected)} x2={x(selected)} y1={TOP} y2={base} />}
          {selected !== null && shown.map(({ key, tone }) => speeds[key][selected] !== undefined
            && <circle key={key} data-tone={tone} cx={x(selected)} cy={y(speeds[key][selected] ?? 0)} r={4} />)}
        </svg>}
        {selected !== null && (
          <div className="chart-tooltip" role="status" data-side={selected * 2 >= count ? "left" : "right"} style={{ left: x(selected) }}>
            <strong>After {((selected + 1) * SAMPLE_SECONDS).toFixed(2)} s</strong>
            {shown.map(({ key, label, tone }) => speeds[key][selected] !== undefined
              && <span key={key}><i data-tone={tone} aria-hidden="true" /><b>{formatSpeed(speeds[key][selected])}</b> {label}</span>)}
          </div>
        )}
      </div>
      {!running && <details className="chart-table">
        <summary>Show as table</summary>
        <div className="table-container">
          <table aria-label="Throughput during the test">
            <thead><tr><th scope="col">Time</th>{shown.map(({ key, label }) => <th scope="col" key={key}>{label}</th>)}</tr></thead>
            <tbody>
              {Array.from({ length: last + 1 }, (_, index) => (
                <tr key={index}>
                  <td>{((index + 1) * SAMPLE_SECONDS).toFixed(2)} s</td>
                  {shown.map(({ key }) => <td key={key}>{formatSpeed(speeds[key][index])}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>}
    </figure>
  );
}
