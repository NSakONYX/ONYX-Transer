const decimal = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
const dateTime = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "short" });

export function formatBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return decimal.format(bytes / 1024 ** 3) + " GiB";
  if (bytes >= 1024 ** 2) return decimal.format(bytes / 1024 ** 2) + " MiB";
  if (bytes >= 1024) return decimal.format(bytes / 1024) + " KiB";
  return decimal.format(bytes) + " B";
}

export function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "—" : dateTime.format(date);
}
