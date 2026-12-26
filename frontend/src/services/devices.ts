import type { Device, DeviceGroup, DeviceProfile, Peer, Snapshot } from "../types/backend";
import { authenticatedPeers, localAddress } from "./transfers.ts";

export const MAX_RECIPIENTS = 32;

/** Whether a device can receive now. Without automatic discovery nothing is known. */
export type Availability = "available" | "not_receiving" | "away" | "unknown";

export const availabilityLabels: Record<Availability, string> = {
  available: "Available",
  not_receiving: "Online, not receiving",
  away: "Not available",
  unknown: "Status unknown",
};

export interface PairedDevice {
  fingerprint: string;
  /** The alias, or the name from pairing. */
  name: string;
  realName: string;
  profile: DeviceProfile;
  availability: Availability;
  /** Where the device is, or where it was last. */
  address: string | null;
  unconfirmed: boolean;
}

export function newProfile(fingerprint: string): DeviceProfile {
  return {
    fingerprint, alias: null, favorite: false, receive_directory: null, organize: "none",
    auto_accept: false, auto_accept_limit: null, priority: "normal",
    address: null, last_seen: null, paired_at: null, folder_updates: null, link_tests: "ask",
  };
}

const order: Availability[] = ["available", "not_receiving", "unknown", "away"];

function availability(reports: Device[], connected: boolean, discovery: boolean): Availability {
  if (reports.some((report) => report.receiver_available && localAddress(report.address))) return "available";
  if (reports.length) return "not_receiving";
  if (connected) return "available";
  return discovery ? "away" : "unknown";
}

type DeviceState = Pick<Snapshot, "devices" | "device_profiles" | "jobs" | "transfers" | "pending_requests" | "settings">;

/** Favorites come first, then the devices that can receive now. */
export function pairedDevices(peers: Peer[], state: DeviceState | null): PairedDevice[] {
  const profiles = new Map(state?.device_profiles.map((profile) => [profile.fingerprint, profile]));
  const connected = authenticatedPeers(state);
  return peers.map((peer) => {
    const profile = profiles.get(peer.fingerprint) ?? newProfile(peer.fingerprint);
    const reports = state?.devices.filter((device) => device.peer_id === peer.fingerprint) ?? [];
    const receiving = reports.find((report) => report.receiver_available) ?? reports[0];
    return {
      fingerprint: peer.fingerprint,
      name: profile.alias ?? peer.name,
      realName: peer.name,
      profile,
      availability: availability(reports, connected.has(peer.fingerprint), state?.settings.automatic_discovery ?? true),
      address: receiving?.address ?? profile.address,
      unconfirmed: peer.pairing_unconfirmed ?? false,
    };
  }).sort((a, b) => Number(b.profile.favorite) - Number(a.profile.favorite)
    || order.indexOf(a.availability) - order.indexOf(b.availability)
    || a.name.localeCompare(b.name) || a.fingerprint.localeCompare(b.fingerprint));
}

export function searchDevices(devices: PairedDevice[], term: string) {
  const wanted = term.trim().toLowerCase();
  return wanted ? devices.filter((device) => [device.name, device.realName, device.address ?? "", device.fingerprint]
    .some((value) => value.toLowerCase().includes(wanted))) : devices;
}

/** The names to show, with an alias instead of the name from pairing. */
export function deviceNames(peers: Peer[], profiles: DeviceProfile[]) {
  const names = new Map(peers.map((peer) => [peer.fingerprint, peer.name]));
  for (const { fingerprint, alias } of profiles) if (alias && names.has(fingerprint)) names.set(fingerprint, alias);
  return names;
}

/** Add the devices, or remove them if all of them are already selected. */
export function toggleRecipients(selected: string[], devices: string[]) {
  const all = devices.every((device) => selected.includes(device));
  return all ? selected.filter((device) => !devices.includes(device)) : [...new Set([...selected, ...devices])];
}

export function groupNote(group: DeviceGroup, devices: PairedDevice[]) {
  const available = devices.filter((device) => group.members.includes(device.fingerprint)
    && device.availability === "available").length;
  const count = group.members.length;
  return count ? `${count} ${count === 1 ? "device" : "devices"} · ${available} available` : "No devices";
}

/** What happens with devices that cannot receive now. */
export function recipientNote(recipients: PairedDevice[]) {
  const waiting = recipients.filter((device) => device.availability !== "available");
  const [first] = waiting;
  if (!first) return null;
  const subject = waiting.length === 1 ? first.name : `${waiting.length} devices`;
  const verb = waiting.length === 1 ? "is" : "are";
  return `${subject} ${verb} not available now. The transfer waits in the queue until then.`;
}

/** Devices whose version was too old for Smart Folder Update when it was last seen. */
export function olderNote(recipients: PairedDevice[]) {
  const older = recipients.filter((device) => device.profile.folder_updates === false).map((device) => device.name);
  if (!older.length) return null;
  return `${older.join(", ")} did not support Smart Folder Update when last seen. `
    + "Update ONYX Transfer there, or send the folder without this option.";
}

export function parseSize(value: string, unit: "MiB" | "GiB") {
  const size = Number(value);
  const bytes = Math.round(size * (unit === "GiB" ? 1024 ** 3 : 1024 ** 2));
  if (!value.trim() || !Number.isFinite(size) || bytes < 1024 ** 2 || bytes > 1024 ** 4) {
    throw new Error("Enter a size limit between 1 MiB and 1024 GiB.");
  }
  return bytes;
}

export function splitSize(bytes: number): { value: string; unit: "MiB" | "GiB" } {
  const unit = bytes >= 1024 ** 3 ? "GiB" : "MiB";
  const size = bytes / (unit === "GiB" ? 1024 ** 3 : 1024 ** 2);
  return { value: String(Math.round(size * 100) / 100), unit };
}
