/** Divides a time into the parts of a chart. The page does this, because it knows the time zone. */
export type Range = "today" | "week" | "month" | "all";
type Unit = "hour" | "day" | "week" | "month" | "year";

export interface Period {
  /** Seconds since the Unix epoch. One part lies between every two of them. */
  edges: number[];
  unit: Unit;
}

const DAY = 24 * 60 * 60 * 1000;
const seconds = (date: Date) => Math.floor(date.getTime() / 1000);

/** Every start of a unit from the first one until the end is reached. */
function divide(unit: Unit, start: (index: number) => Date, end: Date): Period {
  const edges: number[] = [];
  for (let index = 0; edges[edges.length - 1] === undefined || edges[edges.length - 1]! < seconds(end); index += 1) {
    edges.push(seconds(start(index)));
  }
  return { edges, unit };
}

/** `first` is the time of the oldest known transfer. */
export function periodOf(range: Range, first: number | null, now = new Date()): Period {
  const [year, month, day] = [now.getFullYear(), now.getMonth(), now.getDate()];
  const tomorrow = new Date(year, month, day + 1);
  // The days are counted by the calendar, because not all of them have 24 hours.
  const days = (count: number) => divide("day", (index) => new Date(year, month, day - count + 1 + index), tomorrow);
  if (range === "today") return divide("hour", (index) => new Date(new Date(year, month, day).getTime() + index * DAY / 24), tomorrow);
  if (range === "week") return days(7);
  if (range === "month") return days(30);
  const oldest = new Date(first === null ? now : Math.min(first * 1000, now.getTime()));
  const age = Math.ceil((tomorrow.getTime() - oldest.getTime()) / DAY);
  if (age <= 31) return days(Math.max(7, age));
  if (age <= 70) {
    const weeks = Math.ceil(age / 7);
    return divide("week", (index) => new Date(year, month, day + 1 - 7 * (weeks - index)), tomorrow);
  }
  if (age <= 3 * 366) return divide("month", (index) => new Date(oldest.getFullYear(), oldest.getMonth() + index, 1), tomorrow);
  return divide("year", (index) => new Date(oldest.getFullYear() + index, 0, 1), tomorrow);
}

const short = new Intl.DateTimeFormat("en", { month: "short", day: "numeric" });
const long = new Intl.DateTimeFormat("en", { weekday: "short", month: "short", day: "numeric" });
const months = new Intl.DateTimeFormat("en", { month: "short", year: "2-digit" });
const longMonths = new Intl.DateTimeFormat("en", { month: "long", year: "numeric" });

/** The name of a part of a chart. The full one is for a part that the user has selected. */
export function nameOf({ edges, unit }: Period, index: number, full = false) {
  const date = new Date((edges[index] ?? 0) * 1000);
  const next = new Date((edges[index + 1] ?? 0) * 1000);
  const hour = (time: Date) => `${String(time.getHours()).padStart(2, "0")}:00`;
  if (unit === "hour") return full ? `${hour(date)} – ${hour(next)}` : hour(date);
  if (unit === "week" && full) return `${short.format(date)} – ${short.format(new Date(next.getTime() - DAY / 2))}`;
  if (unit === "month") return (full ? longMonths : months).format(date);
  if (unit === "year") return String(date.getFullYear());
  return (full ? long : short).format(date);
}
