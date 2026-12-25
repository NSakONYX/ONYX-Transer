import type { HistoryFilter, HistoryItem, HistoryPage } from "../types/backend";

export const PAGE_SIZE = 50;

export const emptyFilter: HistoryFilter = {
  search: "", direction: null, status: null, peer: null, mode: null, first: null, last: null,
};

export const historyStatuses: Record<HistoryItem["status"], string> = {
  active: "Active", completed: "Completed", failed: "Failed", interrupted: "Interrupted", cancelled: "Cancelled",
  paused: "Paused",
};

export const directionLabels: Record<HistoryItem["direction"], string> = { send: "Sent", receive: "Received" };

type Sorting = Pick<HistoryPage, "sort" | "order">;

/** One choice for the column and its direction. */
export const sortings: { label: string; value: Sorting }[] = [
  { label: "Newest first", value: { sort: "date", order: "desc" } },
  { label: "Oldest first", value: { sort: "date", order: "asc" } },
  { label: "Largest first", value: { sort: "size", order: "desc" } },
  { label: "Smallest first", value: { sort: "size", order: "asc" } },
  { label: "Name A to Z", value: { sort: "name", order: "asc" } },
  { label: "Name Z to A", value: { sort: "name", order: "desc" } },
  { label: "Device A to Z", value: { sort: "device", order: "asc" } },
  { label: "Longest first", value: { sort: "duration", order: "desc" } },
  { label: "Shortest first", value: { sort: "duration", order: "asc" } },
];

export function isFiltered(filter: HistoryFilter) {
  return Object.values(filter).some(Boolean);
}

export function historyType(item: Pick<HistoryItem, "mode" | "file_count">) {
  if (item.mode === "update") return "Smart Folder Update";
  return item.file_count === null ? "File" : "Folder";
}

export const historyDevice = (item: Pick<HistoryItem, "peer_name" | "peer">) => item.peer_name ?? item.peer;

/** The time from the start to the end, with pauses. Entries without an end have none. */
export function elapsedSeconds(item: Pick<HistoryItem, "started_at" | "finished_at">) {
  if (!item.finished_at) return null;
  const seconds = (Date.parse(item.finished_at) - Date.parse(item.started_at)) / 1000;
  return Number.isFinite(seconds) && seconds >= 0 ? seconds : null;
}
