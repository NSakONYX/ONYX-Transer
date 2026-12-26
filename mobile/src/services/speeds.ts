/** The recent speed of running transfers. Only the open page needs it, so nobody stores it. */
const SAMPLES = 180;
const INTERVAL = 1000;

interface Recording {
  /** Bytes per second, one for every second. */
  samples: number[];
  last: number;
}

const recordings = new Map<string, Recording>();

export function recordSpeed(transfers: { id: string; speed: number }[]) {
  const now = Date.now();
  for (const id of recordings.keys()) {
    if (!transfers.some((transfer) => transfer.id === id)) recordings.delete(id);
  }
  for (const { id, speed } of transfers) {
    const recording = recordings.get(id) ?? { samples: [], last: 0 };
    if (speed <= 0 || now - recording.last < INTERVAL) continue;
    recordings.set(id, { samples: [...recording.samples, speed].slice(-SAMPLES), last: now });
  }
}

export function speedsOf(id: string): number[] {
  return recordings.get(id)?.samples ?? [];
}
