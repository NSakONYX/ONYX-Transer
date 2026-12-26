import { open } from "@tauri-apps/plugin-dialog";
import { Check } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import type { FormEvent, PropsWithChildren } from "react";
import { productName, version } from "../../src-tauri/tauri.conf.json";
import { useTheme } from "../context/ThemeProvider";
import { useBackend } from "../context/BackendProvider";
import { backendApi, describeError } from "../services/backend";
import { organizeChoices } from "../services/organize";
import { MAX_BANDWIDTH, parseLimit } from "../services/transfers";
import { Select } from "../components/ui/Select";
import type { Theme } from "../context/ThemeProvider";
import { backendStatusLabels, receiverStatusLabels } from "../types/backend";
import type { NotificationPermission, Settings } from "../types/backend";

const themes: ReadonlyArray<{ id: Theme; label: string }> = [
  { id: "onyx", label: "ONYX" },
  { id: "dark", label: "Dark" },
  { id: "light", label: "Light" },
];

const permissionNotes: Record<Exclude<NotificationPermission, "allowed">, string> = {
  blocked: "Notifications for ONYX Transfer are turned off in your system settings.",
  unavailable: "Notifications are not available on this system.",
};

type NumberField = "max_outgoing_sessions" | "send_limit" | "receive_limit";
type Draft = Omit<Settings, NumberField> & Record<NumberField, string>;

const limits = [
  { field: "send_limit", label: "Send limit (MiB/s)" },
  { field: "receive_limit", label: "Receive limit (MiB/s)" },
] as const;

type Toggle = "automatic_discovery" | "incoming_pairing" | "incoming_transfers" | "notifications" | "minimize_to_tray";

function Section({ title, first = false, children }: PropsWithChildren<{ title: string; first?: boolean }>) {
  const heading = useId();
  return (
    <section className={first ? "page-section" : "page-section separated"} aria-labelledby={heading}>
      <div className="section-heading"><h2 id={heading}>{title}</h2></div>
      {children}
    </section>
  );
}

function toDraft(settings: Settings): Draft {
  return {
    ...settings,
    max_outgoing_sessions: String(settings.max_outgoing_sessions),
    send_limit: String(settings.send_limit ?? ""),
    receive_limit: String(settings.receive_limit ?? ""),
  };
}

function settingsKey(settings: Settings | undefined): string {
  return settings ? JSON.stringify([
    settings.device_name, settings.receive_directory, settings.max_outgoing_sessions,
    settings.automatic_discovery, settings.incoming_pairing, settings.incoming_transfers,
    settings.notifications, settings.minimize_to_tray, settings.send_limit, settings.receive_limit, settings.organize,
  ]) : "";
}

export function SettingsPage() {
  const { theme, setTheme } = useTheme();
  const { view } = useBackend();
  const snapshot = view.snapshot;
  const snapshotKey = settingsKey(snapshot?.settings);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [saved, setSaved] = useState<{ connection: number; before: string; settings: Settings } | null>(null);
  const [notice, setNotice] = useState<{ kind: "success" | "error"; text: string } | null>(null);
  const [permission, setPermission] = useState<NotificationPermission | null>(null);
  const [tray, setTray] = useState<boolean | null>(null);
  const operation = useRef(false);
  const [pending, setPending] = useState<"choose" | "save" | null>(null);

  // The PUT response can reach React before the matching WebSocket settings.
  const acknowledged = saved?.connection === view.connection
    && saved.before === snapshotKey
    && settingsKey(saved.settings) !== snapshotKey ? saved.settings : null;
  const settings = acknowledged ?? snapshot?.settings;
  const receiver = view.status === "connected" ? snapshot?.receiver : undefined;
  const baseline = settings && toDraft(settings);
  const values = draft ?? baseline;
  const dirty = values && baseline && (
    values.device_name !== baseline.device_name ||
    values.receive_directory !== baseline.receive_directory ||
    values.max_outgoing_sessions !== baseline.max_outgoing_sessions ||
    values.automatic_discovery !== baseline.automatic_discovery ||
    values.incoming_pairing !== baseline.incoming_pairing ||
    values.incoming_transfers !== baseline.incoming_transfers ||
    values.notifications !== baseline.notifications ||
    values.minimize_to_tray !== baseline.minimize_to_tray ||
    values.organize !== baseline.organize ||
    limits.some(({ field }) => values[field] !== baseline[field])
  );
  const online = view.status === "connected" && !!settings;
  const disabled = !online || pending !== null;

  useEffect(() => {
    if (saved && !acknowledged) setSaved(null);
  }, [saved, acknowledged]);

  // The permission can change in the system settings while this page is open.
  useEffect(() => {
    let current = true;
    function check() {
      backendApi.notificationPermission().then(
        (value) => { if (current) setPermission(value); },
        () => undefined,
      );
    }
    check();
    window.addEventListener("focus", check);
    return () => {
      current = false;
      window.removeEventListener("focus", check);
    };
  }, []);

  useEffect(() => {
    let current = true;
    backendApi.hasTray().then((value) => { if (current) setTray(value); }, () => undefined);
    return () => { current = false; };
  }, []);

  function edit(changes: Partial<Draft>) {
    if (!values) return;
    setDraft({ ...values, ...changes });
    setNotice(null);
  }

  async function run(kind: NonNullable<typeof pending>, action: () => Promise<void>) {
    if (operation.current) return;
    operation.current = true;
    setPending(kind);
    setNotice(null);
    try {
      await action();
    } catch (error) {
      setNotice({ kind: "error", text: describeError(error) });
    } finally {
      operation.current = false;
      setPending(null);
    }
  }

  function chooseFolder() {
    void run("choose", async () => {
      const directory = await open({
        directory: true,
        multiple: false,
        defaultPath: baseline?.receive_directory,
        title: "Choose receive folder",
      });
      if (directory !== null) edit({ receive_directory: directory });
    });
  }

  function saveSettings(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!online || !dirty || !values) return;
    void run("save", async () => {
      const sessions = Number(values.max_outgoing_sessions);
      if (!/^[a-zA-Z0-9._-]{1,64}$/.test(values.device_name)) {
        throw new Error("Use 1 to 64 letters, digits, dots, underscores or hyphens for the device name.");
      }
      if (!values.receive_directory.trim() || Array.from(values.receive_directory).length > 4096) {
        throw new Error("Enter a receive directory up to 4096 characters long.");
      }
      if (!Number.isInteger(sessions) || sessions < 1 || sessions > 16) {
        throw new Error("Maximum outgoing sessions must be a whole number from 1 to 16.");
      }
      const result = await backendApi.updateSettings({
        ...values,
        max_outgoing_sessions: sessions,
        send_limit: parseLimit(values.send_limit),
        receive_limit: parseLimit(values.receive_limit),
      });
      const moved = result.settings.receive_directory !== baseline?.receive_directory
        && snapshot?.sessions.some((session) => session.direction === "receive");
      setSaved({ connection: view.connection, before: snapshotKey, settings: result.settings });
      setDraft(null);
      setNotice({
        kind: "success",
        text: moved ? "Settings saved. Transfers in progress keep their original folder." : "Settings saved.",
      });
    });
  }

  function toggle(field: Toggle, label: string, note?: string, blocked = false) {
    const id = field.replaceAll("_", "-");
    return (
      <>
        <div className="settings-row">
          <label htmlFor={id}>{label}</label>
          <input id={id} className="settings-checkbox" type="checkbox" aria-describedby={note && `${id}-note`}
            checked={values?.[field] ?? false} disabled={disabled || blocked}
            onChange={(event) => edit({ [field]: event.currentTarget.checked })} />
        </div>
        {note && <p className="field-note settings-note" id={`${id}-note`}>{note}</p>}
      </>
    );
  }

  return (
    <>
      <header className="page-header"><h1>Settings</h1></header>
      <form onSubmit={saveSettings}>
        <Section title="General" first>
          <div className="settings-row">
            <label htmlFor="device-name">Device name</label>
            <input id="device-name" value={values?.device_name ?? ""} placeholder="Unavailable offline"
              required maxLength={64} pattern="[a-zA-Z0-9._\-]+" disabled={disabled}
              onChange={(event) => edit({ device_name: event.currentTarget.value })} />
          </div>
          {toggle("automatic_discovery", "Automatic LAN discovery")}
          {toggle("incoming_pairing", "Allow incoming LAN pairing requests")}
          {toggle("minimize_to_tray", "Minimize to tray", tray === false
            ? "Your desktop has no area for tray icons, so the window stays in the taskbar."
            : "A minimized window hides behind the tray icon. Transfers, the queue and receiving continue. Closing the window still quits.",
          tray === false && !values?.minimize_to_tray)}
          {snapshot?.pairing.listener_error && <p className="error-text" role="status">{snapshot.pairing.listener_error}</p>}
        </Section>
        <Section title="Transfers">
          <div className="settings-row">
            <label htmlFor="outgoing-sessions">Maximum outgoing sessions</label>
            <input id="outgoing-sessions" type="number" min={1} max={16} step={1} required
              value={values?.max_outgoing_sessions ?? ""} placeholder="Unavailable offline" disabled={disabled}
              onChange={(event) => edit({ max_outgoing_sessions: event.currentTarget.value })} />
          </div>
          {limits.map(({ field, label }) => (
            <div className="settings-row" key={field}>
              <label htmlFor={field}>{label}</label>
              <input id={field} type="number" min={1} max={MAX_BANDWIDTH} step={1} aria-describedby="limits-note"
                value={values?.[field] ?? ""} placeholder={online ? "Unlimited" : "Unavailable offline"}
                disabled={disabled} onChange={(event) => edit({ [field]: event.currentTarget.value })} />
            </div>
          ))}
          <p className="field-note" id="limits-note">
            All transfers in one direction share its limit, also those to several devices. Leave a field empty for no limit.
          </p>
        </Section>
        <Section title="Receiving">
          {toggle("incoming_transfers", "Allow incoming transfers")}
          <div className="settings-row">
            <label htmlFor="receive-directory">Receive directory</label>
            <div className="directory-field">
              <input id="receive-directory" value={values?.receive_directory ?? ""} placeholder="Unavailable offline"
                required title={values?.receive_directory} disabled={disabled}
                onChange={(event) => edit({ receive_directory: event.currentTarget.value })} />
              <button className="button" type="button" disabled={disabled} onClick={chooseFolder}>Browse</button>
            </div>
          </div>
          <div className="settings-row">
            <label htmlFor="organize">Subfolders for received files</label>
            <Select id="organize" value={values?.organize ?? "none"} disabled={disabled} aria-describedby="organize-note"
              onChange={(event) => edit({ organize: event.currentTarget.value as Settings["organize"] })}>
              <option value="none">None</option>
              {organizeChoices.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
            </Select>
          </div>
          <p className="field-note settings-note" id="organize-note">
            {values && values.organize !== "none" && `For example ${organizeChoices.find(({ value }) => value === values.organize)?.example}. `}
            Applies to new transfers. Files that are already there stay where they are.
          </p>
          <p className="field-note">A folder for a single device and Auto-Accept are in its profile on the Devices page.</p>
        </Section>
        <Section title="Notifications">
          {toggle("notifications", "Notify me about incoming requests", values?.notifications && permission && permission !== "allowed"
            ? permissionNotes[permission]
            : "Shown while the window is minimized or in the background. Requests that need your approval are answered in the app.")}
        </Section>
        <div className="settings-actions">
          {notice && <span className={notice.kind === "error" ? "error-text" : "field-note"}
            role={notice.kind === "error" ? "alert" : "status"}>{notice.text}</span>}
          {dirty && !notice && <span className="field-note" role="status">Unsaved changes</span>}
          <button className="button" type="button" disabled={!draft || pending !== null}
            onClick={() => { setDraft(null); setNotice(null); }}>Cancel</button>
          <button className="button primary-button" type="submit" disabled={!online || !dirty || pending !== null}>
            {pending === "save" ? "Saving\u2026" : "Save changes"}
          </button>
        </div>
      </form>
      <Section title="Appearance">
        <fieldset className="theme-options">
          <legend className="visually-hidden">Color theme</legend>
          {themes.map(({ id, label }) => (
            <label key={id} className="theme-option">
              <input
                className="visually-hidden"
                type="radio"
                name="theme"
                value={id}
                checked={theme === id}
                onChange={() => setTheme(id)}
              />
              <span className="theme-card">
                <span className="theme-preview" data-palette={id} aria-hidden="true">
                  <span className="preview-sidebar"><i /><i /></span>
                  <span className="preview-content"><i /><i /><i /></span>
                </span>
                <span className="theme-caption">
                  <span>{label}{id === "onyx" && <span className="default-label">Default</span>}</span>
                  {theme === id && <Check size={16} aria-hidden="true" />}
                </span>
              </span>
            </label>
          ))}
        </fieldset>
      </Section>
      <Section title="About">
        <div className="settings-about"><strong>{productName}</strong><span>Version {version}</span></div>
        <dl className="about-status">
          <dt>Local backend</dt><dd>{backendStatusLabels[view.status]}</dd>
          <dt>File receiver</dt><dd>{receiver ? receiverStatusLabels[receiver.status] : "Unavailable"}
            {receiver?.error && <span className="error-text">{receiver.error}</span>}</dd>
        </dl>
      </Section>
    </>
  );
}
