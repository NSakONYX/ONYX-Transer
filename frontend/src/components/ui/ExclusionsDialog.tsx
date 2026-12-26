import { useState } from "react";
import { Check, Trash2 } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { builtInPresets, countRules, includesRules, noRules, parseRules, ruleKinds, ruleSummary, toggleRules } from "../../services/exclusions";
import type { Rules } from "../../types/backend";
import { Dialog } from "./Dialog";

type Texts = Record<keyof Rules, string>;

const toTexts = (rules: Rules) => Object.fromEntries(ruleKinds.map(({ kind }) => [kind, rules[kind].join(", ")])) as Texts;
const toRules = (texts: Texts) => Object.fromEntries(ruleKinds.map(({ kind }) => [kind, parseRules(texts[kind])])) as unknown as Rules;

/** Chooses what folder transfers leave out. The rules apply only after the user has confirmed them. */
export function ExclusionsDialog({ rules, onApply, onClose }: {
  rules: Rules | null;
  /** Checks the rules and measures the folders again. An unusable rule is an error. */
  onApply: (rules: Rules | null) => Promise<void>;
  onClose: () => void;
}) {
  const { view } = useBackend();
  const own = view.snapshot?.presets.filter((preset) => preset.kind === "exclusions") ?? [];
  const [texts, setTexts] = useState(() => toTexts(rules ?? noRules));
  const [name, setName] = useState("");
  const { pending, error, run } = useAction();
  const value = toRules(texts);
  const count = countRules(value);
  const disabled = pending !== null;
  const same = own.find((preset) => preset.name.toLowerCase() === name.trim().toLowerCase());

  async function apply() {
    if (await run("apply", () => onApply(count ? value : null))) onClose();
  }

  function preset(label: string, content: Rules, id?: string) {
    const selected = includesRules(value, content);
    return (
      <span className="preset-choice" key={id ?? label}>
        <button type="button" className="choice compact-choice" aria-pressed={selected} disabled={disabled} title={ruleSummary(content)}
          onClick={() => setTexts(toTexts(toggleRules(value, content)))}>
          <span className="choice-text"><strong>{label}</strong></span>
          <Check size={14} className="choice-check" aria-hidden="true" />
        </button>
        {id && <button type="button" className="icon-button" aria-label={`Delete the preset ${label}`} title="Delete this preset" disabled={disabled}
          onClick={() => void run("delete", () => backendApi.deletePreset(id))}><Trash2 size={14} aria-hidden="true" /></button>}
      </span>
    );
  }

  return (
    <Dialog title="Leave out files" wide busy={disabled} onClose={onClose} onSubmit={() => void apply()}>
      <p className="field-note">The rules apply to every selected folder of this transfer. They never delete anything, neither here nor on the receiver.</p>
      <div className="preset-choices" role="group" aria-label="Suggested rules">{builtInPresets.map(({ name: label, content }) => preset(label, content))}</div>
      {own.length > 0 && <div className="preset-choices" role="group" aria-label="Your presets">
        {own.map(({ id, name: label, content }) => preset(label, content, id))}</div>}
      <div className="settings-group">
        {ruleKinds.map(({ kind, label, example }) => (
          <div className="settings-row rule-row" key={kind}>
            <label htmlFor={`rules-${kind}`}>{label}</label>
            <input id={`rules-${kind}`} value={texts[kind]} placeholder={example} disabled={disabled} spellCheck={false}
              onChange={(event) => setTexts({ ...texts, [kind]: event.target.value })} />
          </div>
        ))}
      </div>
      <p className="field-note">
        Separate rules with commas. A name applies at any depth, and one with a leading / only directly in the folder. * and ? stand
        for characters, ** for any number of folders.
      </p>
      {count > 0 && <div className="save-preset">
        <input className="text-field" aria-label="Name of the new preset" placeholder="Save as preset…" maxLength={64} value={name} disabled={disabled}
          onChange={(event) => setName(event.target.value)} />
        <button className="button" type="button" disabled={disabled || !name.trim()}
          onClick={() => void run("save", async () => {
            await backendApi.savePreset({ id: same?.id ?? null, kind: "exclusions", name: name.trim(), content: value });
            setName("");
          })}>{same ? "Replace preset" : "Save preset"}</button>
      </div>}
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        {count > 0 && <button className="button leading" type="button" disabled={disabled} onClick={() => setTexts(toTexts(noRules))}>Clear rules</button>}
        <button className="button" type="button" disabled={disabled} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={disabled}>
          {pending === "apply" ? "Checking…" : count ? `Apply ${count} ${count === 1 ? "rule" : "rules"}` : "Leave nothing out"}
        </button>
      </div>
    </Dialog>
  );
}
