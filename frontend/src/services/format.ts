const decimal = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
const dateTime = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "short" });
const dateTimeWithSeconds = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "medium" });

function valid(value: number | null | undefined): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (!valid(bytes)) return "—";
  if (bytes >= 1024 ** 4) return decimal.format(bytes / 1024 ** 4) + " TiB";
  if (bytes >= 1024 ** 3) return decimal.format(bytes / 1024 ** 3) + " GiB";
  if (bytes >= 1024 ** 2) return decimal.format(bytes / 1024 ** 2) + " MiB";
  if (bytes >= 1024) return decimal.format(bytes / 1024) + " KiB";
  return decimal.format(bytes) + " B";
}

export function formatFiles(count: number): string {
  return decimal.format(count) + (count === 1 ? " file" : " files");
}

/** Complete files of a folder. */
export function formatFilesDone(done: number | null, count: number): string {
  return decimal.format(done ?? 0) + " / " + formatFiles(count);
}

export function formatSpeed(bytesPerSecond: number | null | undefined): string {
  return valid(bytesPerSecond) ? formatBytes(bytesPerSecond) + "/s" : "—";
}

export function formatEta(seconds: number | null | undefined, speed: number | null | undefined): string {
  if (!valid(seconds) || !valid(speed) || speed === 0) return "—";
  const remaining = Math.ceil(seconds);
  if (remaining < 60) return remaining + " s";
  const minutes = Math.ceil(remaining / 60);
  if (minutes < 60) return minutes + " min";
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? decimal.format(hours) + " h " + rest + " min" : decimal.format(hours) + " h";
}

export function formatDuration(seconds: number | null | undefined): string {
  if (!valid(seconds)) return "—";
  if (seconds < 1) return "<1 s";
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  return [hours ? hours + " h" : "", minutes ? minutes + " min" : "", Math.floor(seconds) % 60 + " s"].filter(Boolean).join(" ");
}

export function progressValue(percentage: number | null | undefined): number | undefined {
  return valid(percentage) ? Math.min(100, percentage) : undefined;
}

export function formatProgress(percentage: number | null | undefined): string {
  const progress = progressValue(percentage);
  return progress === undefined ? "—" : decimal.format(progress) + "%";
}

export function formatDate(value: string, withSeconds = false): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "—" : (withSeconds ? dateTimeWithSeconds : dateTime).format(date);
}
