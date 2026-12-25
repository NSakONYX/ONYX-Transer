import { useMemo } from "react";
import { useBackend } from "../context/BackendProvider";
import { deviceNames, pairedDevices } from "../services/devices";
import type { DeviceGroup, Peer } from "../types/backend";

const noPeers: Peer[] = [];
const noGroups: DeviceGroup[] = [];

/** Paired devices and groups with the names, choices and availability that are known here. */
export function useDevices() {
  const { view, peers } = useBackend();
  const { snapshot } = view;
  const trusted = peers?.data ?? noPeers;
  const devices = useMemo(() => pairedDevices(trusted, snapshot), [trusted, snapshot]);
  return { devices, groups: snapshot?.device_groups ?? noGroups, loaded: Boolean(peers?.data) };
}

/** Names by fingerprint, also for components that show no other details. */
export function useDeviceNames() {
  const { view, peers } = useBackend();
  const trusted = peers?.data ?? noPeers;
  const profiles = view.snapshot?.device_profiles;
  return useMemo(() => deviceNames(trusted, profiles ?? []), [trusted, profiles]);
}
