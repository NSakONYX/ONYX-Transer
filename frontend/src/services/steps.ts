/** The stages of a transfer for the Transfer Inspector. Both apps share this file. */
import type { Activity, Steps, Transfer } from "../types/backend";

export type StageName = "scan" | "prepare" | "hash" | "wait" | "compare" | "transfer" | "verify";

const stageNames: [StageName, string][] = [
  ["scan", "Scanning"], ["prepare", "Preparing"], ["hash", "Calculating SHA-256"], ["wait", "Waiting for approval"],
  ["compare", "Comparing with the earlier version"], ["transfer", "Transferring"], ["verify", "Verifying"],
];

/** Selects the color. Waiting for a person is no work of the devices. */
const tones: Record<StageName, "work" | "wait" | "transfer" | "verify"> = {
  scan: "work", prepare: "work", hash: "work", wait: "wait", compare: "work", transfer: "transfer", verify: "verify",
};

export interface Stage {
  name: StageName;
  label: string;
  tone: (typeof tones)[StageName];
  ms: number;
}

/** The measured stages in their order. They do not overlap. */
export function stagesOf(steps: Steps): Stage[] {
  return stageNames.flatMap(([name, label]) => {
    const ms = steps[`${name}_ms`];
    return ms === null || ms === undefined ? [] : [{ name, label, tone: tones[name], ms }];
  });
}

const activities: [keyof Activity, string][] = [
  ["network_ms", "Network"], ["limit_ms", "Pauses for the bandwidth limit"], ["read_ms", "Reading from storage"],
  ["write_ms", "Writing to storage"], ["hash_ms", "Calculating SHA-256"],
];

/** What went on side by side during the transfer stage. The times overlap and add up to nothing. */
export function activitiesOf(during: Activity | undefined) {
  return activities.flatMap(([key, label]) => {
    const ms = during?.[key];
    return ms ? [{ key, label, ms }] : [];
  });
}

/** What took most of the transfer stage. This is an estimate and no measurement. */
export function busiest(steps: Steps) {
  const [first] = activitiesOf(steps.during).sort((a, b) => b.ms - a.ms);
  const total = steps.transfer_ms ?? 0;
  // Very short transfers say nothing about the parts.
  if (!first || total < 1000 || first.ms < total * 0.5) return null;
  return first.key === "network_ms" ? "the network" : first.label.toLowerCase().replace("sha", "SHA");
}

export function formatStage(ms: number) {
  if (ms < 1) return "<1 ms";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
  const seconds = Math.round(ms / 1000);
  return seconds < 3600 ? `${Math.floor(seconds / 60)} min ${seconds % 60} s`
    : `${Math.floor(seconds / 3600)} h ${Math.floor(seconds / 60) % 60} min`;
}

export interface LiveStage {
  label: string;
  state: "done" | "current" | "next";
}

type Live = Pick<Transfer, "status" | "awaiting_receiver" | "phase" | "mode" | "percentage" | "direction">;

/** Where an active transfer is now. Only the stages that this transfer has are listed. */
export function liveStages(transfer: Live): LiveStage[] {
  const update = transfer.mode === "update";
  const labels = ["Preparing", "Waiting for approval", ...(update ? ["Comparing"] : []), "Transferring", "Verifying"];
  const current = transfer.awaiting_receiver ? "Waiting for approval"
    : transfer.phase?.name === "hashing" ? "Preparing"
      : transfer.phase?.name === "analysing" || transfer.phase?.name === "copying" ? "Comparing"
        : transfer.phase?.name === "verifying" || transfer.percentage >= 100 ? "Verifying" : "Transferring";
  const position = labels.indexOf(current);
  return labels.map((label, index) => ({
    label, state: index < position ? "done" : index === position ? "current" : "next",
  }));
}
