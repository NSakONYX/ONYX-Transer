/** The words and rules of ONYX Link. The desktop and the mobile app share this file. */
import type { Latency, LinkProblem, LinkReport, LocalReport, Measurement, RemoteDevice, SpeedTest } from "../types/backend";

const decimal = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
const precise = new Intl.NumberFormat("en", { maximumFractionDigits: 2 });

export function formatBits(bytesPerSecond: number) {
  const megabits = bytesPerSecond * 8 / 1e6;
  return `${megabits < 10 ? decimal.format(megabits) : Math.round(megabits).toLocaleString("en")} Mbit/s`;
}

export function formatMilliseconds(value: number) {
  return `${(value < 10 ? precise : decimal).format(value)} ms`;
}

export const linkStages: Record<LinkReport["stage"], string> = {
  connecting: "Connecting",
  connected: "Measuring the response time",
  waiting: "Waiting for approval on the other device",
  upload: "Testing the upload",
  download: "Testing the download",
  finished: "Finished",
};

export const protocolNames: Record<string, string> = {
  "onyx-folder-update/1": "Smart Folder Update",
  "onyx-folders/1": "Folders",
  "onyx-files/2": "Files with a choice",
  "onyx-files/1": "Several files",
  "onyx-link/1": "ONYX Link",
  "onyx-requests/1": "File requests",
  "onyx-receipts/1": "Single files with resume",
};

export function protocolName(protocol: string) {
  const name = protocolNames[protocol];
  return name ? `${name} (${protocol})` : protocol;
}

interface Explanation {
  title: string;
  /** What can have caused it. The check cannot tell which one applies. */
  causes: string[];
}

const DIFFERENT_NETWORK = "The devices are in different networks, or in a guest network that separates its devices.";
const ANOTHER_ADDRESS = "The device has another address now. Refresh the devices or connect by IP.";
const PHONE = "On a phone: Android has stopped the app in the background. Open ONYX Transfer there.";

const explanations: Record<string, Explanation> = {
  refused: {
    title: "The device answers, but not ONYX Transfer",
    causes: [
      "ONYX Transfer is closed there, or incoming transfers are turned off.",
      "Its receiver could not start, for example because another program uses the port.",
      PHONE,
    ],
  },
  timeout: {
    title: "The device does not answer",
    causes: [
      "The device is off, asleep or not in the network.", ANOTHER_ADDRESS, DIFFERENT_NETWORK,
      "Something on the way discards the connection without an answer. That can be a firewall, but this check cannot see it.",
    ],
  },
  unreachable: {
    title: "There is no way to the device",
    causes: ["One of the devices has left the network.", ANOTHER_ADDRESS, DIFFERENT_NETWORK],
  },
  not_allowed: {
    title: "This system did not allow the connection",
    causes: ["A setting or a program on this device restricts connections of ONYX Transfer."],
  },
  connection: {
    title: "The connection was lost",
    causes: ["The network was interrupted, or a device has changed its network.", PHONE],
  },
  closed: {
    title: "The other device ended the connection",
    causes: ["ONYX Transfer was closed or restarted there.", "This device is not paired there any more.", PHONE],
  },
  clock: {
    title: "The clocks of the devices do not match",
    causes: ["The date or the time of one of the devices is wrong, so its certificate is not valid."],
  },
  not_trusted: {
    title: "The other device does not trust this one",
    causes: ["The pairing was removed there. Remove it here as well and pair the devices again."],
  },
  identity: {
    title: "Another device answers at this address",
    causes: [ANOTHER_ADDRESS, "ONYX Transfer was set up again there. Pair the devices again only if you know why its identity has changed."],
  },
  incompatible: {
    title: "The devices have no protocol in common",
    causes: ["One of the apps is much older. Update ONYX Transfer on both devices."],
  },
  not_onyx: {
    title: "Something other than ONYX Transfer answers",
    causes: ["Another program uses this port there.", ANOTHER_ADDRESS],
  },
  secure_connection: {
    title: "The secure connection failed",
    causes: ["Another program answers at this address.", "The connection was changed or interrupted on its way."],
  },
  older_version: { title: "The other device has an older version", causes: [] },
  cancelled: { title: "The check was cancelled", causes: [] },
  declined: { title: "The speed test was declined", causes: [] },
  expired: { title: "Nobody has answered the speed test", causes: [] },
  busy: { title: "The other device is busy", causes: [] },
  too_soon: { title: "The other device needs a break", causes: [] },
};

/** The connection itself works. Only a speed test did not take place. */
const reached = ["older_version", "cancelled", "declined", "expired", "busy", "too_soon"];

export function explainProblem({ code }: LinkProblem) {
  const { title, causes } = explanations[code] ?? { title: "The check failed", causes: [] };
  return { title, causes, serious: !reached.includes(code) };
}

export type LinkHealth = "unknown" | "checking" | "secure" | "problem";

/** What the last or the current check says about the connection. */
export function linkHealth(checking: boolean, report: LinkReport | null | undefined): LinkHealth {
  if (report?.remote && !(report.problem && explainProblem(report.problem).serious)) return "secure";
  if (checking) return "checking";
  if (!report) return "unknown";
  return report.problem && !explainProblem(report.problem).serious ? "unknown" : "problem";
}

/** How even the speed was, in percent. */
export function stabilityLabel(stability: number | null | undefined) {
  if (stability === null || stability === undefined) return null;
  const word = stability >= 90 ? "Steady" : stability >= 75 ? "Mostly steady" : "Varying";
  return `${word} (${Math.round(stability)}%)`;
}

interface Limits {
  send_limit: number | null;
  receive_limit: number | null;
}

const lower = (first: number | null, second: number | null) =>
  first === null ? second : second === null ? first : Math.min(first, second);

/** The bandwidth limits that both devices have set, in bytes per second. */
export function linkLimits(own: Limits, remote: RemoteDevice | null | undefined) {
  return {
    upload: lower(own.send_limit, remote?.receive_limit ?? null),
    download: lower(own.receive_limit, remote?.send_limit ?? null),
  };
}

export type Bottleneck = "bandwidth" | "network" | "read" | "write" | "hash";

const bottlenecks: Record<Bottleneck, string> = {
  bandwidth: "a bandwidth limit in the settings",
  network: "the network",
  read: "reading from this storage",
  write: "writing to this storage",
  hash: "calculating SHA-256 on this device",
};

/**
 * What probably limits a transfer in one direction. The parts of a transfer run at the same
 * time, so the slowest one sets the pace. Nothing is known about the storage of the other
 * device. Without a measured network speed there is no answer.
 */
export function likelyLimit(direction: "upload" | "download", speed: SpeedTest | null | undefined,
  local: LocalReport | null | undefined, limits: { upload: number | null; download: number | null }): Bottleneck | null {
  const network = speed?.[direction]?.average_bps;
  if (!network) return null;
  const limit = limits[direction];
  if (limit !== null && network >= limit * 0.85) return "bandwidth";
  const storage: [Bottleneck, number | null | undefined][] = direction === "upload"
    // A value from memory says nothing about the storage.
    ? [["read", local?.read_cached ? null : local?.read_bps], ["hash", local?.hash_bps]]
    : [["write", local?.write_bps], ["hash", local?.hash_bps]];
  let slowest: Bottleneck = "network";
  let lowest = network;
  for (const [part, value] of storage) {
    if (value && value < lowest) {
      slowest = part;
      lowest = value;
    }
  }
  return slowest;
}

/** Always an estimate, so it is never worded as a result. */
export function limitNotes(upload: Bottleneck | null, download: Bottleneck | null) {
  if (upload && upload === download) return [`Sending and receiving are probably limited by ${bottlenecks[upload]}.`];
  return [
    ...(upload ? [`Sending is probably limited by ${bottlenecks[upload]}.`] : []),
    ...(download ? [`Receiving is probably limited by ${bottlenecks[download]}.`] : []),
  ];
}

const UNEVEN = "A weak Wi-Fi signal, other traffic or the power saving of a phone can be the reason.";
const LITTLE_SPACE = 1024 ** 3;

/** What was measured and is unusual in a local network. No check can see the reason for it. */
export function linkSigns(latency: Latency | null | undefined, speed: SpeedTest | null | undefined,
  local: LocalReport | null | undefined) {
  const signs: string[] = [];
  if (latency && latency.median_ms >= 30) signs.push(`The other device takes long to answer for a local network. ${UNEVEN}`);
  else if (latency && latency.jitter_ms >= 15) signs.push(`The response time varies a lot. ${UNEVEN}`);
  const varying = (["upload", "download"] as const).filter((direction) => (speed?.[direction]?.stability ?? 100) < 60);
  if (varying.length) signs.push(`The speed of the ${varying.join(" and the ")} varied a lot during the test. ${UNEVEN}`);
  if (local?.free_bytes != null && local.free_bytes < LITTLE_SPACE) signs.push("There is little free space on this device, so receiving can fail.");
  return signs;
}

export const SAMPLE_SECONDS = 0.25;

/** The speeds of a running test, which only arrive one by one. */
export interface LiveSpeeds {
  upload: number[];
  download: number[];
}

export const noSpeeds: LiveSpeeds = { upload: [], download: [] };

export function addSpeed(speeds: LiveSpeeds, { stage, current_bps }: LinkReport): LiveSpeeds {
  if (stage !== "upload" && stage !== "download" || !current_bps) return speeds;
  // A test takes at most ten seconds.
  if (speeds[stage].length >= 80) return speeds;
  return { ...speeds, [stage]: [...speeds[stage], current_bps] };
}

export const averageOf = (measurement: Measurement | null | undefined) => measurement?.average_bps ?? null;

export function latencyNote({ jitter_ms, min_ms, max_ms }: Latency) {
  return `±${formatMilliseconds(jitter_ms)} · ${formatMilliseconds(min_ms)} to ${formatMilliseconds(max_ms)}`;
}

export const localStages: Record<LocalReport["stage"], string> = {
  writing: "Writing test data", reading: "Reading test data", hashing: "Calculating SHA-256", finished: "Finished",
};

/** The platform names that the engines report. */
export const platformNames: Record<string, string> = {
  windows: "Windows", linux: "Linux", macos: "macOS", android: "Android", ios: "iOS",
};
