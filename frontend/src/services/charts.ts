import type { Statistics } from "../types/backend";

const units = ["B", "KiB", "MiB", "GiB", "TiB"];
const day = new Intl.DateTimeFormat("en", { month: "short", day: "numeric" });
const fullDay = new Intl.DateTimeFormat("en", { dateStyle: "medium" });
const month = new Intl.DateTimeFormat("en", { month: "short", year: "numeric" });

function niceStep(value: number) {
  const power = 10 ** Math.floor(Math.log10(value));
  const digit = [1, 2, 5, 10].find((candidate) => candidate * power >= value * 0.9999) ?? 10;
  return digit * power;
}

/** Round values from zero up to at least the maximum, about four of them. */
function ticks(maximum: number, unit: number, whole: boolean) {
  const largest = maximum / unit;
  const step = whole ? Math.max(1, niceStep(largest / 4)) : niceStep(largest / 4);
  const count = Math.max(1, Math.ceil(largest / step - 1e-9));
  return Array.from({ length: count + 1 }, (_, index) => index * step * unit);
}

export interface Axis {
  values: number[];
  labels: string[];
}

export function countAxis(maximum: number): Axis {
  const values = ticks(Math.max(1, maximum), 1, true);
  return { values, labels: values.map((value) => value.toLocaleString("en")) };
}

/** All labels of an axis share the unit of its largest value. */
export function byteAxis(maximum: number): Axis {
  if (maximum <= 0) return { values: [0, 1024 ** 2], labels: ["0", "1 MiB"] };
  const index = Math.min(units.length - 1, Math.max(0, Math.floor(Math.log(maximum) / Math.log(1024) + 1e-9)));
  const values = ticks(maximum, 1024 ** index, index === 0);
  return {
    values,
    labels: values.map((value) => value === 0 ? "0"
      : `${Number((value / 1024 ** index).toFixed(2)).toLocaleString("en")} ${units[index]}`),
  };
}

/** The local time that a period of the statistics starts with. */
function start(period: string, bucket: Statistics["bucket"]) {
  if (bucket === "hour") return new Date(`${period}:00`);
  return new Date(`${period}${bucket === "month" ? "-01" : ""}T00:00`);
}

export function periodLabel(period: string, bucket: Statistics["bucket"], long = false) {
  const date = start(period, bucket);
  if (Number.isNaN(date.getTime())) return period;
  if (bucket === "hour") return `${String(date.getHours()).padStart(2, "0")}:00`;
  if (bucket === "month") return month.format(date);
  return (long ? fullDay : day).format(date);
}

/** Which periods get a label, so that neighbors do not collide. */
export function labelledPeriods(count: number, width: number, labelWidth = 64) {
  const room = Math.max(1, Math.floor(width / labelWidth));
  const step = Math.max(1, Math.ceil(count / room));
  return Array.from({ length: count }, (_, index) => index).filter((index) => index % step === 0);
}
