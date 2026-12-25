import type { Transfer } from "../types/backend";
import { isMoving } from "./transfers.ts";

export interface SpeedSample {
  time: number;
  bps: number;
}

const INTERVAL = 1000;
export const MAX_SAMPLES = 120;

/** Measured speeds of active transfers. They stay in memory only while a transfer is listed. */
export class SpeedLog {
  private samples = new Map<string, SpeedSample[]>();

  record(transfers: Transfer[], time: number) {
    const listed = new Set(transfers.map((transfer) => transfer.id));
    for (const id of this.samples.keys()) if (!listed.has(id)) this.samples.delete(id);
    for (const transfer of transfers) {
      // Waiting and local copying say nothing about the network.
      if (!isMoving(transfer)) continue;
      const known = this.samples.get(transfer.id) ?? [];
      const last = known[known.length - 1];
      if (last && time - last.time < INTERVAL) continue;
      this.samples.set(transfer.id, [...known.slice(1 - MAX_SAMPLES), { time, bps: Math.max(0, transfer.speed_bps) }]);
    }
  }

  get(id: string): SpeedSample[] {
    return this.samples.get(id) ?? [];
  }
}
