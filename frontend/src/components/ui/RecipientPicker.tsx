import { useState } from "react";
import { Check, Star, Users } from "lucide-react";
import { useDevices } from "../../hooks/useDevices";
import { groupNote, searchDevices, toggleRecipients } from "../../services/devices";
import { AvailabilityBadge } from "./AvailabilityBadge";

const SHORT_LIST = 8;

/** Chooses one or several devices, directly or through groups. A device is never listed twice. */
export function RecipientPicker({ selected, disabled, onChange }: {
  selected: string[];
  disabled: boolean;
  onChange: (recipients: string[]) => void;
}) {
  const { devices, groups } = useDevices();
  const [term, setTerm] = useState("");
  const [all, setAll] = useState(false);
  const found = searchDevices(devices, term);
  // Selected devices stay visible, also in the short list.
  const shown = all || term ? found
    : found.filter((device, index) => index < SHORT_LIST || selected.includes(device.fingerprint));
  const usable = groups.filter((group) => group.members.length);

  return (
    <div className="recipient-picker">
      {devices.length > SHORT_LIST && (
        <input type="search" className="text-field" placeholder="Search devices" aria-label="Search devices" maxLength={128}
          value={term} onChange={(event) => setTerm(event.target.value)} />
      )}
      {usable.length > 0 && <div className="choice-grid" role="group" aria-label="Groups">
        {usable.map((group) => (
          <button key={group.id} type="button" className="choice" disabled={disabled}
            aria-pressed={group.members.every((member) => selected.includes(member))}
            onClick={() => onChange(toggleRecipients(selected, group.members))}>
            <Users size={15} aria-hidden="true" />
            <span className="choice-text"><strong title={group.name}>{group.name}</strong>
              <span className="availability">{groupNote(group, devices)}</span></span>
            <Check size={15} className="choice-check" aria-hidden="true" />
          </button>
        ))}
      </div>}
      <div className="choice-grid" role="group" aria-label="Devices">
        {shown.map((device) => (
          <button key={device.fingerprint} type="button" className="choice" disabled={disabled}
            aria-pressed={selected.includes(device.fingerprint)}
            title={[device.name, device.name !== device.realName && device.realName, device.fingerprint.slice(0, 12), device.address]
              .filter(Boolean).join(" · ")}
            onClick={() => onChange(toggleRecipients(selected, [device.fingerprint]))}>
            <span className="choice-text"><strong>{device.name}</strong><AvailabilityBadge value={device.availability} /></span>
            {device.profile.favorite && <Star size={13} className="favorite-mark" aria-label="Favorite" />}
            <Check size={15} className="choice-check" aria-hidden="true" />
          </button>
        ))}
      </div>
      {term && !found.length && <p className="field-note" role="status">No matching devices.</p>}
      {!term && found.length > shown.length && (
        <button className="text-button" type="button" onClick={() => setAll(true)}>Show all {found.length} devices</button>
      )}
    </div>
  );
}
