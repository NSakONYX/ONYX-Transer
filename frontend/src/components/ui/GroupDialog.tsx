import { useState } from "react";
import { useAction } from "../../hooks/useAction";
import { useDevices } from "../../hooks/useDevices";
import { backendApi } from "../../services/backend";
import type { DeviceGroup } from "../../types/backend";
import { AvailabilityBadge } from "./AvailabilityBadge";
import { Dialog } from "./Dialog";

export function GroupDialog({ group, onClose }: { group: DeviceGroup | null; onClose: () => void }) {
  const { devices } = useDevices();
  const [name, setName] = useState(group?.name ?? "");
  const [members, setMembers] = useState(group?.members ?? []);
  const [confirming, setConfirming] = useState(false);
  const { pending, error, run } = useAction();
  const disabled = pending !== null;

  async function save() {
    if (!name.trim()) return;
    if (await run("save", () => backendApi.saveGroup({ id: group?.id ?? null, name, members }))) onClose();
  }

  async function remove(id: string) {
    if (await run("delete", () => backendApi.deleteGroup(id))) onClose();
  }

  return (
    <Dialog title={group ? "Edit group" : "New group"} busy={disabled} onClose={onClose} onSubmit={() => void save()}>
      <label htmlFor="group-name">Name</label>
      <input id="group-name" value={name} maxLength={64} required data-autofocus disabled={disabled}
        onChange={(event) => setName(event.target.value)} />
      <fieldset className="member-list">
        <legend>Devices</legend>
        {devices.length ? devices.map((device) => (
          <label key={device.fingerprint}>
            <input type="checkbox" checked={members.includes(device.fingerprint)} disabled={disabled}
              onChange={(event) => setMembers(event.target.checked ? [...members, device.fingerprint]
                : members.filter((member) => member !== device.fingerprint))} />
            <span className="member-name" title={device.name}>{device.name}</span>
            <AvailabilityBadge value={device.availability} />
          </label>
        )) : <p className="field-note">Pair a device first.</p>}
      </fieldset>
      <p className="field-note">Groups exist only on this device. Deleting a group keeps its devices paired.</p>
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        {group && (confirming ? (
          <button className="button danger-button leading" type="button" disabled={disabled} onClick={() => void remove(group.id)}>
            {pending === "delete" ? "Deleting…" : "Confirm deletion"}
          </button>
        ) : <button className="button leading" type="button" disabled={disabled} onClick={() => setConfirming(true)}>Delete group</button>)}
        <button className="button" type="button" disabled={disabled} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={disabled || !name.trim()}>
          {pending === "save" ? "Saving…" : "Save"}
        </button>
      </div>
    </Dialog>
  );
}
