import { useEffect, useState } from "react";
import { BatteryWarning, BellOff, FolderDown } from "lucide-react";
import { organizeChoices } from "../../../frontend/src/services/organize.ts";
import { BrandMark, PageHeader } from "../components/Brand.tsx";
import { LimitRow, SelectRow, Switch } from "../components/Controls.tsx";
import { saveTargetName } from "../components/RequestSheet.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Settings, type Theme } from "../services/core.ts";
import { version } from "../../package.json";

const themes: { id: Theme; label: string }[] = [
  { id: "onyx", label: "ONYX" },
  { id: "dark", label: "Dark" },
  { id: "light", label: "Light" },
];

/** What Android allows the hidden app. The user can change it outside of the app at any time. */
function useBackground() {
  const [background, setBackground] = useState<{ notifications: boolean; unrestricted: boolean }>();
  useEffect(() => {
    const read = () => { if (!document.hidden) core.background().then(setBackground, () => undefined); };
    read();
    document.addEventListener("visibilitychange", read);
    window.addEventListener("focus", read);
    return () => {
      document.removeEventListener("visibilitychange", read);
      window.removeEventListener("focus", read);
    };
  }, []);
  return background;
}

function KeepReceiverSheet({ onClose, onConfirm }: { onClose: () => void; onConfirm: () => void }) {
  return (
    <Sheet title="Keep the receiver available?" onClose={onClose} actions={<>
      <button className="button" type="button" onClick={onClose}>Not now</button>
      <button className="button primary" type="button" onClick={onConfirm}>Turn on</button>
    </>}>
      <p>Paired devices can then reach this phone while the app is not open. You still confirm every transfer, unless you have turned on Auto-Accept for a device.</p>
      <ul className="bullets">
        <li>A notification stays visible as long as the receiver runs. You can stop it there.</li>
        <li>It uses some battery, mostly while the phone is in use.</li>
        <li>After a restart of the phone, it stays off until you open the app.</li>
        <li>Android can still pause it to save energy, above all when the phone lies unused for a long time.</li>
      </ul>
    </Sheet>
  );
}

export function SettingsPage() {
  const { state, act, tell } = useCore();
  const { settings } = state;
  const background = useBackground();
  const [name, setName] = useState<string>();
  const [confirming, setConfirming] = useState(false);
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

  async function keepReceiver() {
    setConfirming(false);
    // Without the notification, the user could not see that the receiver runs.
    const granted = await core.requestNotifications().catch(() => false);
    if (granted) await change({ keep_receiver: true });
    else tell("The receiver needs a visible notification. Allow notifications of this app in the system settings first.");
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
        <div className="section-heading"><h2>Receiving</h2></div>
        <div className="card list">
          <Switch label="Receive files" note="From paired devices. You confirm every transfer." checked={settings.incoming_transfers}
            onChange={(incoming_transfers) => void change({ incoming_transfers })} />
          <Switch label="Keep receiver available" disabled={!settings.incoming_transfers && !settings.keep_receiver}
            note={settings.keep_receiver ? "Also while the app is not open. A notification shows it." : "Only while the app is open, and for a few seconds after."}
            checked={settings.keep_receiver} onChange={(keep) => (keep ? setConfirming(true) : void change({ keep_receiver: false }))} />
          {settings.keep_receiver && background && !background.unrestricted && (
            <button className="row" type="button" onClick={() => void act(core.openSystemSettings("battery"))}>
              <BatteryWarning className="warn" size={20} aria-hidden="true" />
              <span className="row-text"><strong>Android saves energy here</strong><small>An unused phone may not answer. You can turn off the battery optimization for ONYX Transfer.</small></span>
            </button>
          )}
          <div className="row">
            <FolderDown className="accent" size={20} aria-hidden="true" />
            <span className="row-text"><strong>Save location</strong><small>{saveTargetName(settings.save_target)}</small></span>
            {settings.save_target.kind === "folder" && (
              <button className="text-button" type="button" onClick={() => void change({ save_target: { kind: "downloads" } })}>Reset</button>
            )}
            <button className="text-button" type="button" onClick={() => void act(core.pickFolder())}>Choose</button>
          </div>
          <SelectRow label="Subfolders" value={settings.organize} onChange={(organize) => void change({ organize })}
            note={organizeChoices.find(({ value }) => value === settings.organize)?.example ?? "All files directly in the save location"}
            options={[{ value: "none", label: "None" }, ...organizeChoices.map(({ value, label }) => ({ value, label }))]} />
        </div>
        <p className="note">Existing files are never replaced. Subfolders apply to new transfers, and files that are already there stay where they are. A device can have its own save location, subfolders and Auto-Accept.</p>
      </section>

      <section>
        <div className="section-heading"><h2>Connections</h2></div>
        <div className="card list">
          <Switch label="Automatic discovery" note="Find devices in this network, and be found." checked={settings.automatic_discovery}
            onChange={(automatic_discovery) => void change({ automatic_discovery })} />
          <Switch label="Pairing requests" note="New devices can ask for a pairing while the app is open." checked={settings.incoming_pairing}
            onChange={(incoming_pairing) => void change({ incoming_pairing })} />
        </div>
      </section>

      <section>
        <div className="section-heading"><h2>Notifications</h2></div>
        <div className="card list">
          <Switch label="Notifications" note="Requests, results and problems while the app is hidden." checked={settings.notifications}
            onChange={(notifications) => void changeNotifications(notifications)} />
          {background && !background.notifications && (settings.notifications || settings.keep_receiver) && (
            <button className="row" type="button" onClick={() => void act(core.openSystemSettings("notifications"))}>
              <BellOff className="warn" size={20} aria-hidden="true" />
              <span className="row-text"><strong>Android blocks the notifications</strong><small>Allow them in the system settings.</small></span>
            </button>
          )}
        </div>
      </section>

      <section>
        <div className="section-heading"><h2>Speed limits</h2></div>
        <div className="card list">
          <LimitRow label="Sending" value={settings.send_limit} onChange={(send_limit) => change({ send_limit })} />
          <LimitRow label="Receiving" value={settings.receive_limit} onChange={(receive_limit) => change({ receive_limit })} />
        </div>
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
      {confirming && <KeepReceiverSheet onClose={() => setConfirming(false)} onConfirm={() => void keepReceiver()} />}
    </>
  );
}
