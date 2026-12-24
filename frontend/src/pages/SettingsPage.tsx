import { Check } from "lucide-react";
import { useTheme } from "../context/ThemeProvider";
import type { Theme } from "../context/ThemeProvider";

const themes: ReadonlyArray<{ id: Theme; label: string }> = [
  { id: "onyx", label: "ONYX" },
  { id: "dark", label: "Dark" },
  { id: "light", label: "Light" },
];

export function SettingsPage() {
  const { theme, setTheme } = useTheme();

  return (
    <>
      <header className="page-header">
        <h1>Settings</h1>
        <p>Manage your appearance and transfer preferences.</p>
      </header>
      <section className="page-section" aria-labelledby="appearance-heading">
        <div className="section-heading"><h2 id="appearance-heading">Appearance</h2></div>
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
      </section>
      <section className="page-section separated" aria-labelledby="device-settings-heading">
        <div className="section-heading"><h2 id="device-settings-heading">Device</h2></div>
        <div className="settings-row">
          <label htmlFor="device-name">Device name</label>
          <input id="device-name" placeholder="Unavailable offline" disabled />
        </div>
      </section>
      <section className="page-section separated" aria-labelledby="transfer-settings-heading">
        <div className="section-heading"><h2 id="transfer-settings-heading">Transfers</h2></div>
        <div className="settings-row">
          <label htmlFor="receive-directory">Receive folder</label>
          <input id="receive-directory" placeholder="Unavailable offline" disabled />
        </div>
        <div className="settings-row">
          <label htmlFor="outgoing-sessions">Maximum outgoing sessions</label>
          <input id="outgoing-sessions" type="number" placeholder="Unavailable offline" disabled />
        </div>
      </section>
    </>
  );
}
