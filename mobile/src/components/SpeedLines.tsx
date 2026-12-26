import { useEffect, useRef, useState, type PointerEvent } from "react";
import { byteAxis } from "../../../frontend/src/services/charts.ts";
import { formatSpeed } from "../../../frontend/src/services/format.ts";
import { SAMPLE_SECONDS, type LiveSpeeds } from "../../../frontend/src/services/link.ts";

const HEIGHT = 164;
const TOP = 8;
const BASE = HEIGHT - 24;
const LEFT = 68;
const RIGHT = 6;

const lines = [{ key: "upload", label: "Upload", tone: "sent" }, { key: "download", label: "Download", tone: "received" }] as const;

/** The measured speeds of both directions of a test. A finger on the chart reads single values. */
export function SpeedLines({ speeds, running }: { speeds: LiveSpeeds; running: boolean }) {
  const plot = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [touched, setTouched] = useState<number>();
  const [table, setTable] = useState(false);
  const asTable = table && !running;

  useEffect(() => {
    const element = plot.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => { if (entry) setWidth(Math.floor(entry.contentRect.width)); });
    observer.observe(element);
    return () => observer.disconnect();
  }, [asTable]);

  const shown = lines.filter(({ key }) => speeds[key].length);
  const longest = Math.max(0, ...shown.map(({ key }) => speeds[key].length));
  // Twenty samples are five seconds, the length of a usual test.
  const count = Math.max(running ? 20 : 2, longest);
  const axis = byteAxis(Math.max(0, ...shown.flatMap(({ key }) => speeds[key])));
  const maximum = axis.values[axis.values.length - 1] || 1;
  const inner = Math.max(1, width - LEFT - RIGHT);
  const x = (index: number) => LEFT + (index + 1) / count * inner;
  const y = (value: number) => BASE - value / maximum * (BASE - TOP);
  const seconds = count * SAMPLE_SECONDS;
  const step = seconds > 6 ? 2 : seconds > 1.5 ? 1 : 0.5;
  const ticks = Array.from({ length: Math.floor(seconds / step) + 1 }, (_, index) => index * step);
  const selected = touched !== undefined && touched < longest ? touched : undefined;

  function point(event: PointerEvent<HTMLElement>) {
    const index = Math.round((event.clientX - event.currentTarget.getBoundingClientRect().left - LEFT) / inner * count) - 1;
    setTouched(longest ? Math.min(longest - 1, Math.max(0, index)) : undefined);
  }

  return (
    <figure className="card usage">
      <figcaption>
        <strong>{selected === undefined ? "Throughput" : `After ${((selected + 1) * SAMPLE_SECONDS).toFixed(2)} s`}</strong>
        {!running && <button className="text-button" type="button" onClick={() => { setTable(!table); setTouched(undefined); }}>{table ? "Chart" : "Table"}</button>}
      </figcaption>
      <p className="legend">
        {shown.map(({ key, label, tone }) => (
          <span key={key}><i data-tone={tone} aria-hidden="true" />{label}{selected !== undefined && speeds[key][selected] !== undefined && ` ${formatSpeed(speeds[key][selected])}`}</span>
        ))}
        {!shown.length && <span>Waiting for the first values</span>}
      </p>
      {asTable ? (
        <table>
          <thead><tr><th scope="col">Time</th>{shown.map(({ key, label }) => <th scope="col" key={key}>{label}</th>)}</tr></thead>
          <tbody>
            {Array.from({ length: longest }, (_, index) => (
              <tr key={index}><td>{((index + 1) * SAMPLE_SECONDS).toFixed(2)} s</td>
                {shown.map(({ key }) => <td key={key}>{formatSpeed(speeds[key][index])}</td>)}</tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div className="plot" ref={plot} onPointerDown={point} onPointerMove={point} onPointerLeave={() => setTouched(undefined)}>
          {width > 0 && <svg width={width} height={HEIGHT} role="img" aria-label="Throughput during the test. The table shows single values.">
            {axis.values.map((value, index) => (
              <g key={value}>
                <line x1={LEFT} x2={width} y1={y(value)} y2={y(value)} />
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
                  <polygon points={`${x(0)},${BASE} ${points.join(" ")} ${x(points.length - 1)},${BASE}`} />
                  <polyline points={points.join(" ")} />
                </g>
              );
            })}
            {selected !== undefined && <line className="crosshair" x1={x(selected)} x2={x(selected)} y1={TOP} y2={BASE} />}
            {selected !== undefined && shown.map(({ key, tone }) => speeds[key][selected] !== undefined
              && <circle key={key} data-tone={tone} cx={x(selected)} cy={y(speeds[key][selected] ?? 0)} r={5} />)}
          </svg>}
        </div>
      )}
    </figure>
  );
}
