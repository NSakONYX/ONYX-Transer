import { useId, useState } from "react";
import { FolderDown } from "lucide-react";
import { BrandMark, PageHeader } from "../components/Brand.tsx";
import { saveTargetName } from "../components/RequestSheet.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Settings, type Theme } from "../services/core.ts";
import { version } from "../../package.json";

const themes: { id: Theme; label: string }[] = [
  { id: "onyx", label: "ONYX" },
  { id: "dark", label: "Dark" },
  { id: "light", label: "Light" },
];

interface SwitchProps {
  label: string;
  note: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}

function Switch({ label, note, checked, onChange }: SwitchProps) {
  const id = useId();
  return (
    <button className="row" type="button" role="switch" aria-checked={checked} aria-labelledby={id} aria-describedby={`${id}-note`}
      onClick={() => onChange(!checked)}>
      <span className="row-text"><strong id={id}>{label}</strong><small id={`${id}-note`}>{note}</small></span>
      <span className="switch" aria-hidden="true" />
    </button>
  );
}

export function SettingsPage() {
  const { state, act, tell } = useCore();
  const { settings } = state;
  const [name, setName] = useState<string>();
  const change = (changes: Partial<Settings>) => act(core.updateSettings({ ...settings, ...changes }));

  async function saveName() {
    const value = name?.trim();
    if (!value || value === settings.device_name || await change({ device_name: value })) setName(undefined);
  }

  async function changeNotifications(notifications: boolean) {
    if (!await change({ notifications }) || !notifications) return;
    const granted = await core.requestNotifications().catch(() => false);
    if (!granted) tell("Android blocks the notifications of this app. Allow them in the system settings.");
  }

  return (
    <>
      <PageHeader title="Settings" />
      <section>
        <div className="section-heading"><h2><label htmlFor="device-name">Device name</label></h2></div>
        <form className="card" onSubmit={(event) => { event.preventDefault(); void saveName(); }}>
          <div className="field-row">
            <input id="device-name" className="field" value={name ?? settings.device_name} maxLength={64} autoComplete="off"
              autoCapitalize="off" spellCheck={false} enterKeyHint="done" onChange={(event) => setName(event.target.value)} />
            {name !== undefined && name.trim() !== settings.device_name && <button className="button primary" type="submit" disabled={!name.trim()}>Save</button>}
          </div>
          <p className="note">Other devices see this name. Use letters, digits, dots, hyphens and underscores.</p>
        </form>
      </section>

      <section>
        <div className="section-heading"><h2 id="theme">Theme</h2></div>
        <div className="themes" role="radiogroup" aria-labelledby="theme">
          {themes.map(({ id, label }) => (
            <button className="theme" type="button" role="radio" key={id} aria-checked={settings.theme === id} onClick={() => void change({ theme: id })}>
              <span className="swatch" data-palette={id} aria-hidden="true"><i /><i /><i /></span>
              {label}
            </button>
          ))}
        </div>
      </section>

      <section>
        <div className="section-heading"><h2>Received files</h2></div>
        <div className="card">
          <p className="with-icon"><FolderDown size={20} aria-hidden="true" /><strong className="file-name">{saveTargetName(settings.save_target)}</strong></p>
          <p className="note">Existing files are never replaced.</p>
          <div className="buttons">
            {settings.save_target.kind === "folder" && (
              <button className="button" type="button" onClick={() => void change({ save_target: { kind: "downloads" } })}>Use Downloads</button>
            )}
            <button className="button" type="button" onClick={() => void act(core.pickFolder())}>Choose a folder</button>
          </div>
        </div>
      </section>

      <section>
        <div className="section-heading"><h2>Receiving</h2></div>
        <div className="card list">
          <Switch label="Receive files" note="From paired devices. You confirm every transfer." checked={settings.incoming_transfers}
            onChange={(incoming_transfers) => void change({ incoming_transfers })} />
          <Switch label="Pairing requests" note="New devices can ask for a pairing." checked={settings.incoming_pairing}
            onChange={(incoming_pairing) => void change({ incoming_pairing })} />
          <Switch label="Automatic discovery" note="Find devices in this network, and be found." checked={settings.automatic_discovery}
            onChange={(automatic_discovery) => void change({ automatic_discovery })} />
          <Switch label="Notifications" note="Requests and results while the app is hidden." checked={settings.notifications}
            onChange={(notifications) => void changeNotifications(notifications)} />
        </div>
        <p className="note">Keep the app open to receive files. Android stops hidden apps, so other devices can reach this phone only for a few seconds after you leave. A running transfer continues.</p>
      </section>

      <section>
        <div className="section-heading"><h2>About</h2></div>
        <div className="card transfer-heading">
          <BrandMark />
          <div className="row-text">
            <strong>ONYX Transfer for Android</strong>
            <small>Version {version} · Preview</small>
          </div>
        </div>
        <p className="note">Files go directly to your devices through the local network. There is no account and no server.</p>
      </section>
    </>
  );
}
