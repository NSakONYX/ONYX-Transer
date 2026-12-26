import { useEffect, useRef, useState, type PointerEvent } from "react";
import { byteAxis, labelledPeriods } from "../../../frontend/src/services/charts.ts";
import { formatBytes } from "../../../frontend/src/services/format.ts";
import type { Statistics } from "../services/core.ts";
import { nameOf, type Period } from "../services/periods.ts";
import { sum } from "../services/transfers.ts";

const HEIGHT = 176;
const TOP = 8;
const BASE = HEIGHT - 24;
const LEFT = 60;
const GAP = 2;
/** The space that the name of a part takes. */
const LABEL = 46;
const MAX_WIDTH = 24;

/** A column with a square base. Only the end of the stack is rounded. */
function column(x: number, y: number, width: number, height: number, rounded: boolean) {
  const radius = rounded ? Math.min(4, width / 2, height) : 0;
  return `M${x},${y + height}V${y + radius}q0,${-radius} ${radius},${-radius}h${width - 2 * radius}q${radius},0 ${radius},${radius}V${y + height}Z`;
}

/** What was sent and received in every part of a period. A finger on the chart reads single parts. */
export function UsageChart({ period, buckets }: { period: Period; buckets: Statistics["buckets"] }) {
  const plot = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [selected, setSelected] = useState<number>();
  const [table, setTable] = useState(false);

  useEffect(() => {
    const element = plot.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => { if (entry) setWidth(Math.floor(entry.contentRect.width)); });
    observer.observe(element);
    return () => observer.disconnect();
  }, [table]);

  const axis = byteAxis(Math.max(0, ...buckets.map(({ sent, received }) => sent + received)));
  const maximum = axis.values[axis.values.length - 1] || 1;
  const inner = Math.max(0, width - LEFT);
  const band = inner / (buckets.length || 1);
  const thickness = Math.max(2, Math.min(MAX_WIDTH, band * 0.7));
  const scale = (value: number) => (value / maximum) * (BASE - TOP);
  const chosen = selected === undefined ? undefined : buckets[selected];
  const shown = chosen ?? { sent: sum(buckets.map(({ sent }) => sent)), received: sum(buckets.map(({ received }) => received)) };

  function point(event: PointerEvent<HTMLElement>) {
    const index = Math.floor((event.clientX - event.currentTarget.getBoundingClientRect().left - LEFT) / band);
    setSelected(index >= 0 && index < buckets.length ? index : undefined);
  }

  return (
    <figure className="card usage">
      <figcaption>
        <strong>{chosen && selected !== undefined ? nameOf(period, selected, true) : "Data transferred"}</strong>
        <button className="text-button" type="button" onClick={() => { setTable(!table); setSelected(undefined); }}>{table ? "Chart" : "Table"}</button>
      </figcaption>
      <p className="legend" role="status">
        <span><i data-tone="sent" aria-hidden="true" />Sent {formatBytes(shown.sent)}</span>
        <span><i data-tone="received" aria-hidden="true" />Received {formatBytes(shown.received)}</span>
      </p>
      {table ? (
        <table>
          <thead><tr><th scope="col">Time</th><th scope="col">Sent</th><th scope="col">Received</th></tr></thead>
          <tbody>
            {buckets.map(({ sent, received }, index) => (sent || received) ? (
              <tr key={index}><td>{nameOf(period, index, true)}</td><td>{formatBytes(sent)}</td><td>{formatBytes(received)}</td></tr>
            ) : null)}
          </tbody>
        </table>
      ) : (
        <div className="plot" ref={plot} onPointerDown={point} onPointerMove={(event) => event.buttons > 0 && point(event)}>
          {width > 0 && (
            <svg width={width} height={HEIGHT} role="img" aria-label="Sent and received data over time. The table has the same values.">
              {axis.values.map((value, index) => (
                <g key={value}>
                  <line x1={LEFT} x2={width} y1={BASE - scale(value) + 0.5} y2={BASE - scale(value) + 0.5} />
                  <text x={LEFT - 8} y={BASE - scale(value) + 4} textAnchor="end">{axis.labels[index]}</text>
                </g>
              ))}
              {chosen && selected !== undefined && <rect className="band" x={LEFT + selected * band} y={TOP} width={band} height={BASE - TOP} />}
              {buckets.map(({ sent, received }, index) => {
                const x = LEFT + index * band + (band - thickness) / 2;
                // Small amounts stay visible next to large ones.
                const low = sent ? Math.max(2, scale(sent)) : 0;
                const high = received ? Math.max(2, scale(received) - (low ? GAP : 0)) : 0;
                return (
                  <g key={index}>
                    {low > 0 && <path data-tone="sent" d={column(x, BASE - low, thickness, low, !high)} />}
                    {high > 0 && <path data-tone="received" d={column(x, BASE - low - (low ? GAP : 0) - high, thickness, high, true)} />}
                  </g>
                );
              })}
              {labelledPeriods(buckets.length, inner, 58).map((index) => (
                <text key={index} x={Math.min(LEFT + (index + 0.5) * band, width - LABEL / 2)} y={HEIGHT - 6} textAnchor="middle">{nameOf(period, index)}</text>
              ))}
            </svg>
          )}
        </div>
      )}
    </figure>
  );
}
