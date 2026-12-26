import { useState } from "react";
import { FolderDown, Send, Star, Trash2 } from "lucide-react";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Device, type Profile } from "../services/core.ts";
import { availability, isMoving } from "../services/transfers.ts";
import { SelectRow, Switch } from "./Controls.tsx";
import { Badge } from "./DeviceRow.tsx";
import { Fingerprint } from "./Fingerprint.tsx";
import { saveTargetName } from "./RequestSheet.tsx";
import { Sheet } from "./Sheet.tsx";

const MIB = 1024 ** 2;
const GIB = 1024 ** 3;
const limits = [
  [100 * MIB, "100 MiB"], [500 * MIB, "500 MiB"], [GIB, "1 GiB"], [5 * GIB, "5 GiB"],
  [10 * GIB, "10 GiB"], [50 * GIB, "50 GiB"], [100 * GIB, "100 GiB"],
] as const;

interface DeviceSheetProps {
  device: Device;
  profile: Profile;
  onClose: () => void;
  onSend: () => void;
}

/** A paired device and what the user has decided about it. */
export function DeviceSheet({ device, profile, onClose, onSend }: DeviceSheetProps) {
  const { state, searching, act } = useCore();
  const [removing, setRemoving] = useState(false);
  const [alias, setAlias] = useState<string>();
  const { fingerprint } = device;
  const { label, tone } = availability(device, searching);
  const busy = state.transfers.some((transfer) => transfer.peer_id === fingerprint && isMoving(transfer));
  const change = (changes: Partial<Profile>) => act(core.updateProfile(fingerprint, { ...profile, ...changes }));

  if (removing) {
    return (
      <Sheet title={`Remove ${device.name}?`} onClose={() => setRemoving(false)} actions={<>
        <button className="button" type="button" onClick={() => setRemoving(false)}>Keep</button>
        <button className="button danger" type="button" onClick={() => void act(core.removeDevice(fingerprint)).then((removed) => removed && onClose())}>Remove</button>
      </>}>
        <p>The device can no longer send files to this phone, and you can no longer send files to it. Its name, save location and Auto-Accept are forgotten. To undo this, pair it again.</p>
        <p className="note">Remove this phone on the other device too.</p>
      </Sheet>
    );
  }
  return (
    <Sheet title={device.name} onClose={onClose} actions={<>
      <button className="button danger" type="button" disabled={busy} onClick={() => setRemoving(true)}><Trash2 size={18} aria-hidden="true" />Remove</button>
      <button className="button primary" type="button" onClick={onSend}><Send size={18} aria-hidden="true" />Send files</button>
    </>}>
      <div className="transfer-heading">
        <div className="row-text">
          <Badge tone={tone}>{label}</Badge>
          <small>{device.device_name === device.name ? "" : `${device.device_name} · `}{device.address ?? "Unknown address"}</small>
        </div>
        <button className="icon-button favorite" type="button" aria-pressed={profile.favorite} aria-label="Favorite"
          onClick={() => void change({ favorite: !profile.favorite })}><Star size={22} aria-hidden="true" /></button>
      </div>

      <form onSubmit={(event) => {
        event.preventDefault();
        void change({ alias: alias?.trim() || null }).then((saved) => saved && setAlias(undefined));
      }}>
        <label htmlFor="alias"><small>Name on this phone</small></label>
        <div className="field-row">
          <input id="alias" className="field" value={alias ?? profile.alias ?? ""} placeholder={device.device_name} maxLength={64}
            autoComplete="off" enterKeyHint="done" onChange={(event) => setAlias(event.target.value)} />
          {alias !== undefined && alias.trim() !== (profile.alias ?? "") && <button className="button primary" type="submit">Save</button>}
        </div>
      </form>

      <div className="card list">
        <div className="row">
          <FolderDown className="accent" size={20} aria-hidden="true" />
          <span className="row-text">
            <strong>Save location</strong>
            <small>{profile.save_target ? saveTargetName(profile.save_target) : "As in the settings"}</small>
          </span>
          {profile.save_target && <button className="text-button" type="button" onClick={() => void change({ save_target: null })}>Reset</button>}
          <button className="text-button" type="button" onClick={() => void act(core.pickFolder(fingerprint))}>Choose</button>
        </div>
        <Switch label="Auto-Accept" checked={profile.auto_accept} disabled={device.pairing_unconfirmed && !profile.auto_accept}
          note="Receive files from this device without asking."
          onChange={(auto_accept) => void change({ auto_accept })} />
        {profile.auto_accept && (
          <SelectRow label="Size limit" value={String(profile.auto_accept_limit)}
            options={[
              ...limits.map(([bytes, name]) => ({ value: String(bytes), label: name })),
              ...(limits.some(([bytes]) => bytes === profile.auto_accept_limit) ? []
                : [{ value: String(profile.auto_accept_limit), label: `${(profile.auto_accept_limit / GIB).toFixed(1)} GiB` }]),
            ]}
            onChange={(limit) => void change({ auto_accept_limit: Number(limit) })} />
        )}
      </div>
      {profile.auto_accept && <p className="note">You are still asked if a name already exists, the limit is exceeded, space is short, or a transfer is resumed. Received files are never opened. Removing or pairing the device again turns this off.</p>}

      <div><small>Identity</small><Fingerprint value={fingerprint} /></div>
      {device.pairing_unconfirmed && <p className="note">It is unknown whether the other device has finished the pairing. If sending does not work, pair again. Auto-Accept needs a confirmed pairing.</p>}
      {busy && <p className="note">The device cannot be removed while a transfer with it is running or waiting.</p>}
    </Sheet>
  );
}
