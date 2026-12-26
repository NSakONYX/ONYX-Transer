import { useEffect, useState } from "react";
import { Bookmark, CircleAlert, CircleCheck } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { useDevices } from "../../hooks/useDevices";
import { backendApi, describeError } from "../../services/backend";
import { availabilityLabels } from "../../services/devices";
import { ruleSummary } from "../../services/exclusions";
import { formatBytes, formatFiles } from "../../services/format";
import type { Preset, SelectedFile, TransferPreset } from "../../types/backend";
import { Dialog } from "./Dialog";
import { priorityLabels } from "./QueuedTransferRow";

type Saved = Extract<Preset, { kind: "transfer" }>;

/** Saves the current selection and its options under a name. */
export function SavePresetDialog({ content, onDone, onClose }: {
  content: TransferPreset;
  onDone: (name: string) => void;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const [name, setName] = useState("");
  const { pending, error, run } = useAction();
  const same = view.snapshot?.presets.find((preset) => preset.kind === "transfer"
    && preset.name.toLowerCase() === name.trim().toLowerCase());

  async function save() {
    if (!name.trim()) return;
    if (await run("save", () => backendApi.savePreset({ id: same?.id ?? null, kind: "transfer", name: name.trim(), content }))) {
      onDone(name.trim());
    }
  }

  return (
    <Dialog title="Save as preset" busy={pending !== null} onClose={onClose} onSubmit={() => void save()}>
      <label htmlFor="preset-name">Name</label>
      <input id="preset-name" value={name} maxLength={64} required data-autofocus placeholder="For example: Development backup"
        disabled={pending !== null} onChange={(event) => setName(event.target.value)} />
      <PresetContent content={content} />
      <p className="field-note">
        A preset remembers where the files are and not their contents. It never starts a transfer, and the receiver still decides.
      </p>
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        <button className="button" type="button" disabled={pending !== null} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={pending !== null || !name.trim()}>
          {pending ? "Saving…" : same ? "Replace preset" : "Save preset"}
        </button>
      </div>
    </Dialog>
  );
}

function PresetContent({ content }: { content: TransferPreset }) {
  const { devices } = useDevices();
  const names = content.recipients.map((id) => devices.find((device) => device.fingerprint === id)?.name ?? "Unknown device");
  return (
    <dl className="detail-list">
      <dt>To</dt><dd>{names.join(", ") || "Chosen before sending"}</dd>
      <dt>Contents</dt><dd>{[...content.folders, ...content.files].slice(0, 6).join(", ")}
        {content.folders.length + content.files.length > 6 && ` and ${content.folders.length + content.files.length - 6} more`}</dd>
      <dt>Mode</dt><dd>{content.update ? "Smart Folder Update" : "Normal"}</dd>
      <dt>Priority</dt><dd>{content.priority ? priorityLabels[content.priority] : "Default of the device"}</dd>
      {content.folders.length > 0 && <><dt>Left out</dt><dd>{ruleSummary(content.exclusions)}</dd></>}
    </dl>
  );
}

function Finding({ ok, children }: { ok: boolean; children: React.ReactNode }) {
  const Icon = ok ? CircleCheck : CircleAlert;
  return <li data-ok={ok}><Icon size={15} aria-hidden="true" /><span>{children}</span></li>;
}

/** Checks everything that a preset needs before it fills in the form. */
export function UsePresetDialog({ preset, onUse, onClose }: {
  preset: Saved;
  onUse: (content: TransferPreset) => void;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const { devices } = useDevices();
  const { content } = preset;
  const { pending, error, run } = useAction();
  const [confirming, setConfirming] = useState(false);
  const [name, setName] = useState(preset.name);
  const renamed = name.trim() && name.trim() !== preset.name ? name.trim() : null;
  const [checked, setChecked] = useState<{ files: SelectedFile[]; error?: string } | null>(null);
  const online = view.status === "connected";

  useEffect(() => {
    let current = true;
    void backendApi.inspectFiles([...preset.content.folders, ...preset.content.files], preset.content.exclusions).then(
      (files) => { if (current) setChecked({ files }); },
      (reason: unknown) => { if (current) setChecked({ files: [], error: describeError(reason) }); },
    );
    return () => { current = false; };
  }, [preset]);

  const usable = checked?.files.filter((file) => !file.error) ?? [];
  const bytes = usable.reduce((sum, file) => sum + (file.bytes ?? 0), 0);
  const count = usable.reduce((sum, file) => sum + (file.folder?.files ?? 1), 0);
  const known = content.recipients.filter((id) => devices.some((device) => device.fingerprint === id));

  function use() {
    if (!usable.length) return;
    onUse({
      ...content, recipients: known,
      files: usable.filter((file) => !file.folder).map((file) => file.path),
      folders: usable.filter((file) => file.folder).map((file) => file.path),
    });
  }

  return (
    <Dialog title={preset.name} wide busy={pending !== null} onClose={onClose} onSubmit={use}>
      <div className="save-preset">
        <input className="text-field" aria-label="Name of the preset" maxLength={64} value={name} disabled={!online || pending !== null}
          onChange={(event) => setName(event.target.value)} />
        <button className="button" type="button" disabled={!online || pending !== null || !renamed}
          onClick={() => { if (renamed) void run("rename", () => backendApi.savePreset({ ...preset, name: renamed })); }}>Rename</button>
      </div>
      <PresetContent content={content} />
      <h3>Check before use</h3>
      <ul className="findings" aria-live="polite">
        {!checked && <li><span>Reading the sources…</span></li>}
        {checked?.error && <Finding ok={false}>{checked.error}</Finding>}
        {checked?.files.map((file) => <Finding key={file.path} ok={!file.error}>{file.error ? `${file.name}: ${file.error}`
          : `${file.name} · ${file.folder ? `${formatFiles(file.folder.files)} · ` : ""}${formatBytes(file.bytes)}`}</Finding>)}
        {content.recipients.map((id) => {
          const device = devices.find((item) => item.fingerprint === id);
          if (!device) return <Finding key={id} ok={false}>A device of this preset is not paired any more.</Finding>;
          const older = content.update && device.profile.folder_updates === false;
          return <Finding key={id} ok={device.availability === "available" && !device.unconfirmed && !older}>
            {device.name} · {availabilityLabels[device.availability]}{device.unconfirmed && " · Pairing unconfirmed"}
            {older && " · No Smart Folder Update when last seen"}</Finding>;
        })}
        {!content.recipients.length && <Finding ok={false}>Choose a device before sending.</Finding>}
      </ul>
      {checked && usable.length > 0 && <p className="field-note">
        {formatFiles(count)} · {formatBytes(bytes)}{known.length > 1 && ` to each of ${known.length} devices`}. Nothing is sent before you press Send.
        To change the preset, prepare the transfer, change it and save it under the same name.</p>}
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        {confirming ? <button className="button danger-button leading" type="button" disabled={!online || pending !== null}
          onClick={() => void run("delete", () => backendApi.deletePreset(preset.id)).then((done) => { if (done) onClose(); })}>Confirm deletion</button>
          : <button className="button leading" type="button" disabled={pending !== null} onClick={() => setConfirming(true)}>Delete preset</button>}
        <button className="button" type="button" disabled={pending !== null} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={!usable.length || pending !== null}>Prepare transfer</button>
      </div>
    </Dialog>
  );
}

/** The saved transfers, as one line of buttons. */
export function PresetBar({ content, disabled, onUse }: {
  /** The current selection, or nothing if there is none that could be saved. */
  content: TransferPreset | null;
  disabled: boolean;
  onUse: (content: TransferPreset) => void;
}) {
  const { view } = useBackend();
  const presets = view.snapshot?.presets.filter((preset): preset is Saved => preset.kind === "transfer") ?? [];
  const [opened, setOpened] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [notice, setNotice] = useState("");
  const preset = presets.find(({ id }) => id === opened);
  if (!presets.length && !content) return null;
  return (
    <div className="preset-bar" role="group" aria-label="Transfer presets">
      <Bookmark size={14} aria-hidden="true" /><span>Presets</span>
      {presets.map(({ id, name }) => <button key={id} type="button" className="button" disabled={disabled}
        onClick={() => { setNotice(""); setOpened(id); }}>{name}</button>)}
      {content && <button type="button" className="text-button" disabled={disabled} onClick={() => { setNotice(""); setSaving(true); }}>
        Save this selection…</button>}
      {notice && <span className="field-note" role="status">{notice}</span>}
      {saving && content && <SavePresetDialog content={content} onClose={() => setSaving(false)}
        onDone={(name) => { setSaving(false); setNotice(`Saved as “${name}”.`); }} />}
      {preset && <UsePresetDialog key={preset.id} preset={preset} onClose={() => setOpened(null)}
        onUse={(next) => { setOpened(null); onUse(next); }} />}
    </div>
  );
}
