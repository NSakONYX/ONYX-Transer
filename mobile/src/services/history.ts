import type { Transfer } from "./core.ts";
import { describeFiles, sum } from "./transfers.ts";

export interface HistoryFilter {
  text: string;
  direction: "all" | Transfer["direction"];
  status: "all" | "completed" | "failed" | "cancelled";
  /** The fingerprint of a device, or nothing for all of them. */
  device: string;
  order: "newest" | "oldest" | "largest" | "name";
}

export const defaultFilter: HistoryFilter = { text: "", direction: "all", status: "all", device: "", order: "newest" };

function hasStatus(transfer: Transfer, wanted: HistoryFilter["status"]) {
  if (wanted === "all") return true;
  if (wanted === "cancelled") return transfer.status === "cancelled" || transfer.status === "declined";
  return transfer.status === wanted;
}

/** The history arrives with the newest transfer first. */
export function filterHistory(history: Transfer[], { text, direction, status, device, order }: HistoryFilter) {
  const words = text.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const found = history.filter((transfer) => {
    if (direction !== "all" && transfer.direction !== direction) return false;
    if (device && transfer.peer_id !== device) return false;
    if (!hasStatus(transfer, status)) return false;
    if (!words.length) return true;
    const searched = [transfer.peer_name, ...transfer.files.map((file) => file.name)].join("\n").toLocaleLowerCase();
    return words.every((word) => searched.includes(word));
  });
  const size = (transfer: Transfer) => sum(transfer.files.map((file) => file.bytes));
  if (order === "oldest") return found.reverse();
  if (order === "largest") return found.sort((a, b) => size(b) - size(a));
  if (order === "name") return found.sort((a, b) => describeFiles(a.files).localeCompare(describeFiles(b.files)));
  return found;
}
