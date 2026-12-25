import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";
import type { Axis } from "../../services/charts";
import { labelledPeriods, periodLabel } from "../../services/charts";
import type { Statistics } from "../../types/backend";

export interface ChartSeries {
  label: string;
  /** Selects the color in the stylesheet. */
  tone: "sent" | "received" | "completed" | "failed";
  values: number[];
}

const HEIGHT = 200;
const TOP = 10;
const BOTTOM = 24;
const LEFT = 64;
const GAP = 2;
const MAX_WIDTH = 24;

/** A column with a square base. Its top is rounded only at the end of a stack. */
function column(x: number, y: number, width: number, height: number, rounded: boolean) {
  const radius = rounded ? Math.min(4, width / 2, height) : 0;
  return `M${x},${y + height}V${y + radius}q0,${-radius} ${radius},${-radius}h${width - 2 * radius}q${radius},0 ${radius},${radius}V${y + height}Z`;
}

/** Columns for every period, side by side or stacked. The same values are available as a table. */
export function ColumnChart({ title, periods, bucket, series, axis, stacked = false, format }: {
  title: string;
  periods: string[];
  bucket: Statistics["bucket"];
  series: ChartSeries[];
  axis: Axis;
  stacked?: boolean;
  format: (value: number) => string;
}) {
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

  const maximum = axis.values[axis.values.length - 1] || 1;
  const inner = Math.max(0, width - LEFT);
  const band = inner / (periods.length || 1);
  const base = HEIGHT - BOTTOM;
  const scale = (value: number) => value / maximum * (base - TOP);
  const columns = stacked ? 1 : series.length;
  const thickness = Math.max(1, Math.min(MAX_WIDTH, (band * 0.72 - (columns - 1) * GAP) / columns));
  const group = columns * thickness + (columns - 1) * GAP;
  const selected = active !== null && active < periods.length ? active : null;

  function point(event: PointerEvent) {
    const left = event.currentTarget.getBoundingClientRect().left + LEFT;
    const index = Math.floor((event.clientX - left) / band);
    setActive(index >= 0 && index < periods.length ? index : null);
  }

  function move(event: KeyboardEvent) {
    const last = periods.length - 1;
    const next = {
      ArrowLeft: Math.max(0, (active ?? last + 1) - 1), ArrowRight: Math.min(last, (active ?? -1) + 1),
      Home: 0, End: last,
    }[event.key];
    if (event.key === "Escape") setActive(null);
    if (next === undefined) return;
    event.preventDefault();
    setActive(next);
  }

  function marks(index: number) {
    const x = LEFT + index * band + (band - group) / 2;
    if (!stacked) {
      return series.map(({ tone, values }, number) => {
        const height = scale(values[index] ?? 0);
        // Small values stay visible next to large ones.
        const shown = values[index] ? Math.max(2, height) : 0;
        return shown > 0 && <path key={tone} data-tone={tone}
          d={column(x + number * (thickness + GAP), base - shown, thickness, shown, true)} />;
      });
    }
    let top = base;
    const present = series.filter(({ values }) => values[index]);
    return present.map(({ tone, values }, number) => {
      const height = Math.max(2, scale(values[index] ?? 0) - (number ? GAP : 0));
      top -= height + (number ? GAP : 0);
      return <path key={tone} data-tone={tone} d={column(x, top, thickness, height, number === present.length - 1)} />;
    });
  }

  return (
    <figure className="chart" aria-labelledby={heading}>
      <figcaption id={heading}>
        <h3>{title}</h3>
        <span className="chart-legend">
          {series.map(({ label, tone }) => <span key={tone}><i data-tone={tone} aria-hidden="true" />{label}</span>)}
        </span>
      </figcaption>
      <div className="chart-plot" ref={plot} tabIndex={0} role="group" aria-label={`${title}. Use the arrow keys to read single values.`}
        onKeyDown={move} onBlur={() => setActive(null)} onPointerMove={point} onPointerLeave={() => setActive(null)}>
        {width > 0 && (
          <svg width={width} height={HEIGHT} aria-hidden="true">
            {axis.values.map((value, index) => (
              <g key={value}>
                <line x1={LEFT} x2={width} y1={base - scale(value) + 0.5} y2={base - scale(value) + 0.5} data-base={index === 0} />
                <text x={LEFT - 8} y={base - scale(value) + 4} textAnchor="end">{axis.labels[index]}</text>
              </g>
            ))}
            {selected !== null && <rect className="chart-band" x={LEFT + selected * band} y={TOP} width={band} height={base - TOP} />}
            {periods.map((period, index) => <g key={period}>{marks(index)}</g>)}
            {labelledPeriods(periods.length, inner).map((index) => (
              <text key={index} x={LEFT + (index + 0.5) * band} y={HEIGHT - 6} textAnchor="middle">
                {periodLabel(periods[index] ?? "", bucket)}
              </text>
            ))}
          </svg>
        )}
        {selected !== null && (
          <div className="chart-tooltip" role="status" data-side={selected * 2 >= periods.length ? "left" : "right"}
            style={{ left: LEFT + (selected + (selected * 2 >= periods.length ? 0 : 1)) * band }}>
            <strong>{periodLabel(periods[selected] ?? "", bucket, true)}</strong>
            {series.map(({ label, tone, values }) => (
              <span key={tone}><i data-tone={tone} aria-hidden="true" /><b>{format(values[selected] ?? 0)}</b> {label}</span>
            ))}
          </div>
        )}
      </div>
      <details className="chart-table">
        <summary>Show as table</summary>
        <div className="table-container">
          <table aria-label={title}>
            <thead><tr><th scope="col">Period</th>{series.map(({ label, tone }) => <th scope="col" key={tone}>{label}</th>)}</tr></thead>
            <tbody>
              {periods.map((period, index) => (
                <tr key={period}>
                  <td>{periodLabel(period, bucket, true)}</td>
                  {series.map(({ tone, values }) => <td key={tone}>{format(values[index] ?? 0)}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </figure>
  );
}
