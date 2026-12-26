import { useState } from "react";
import { Bookmark, ChevronRight, Trash2 } from "lucide-react";
import { countRules, ruleSummary } from "../../../frontend/src/services/exclusions.ts";
import type { Rules } from "../../../frontend/src/types/backend.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Prepared, type Preset } from "../services/core.ts";
import { availability, countItems, describeFiles } from "../services/transfers.ts";
import { Badge } from "./DeviceRow.tsx";
import { FileList } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";

type Saved = Extract<Preset, { kind: "transfer" }>;

interface ContentProps {
  recipients: string[];
  items: { name: string; folder?: unknown }[];
  update: boolean;
  exclusions: Rules;
}

function Content({ recipients, items, update, exclusions }: ContentProps) {
  const { state, searching } = useCore();
  return (
    <dl className="details">
      <div><dt>To</dt><dd>
        {recipients.map((id) => {
          const device = state.devices.find(({ fingerprint, paired }) => paired && fingerprint === id);
          if (!device) return <span className="recipient" key={id}>A device that is not paired any more</span>;
          const { label, tone } = availability(device, searching);
          return <span className="recipient" key={id}>{device.name} <Badge tone={tone}>{label}</Badge></span>;
        })}
        {!recipients.length && "Chosen before sending"}
      </dd></div>
      {items.some((item) => item.folder) && <>
        <div><dt>Mode</dt><dd>{update ? "Only changes (Smart Folder Update)" : "Normal"}</dd></div>
        <div><dt>Left out</dt><dd>{ruleSummary(countRules(exclusions) ? exclusions : null)}</dd></div>
      </>}
    </dl>
  );
}

/** Saves the current selection and its options under a name. */
export function SavePresetSheet({ recipients, update, onClose }: { recipients: string[]; update: boolean; onClose: () => void }) {
  const { state, act, tell } = useCore();
  const [name, setName] = useState("");
  const { selection, exclusions, presets } = state;
  const same = presets.some((preset) => preset.kind === "transfer" && preset.name.toLowerCase() === name.trim().toLowerCase());
  return (
    <Sheet title="Save as preset" onClose={onClose} actions={<>
      <button className="button" type="button" onClick={onClose}>Back</button>
      <button className="button primary" type="submit" form="save-preset" disabled={!name.trim()}>{same ? "Replace preset" : "Save preset"}</button>
    </>}>
      <form id="save-preset" onSubmit={(event) => {
        event.preventDefault();
        void act(core.saveTransfer(name.trim(), recipients, update)).then((saved) => {
          if (!saved) return;
          tell(`“${name.trim()}” is saved. You find it on the Transfer page.`);
          onClose();
        });
      }}>
        <label htmlFor="preset-name">Name</label>
        <input id="preset-name" className="field" value={name} maxLength={60} placeholder="For example: Send photos" autoComplete="off" enterKeyHint="done"
          onChange={(event) => setName(event.target.value)} />
      </form>
      <p className="lead">{countItems(selection)}: {describeFiles(selection)}</p>
      <Content recipients={recipients} items={selection} update={update} exclusions={exclusions} />
      <p className="note">A preset remembers what to send and not the contents. It never starts a transfer, and the receiver still decides. Android can end the access to single files, but folders usually stay available.</p>
    </Sheet>
  );
}

/** Shows what a preset does before it replaces the current selection. */
export function UsePresetSheet({ preset, onUse, onClose }: { preset: Saved; onUse: (prepared: Prepared) => void; onClose: () => void }) {
  const { state, act } = useCore();
  const [name, setName] = useState<string>();
  const [deleting, setDeleting] = useState(false);
  const [working, setWorking] = useState(false);
  const { recipients, sources, update, exclusions } = preset.content;
  // Only folders have a mark, as in a selection.
  const items = sources.map((source) => ({ name: source.name, bytes: null, folder: source.folder ? {} : undefined }));

  async function use() {
    setWorking(true);
    if (!await act(core.usePreset(preset.id).then(onUse))) setWorking(false);
  }

  if (deleting) {
    return (
      <Sheet title={`Delete “${preset.name}”?`} onClose={() => setDeleting(false)} actions={<>
        <button className="button" type="button" onClick={() => setDeleting(false)}>Keep</button>
        <button className="button danger" type="button" onClick={() => void act(core.deletePreset(preset.id)).then(onClose)}>Delete</button>
      </>}>
        <p>Your files stay as they are.</p>
      </Sheet>
    );
  }
  return (
    <Sheet title={preset.name} onClose={onClose} actions={<>
      <button className="button danger" type="button" disabled={working} onClick={() => setDeleting(true)}><Trash2 size={18} aria-hidden="true" />Delete</button>
      <button className="button primary" type="button" disabled={working} onClick={() => void use()}>{working ? "Checking…" : "Prepare transfer"}</button>
    </>}>
      <form className="field-row" onSubmit={(event) => {
        event.preventDefault();
        void act(core.renamePreset(preset.id, name?.trim() ?? "")).then((renamed) => renamed && setName(undefined));
      }}>
        <input className="field" aria-label="Name of the preset" value={name ?? preset.name} maxLength={60} autoComplete="off" enterKeyHint="done"
          onChange={(event) => setName(event.target.value)} />
        {name !== undefined && name.trim() !== "" && name.trim() !== preset.name && <button className="button" type="submit">Rename</button>}
      </form>
      <Content recipients={recipients} items={items} update={update} exclusions={exclusions} />
      <FileList files={items} note={(item) => (item.folder ? "Folder" : "File")} />
      <p className="note">{state.selection.length > 0 && "This replaces the current selection. "}The app checks what it can still read and shows a summary. Nothing is sent before you press Send. To change the preset, prepare it, change the selection and save it under the same name.</p>
    </Sheet>
  );
}

/** The saved transfers. */
export function PresetList({ presets, onShow }: { presets: Saved[]; onShow: (id: string) => void }) {
  return (
    <div className="card list">
      {presets.map((preset) => (
        <button className="row" type="button" key={preset.id} onClick={() => onShow(preset.id)}>
          <span className="row-icon"><Bookmark size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong className="one-line">{preset.name}</strong>
            <small className="one-line">{describeFiles(preset.content.sources)}{preset.content.update ? " · Only changes" : ""}</small></span>
          <ChevronRight className="muted" size={20} aria-hidden="true" />
        </button>
      ))}
    </div>
  );
}
