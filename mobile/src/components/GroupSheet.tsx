import { useState } from "react";
import { Check, Send, Trash2 } from "lucide-react";
import { toggleRecipients } from "../../../frontend/src/services/devices.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Group } from "../services/core.ts";
import { DeviceRow } from "./DeviceRow.tsx";
import { Sheet } from "./Sheet.tsx";

interface GroupSheetProps {
  /** Missing for a new group. */
  group?: Group;
  onClose: () => void;
  onSend: (members: string[]) => void;
}

/** Creates a group, or changes its name and its devices. */
export function GroupSheet({ group, onClose, onSend }: GroupSheetProps) {
  const { state, act } = useCore();
  const [name, setName] = useState(group?.name ?? "");
  const [chosen, setChosen] = useState(group?.members ?? []);
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const paired = state.devices.filter((device) => device.paired);
  // The trust in a device can end while this is open.
  const members = chosen.filter((member) => paired.some(({ fingerprint }) => fingerprint === member));
  const changed = !group || name.trim() !== group.name
    || members.length !== group.members.length || members.some((member) => !group.members.includes(member));

  async function save() {
    if (!name.trim() || saving) return;
    setSaving(true);
    if (await act(core.saveGroup(group?.id, name.trim(), members))) onClose();
    setSaving(false);
  }

  if (group && deleting) {
    return (
      <Sheet title={`Delete “${group.name}”?`} onClose={() => setDeleting(false)} actions={<>
        <button className="button" type="button" onClick={() => setDeleting(false)}>Keep</button>
        <button className="button danger" type="button" onClick={() => void act(core.deleteGroup(group.id)).then(onClose)}>Delete</button>
      </>}>
        <p>Its devices stay paired, and nothing else changes.</p>
      </Sheet>
    );
  }
  return (
    <Sheet title={group ? group.name : "New group"} onClose={onClose} actions={<>
      {group && !changed
        ? <button className="button danger" type="button" onClick={() => setDeleting(true)}><Trash2 size={18} aria-hidden="true" />Delete</button>
        : <button className="button" type="button" onClick={onClose}>Cancel</button>}
      {group && !changed
        ? <button className="button primary" type="button" disabled={!members.length} onClick={() => onSend(members)}><Send size={18} aria-hidden="true" />Send files</button>
        : <button className="button primary" type="submit" form="group" disabled={!name.trim() || saving}>Save</button>}
    </>}>
      <form id="group" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <label htmlFor="group-name">Name</label>
        <input id="group-name" className="field" value={name} maxLength={64} placeholder="For example: Home" autoComplete="off" enterKeyHint="done"
          onChange={(event) => setName(event.target.value)} />
      </form>
      <div className="card list" role="group" aria-label="Devices in this group">
        {paired.map((device) => {
          const checked = members.includes(device.fingerprint);
          return (
            <DeviceRow key={device.fingerprint} device={device} checked={checked} onPress={() => setChosen(toggleRecipients(members, [device.fingerprint]))}>
              <span className="check" aria-hidden="true">{checked && <Check size={15} strokeWidth={3} />}</span>
            </DeviceRow>
          );
        })}
      </div>
      <p className="note">A group makes it easier to choose recipients. It exists only on this phone and gives the devices no rights. Each of them still gets a transfer of its own.</p>
    </Sheet>
  );
}
