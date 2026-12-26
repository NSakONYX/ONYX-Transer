import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Activity, FileInput } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { parseSize, splitSize } from "../../services/devices";
import { organizeChoices } from "../../services/organize";
import type { PairedDevice } from "../../services/devices";
import { formatDate } from "../../services/format";
import { authenticatedPeers } from "../../services/transfers";
import type { DeviceProfile, ProfileChanges } from "../../types/backend";
import { AvailabilityBadge } from "./AvailabilityBadge";
import { Dialog } from "./Dialog";
import { Fingerprint } from "./Fingerprint";
import { priorityLabels } from "./QueuedTransferRow";
import { Select } from "./Select";

const DEFAULT_LIMIT = 1024 ** 3;

function toDraft(profile: DeviceProfile) {
  const limit = splitSize(profile.auto_accept_limit ?? DEFAULT_LIMIT);
  return {
    alias: profile.alias ?? "",
    favorite: profile.favorite,
    receive_directory: profile.receive_directory,
    organize: profile.organize,
    auto_accept: profile.auto_accept,
    limit: limit.value,
    unit: limit.unit,
    priority: profile.priority,
    link_tests: profile.link_tests,
  };
}

/** What is known about a paired device, and how this computer treats it. */
export function DeviceProfileDialog({ device, onRemove, onCheck, onLink, onRequest, onClose }: {
  device: PairedDevice;
  onLink: () => void;
  onRequest: () => void;
  onRemove: () => void;
  onCheck: () => void;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const { profile } = device;
  // The profile can change meanwhile, for example its last address. The choices of the user stay.
  const [initial] = useState(() => toDraft(profile));
  const [draft, setDraft] = useState(initial);
  const { pending, error, run } = useAction();
  const online = view.status === "connected";
  const disabled = !online || pending !== null;
  const edit = (changes: Partial<typeof draft>) => setDraft({ ...draft, ...changes });
  const dirty = JSON.stringify(draft) !== JSON.stringify(initial);
  const limitChanged = draft.limit !== initial.limit || draft.unit !== initial.unit;

  async function chooseFolder() {
    await run("choose", async () => {
      const directory = await open({
        directory: true, multiple: false, title: `Choose a folder for files from ${device.name}`,
        defaultPath: draft.receive_directory ?? view.snapshot?.settings.receive_directory,
      });
      if (directory !== null) edit({ receive_directory: directory });
    });
  }

  async function save() {
    if (!dirty) return;
    const saved = await run("save", async () => {
      const changes: ProfileChanges = {};
      if (draft.alias !== initial.alias) changes.alias = draft.alias.trim() || null;
      if (draft.favorite !== initial.favorite) changes.favorite = draft.favorite;
      if (draft.receive_directory !== initial.receive_directory) changes.receive_directory = draft.receive_directory;
      if (draft.organize !== initial.organize) changes.organize = draft.organize;
      if (draft.priority !== initial.priority) changes.priority = draft.priority;
      if (draft.link_tests !== initial.link_tests) changes.link_tests = draft.link_tests;
      if (draft.auto_accept !== initial.auto_accept) changes.auto_accept = draft.auto_accept;
      // The limit that the user sees when turning Auto-Accept on is the one that applies.
      if (draft.auto_accept && (limitChanged || !initial.auto_accept)) {
        changes.auto_accept_limit = parseSize(draft.limit, draft.unit);
      }
      await backendApi.changeProfile(device.fingerprint, changes);
    });
    if (saved) onClose();
  }

  return (
    <Dialog title="Device profile" wide busy={pending === "save"} onClose={onClose} onSubmit={() => void save()}>
      <div className="profile-heading">
        <strong title={device.name}>{device.name}</strong>
        <AvailabilityBadge value={device.availability} />
      </div>
      <dl className="detail-list">
        {device.name !== device.realName && <><dt>Name on the device</dt><dd>{device.realName}</dd></>}
        <dt>Trust</dt><dd>{device.unconfirmed ? "Saved here, but the other device did not confirm the pairing"
          : profile.paired_at ? `Paired ${formatDate(profile.paired_at)}` : "Paired"}
          {authenticatedPeers(view.snapshot).has(device.fingerprint) && " · Identity verified for current activity"}</dd>
        <dt>Last address</dt><dd>{device.address ?? "Not known yet"}
          {profile.address && <> <button className="text-button" type="button" disabled={disabled} onClick={onCheck}>Check connection</button></>}</dd>
        <dt>Last active</dt><dd>{profile.last_seen ? formatDate(profile.last_seen) : "Not recorded yet"}</dd>
        {profile.folder_updates !== null && <><dt>Smart Folder Update</dt>
          <dd>{profile.folder_updates ? "Supported" : "Not supported when last seen"}</dd></>}
        <dt>Fingerprint</dt><dd><Fingerprint value={device.fingerprint} /></dd>
      </dl>
      <div className="button-group profile-actions">
        <button className="button" type="button" disabled={pending !== null} onClick={onLink}>
          <Activity size={14} aria-hidden="true" /> ONYX Link</button>
        <button className="button" type="button" disabled={disabled} onClick={onRequest}>
          <FileInput size={14} aria-hidden="true" /> Request files</button>
      </div>

      <div className="settings-group">
        <div className="settings-row">
          <label htmlFor="profile-alias">Local name</label>
          <input id="profile-alias" value={draft.alias} placeholder={device.realName} maxLength={64} disabled={disabled}
            onChange={(event) => edit({ alias: event.target.value })} />
        </div>
        <div className="settings-row">
          <label htmlFor="profile-favorite">Favorite</label>
          <input id="profile-favorite" className="settings-checkbox" type="checkbox" checked={draft.favorite} disabled={disabled}
            onChange={(event) => edit({ favorite: event.target.checked })} />
        </div>
        <div className="settings-row">
          <label htmlFor="profile-priority">Priority of transfers to it</label>
          <Select id="profile-priority" value={draft.priority} disabled={disabled}
            onChange={(event) => edit({ priority: event.target.value as DeviceProfile["priority"] })}>
            {Object.entries(priorityLabels).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
          </Select>
        </div>
        <div className="settings-row">
          <label htmlFor="profile-link-tests">Speed tests from this device</label>
          <Select id="profile-link-tests" value={draft.link_tests} disabled={disabled}
            onChange={(event) => edit({ link_tests: event.target.value as DeviceProfile["link_tests"] })}>
            <option value="ask">Ask every time</option>
            <option value="always">Always allow</option>
            <option value="never">Never allow</option>
          </Select>
        </div>
      </div>

      <h3>Receiving from this device</h3>
      <div className="settings-group">
        <div className="settings-row">
          <span id="profile-folder-label">Folder</span>
          <div className="directory-choice">
            <span title={draft.receive_directory ?? undefined}>{draft.receive_directory ?? "The usual receive folder"}</span>
            <button className="button" type="button" disabled={disabled} aria-describedby="profile-folder-label"
              onClick={() => void chooseFolder()}>Choose</button>
            {draft.receive_directory !== null && <button className="text-button" type="button" disabled={disabled}
              onClick={() => edit({ receive_directory: null })}>Reset</button>}
          </div>
        </div>
        <div className="settings-row">
          <label htmlFor="profile-organize">Subfolders</label>
          <Select id="profile-organize" value={draft.organize} disabled={disabled}
            onChange={(event) => edit({ organize: event.target.value as DeviceProfile["organize"] })}>
            <option value="none">As in the settings</option>
            <option value="off">None</option>
            {organizeChoices.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
          </Select>
        </div>
        <div className="settings-row">
          <label htmlFor="profile-auto-accept">Auto-Accept</label>
          <input id="profile-auto-accept" className="settings-checkbox" type="checkbox" aria-describedby="auto-accept-note"
            checked={draft.auto_accept} disabled={disabled || (device.unconfirmed && !draft.auto_accept)}
            onChange={(event) => edit({ auto_accept: event.target.checked })} />
        </div>
        {draft.auto_accept && <div className="settings-row">
          <label htmlFor="profile-limit">Largest transfer to accept</label>
          <div className="size-field">
            <input id="profile-limit" type="number" min="0" step="any" required value={draft.limit} disabled={disabled}
              onChange={(event) => edit({ limit: event.target.value })} />
            <Select aria-label="Unit of the size limit" value={draft.unit} disabled={disabled}
              onChange={(event) => edit({ unit: event.target.value as "MiB" | "GiB" })}>
              <option>MiB</option><option>GiB</option>
            </Select>
          </div>
        </div>}
      </div>
      <p className="field-note" id="auto-accept-note">
        Auto-Accept saves files and folders from this device without asking you first. It never replaces existing files or
        opens received ones. Larger transfers, resumed transfers and Smart Folder Updates still ask.
      </p>
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        <button className="button leading" type="button" disabled={pending !== null} onClick={onRemove}>Remove trust</button>
        <button className="button" type="button" disabled={pending === "save"} onClick={onClose}>{dirty ? "Cancel" : "Close"}</button>
        <button className="button primary-button" type="submit" disabled={disabled || !dirty}>
          {pending === "save" ? "Saving…" : "Save"}
        </button>
      </div>
    </Dialog>
  );
}
