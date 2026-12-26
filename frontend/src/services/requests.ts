/** The words for file requests, integrity checks and partial acceptance. Both apps share this file. */
import type { FileRequest, IntegrityReport, Selected } from "../types/backend";
import { formatBytes, formatFiles } from "./format.ts";

const incoming: Record<FileRequest["status"], string> = {
  sending: "Open", waiting: "Open", pending: "Waiting for your answer",
  accepted: "You have sent files", declined: "You have declined", cancelled: "Cancelled",
  withdrawn: "Withdrawn by the other device", expired: "Expired", failed: "Failed",
};
const outgoing: Record<FileRequest["status"], string> = {
  sending: "Delivering the request", waiting: "Waiting for an answer", pending: "Waiting for an answer",
  accepted: "Accepted. The files arrive as a normal transfer.", declined: "Declined", cancelled: "Cancelled",
  withdrawn: "Cancelled", expired: "Expired without an answer", failed: "Not delivered",
};

export function requestStatus({ direction, status }: Pick<FileRequest, "direction" | "status">) {
  return (direction === "incoming" ? incoming : outgoing)[status];
}

export const isOpenRequest = ({ status }: Pick<FileRequest, "status">) =>
  status === "sending" || status === "waiting" || status === "pending";

export const integrityOutcomes: Record<IntegrityReport["outcome"], { label: string; text: string }> = {
  verified: { label: "Verified", text: "The contents are the ones that were received." },
  modified: { label: "Modified", text: "The contents differ from the ones that were received." },
  missing: { label: "Missing", text: "Nothing is left at the place where it was saved." },
  unable: { label: "Unable to verify", text: "The contents could not be compared with the original transfer." },
};

/** What the receiver has chosen. The rest was never sent. */
export function selectionNote({ offered_files, accepted_files, accepted_bytes }: Selected, direction: "send" | "receive") {
  const chosen = `${accepted_files} of ${formatFiles(offered_files)} (${formatBytes(accepted_bytes)})`;
  const rest = offered_files - accepted_files;
  return direction === "send" ? `The receiver accepted ${chosen}. ${formatFiles(rest)} ${rest === 1 ? "was" : "were"} not sent.`
    : `You accepted ${chosen}. ${formatFiles(rest)} ${rest === 1 ? "was" : "were"} not transferred.`;
}
