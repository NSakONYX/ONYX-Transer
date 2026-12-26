import { useState } from "react";
import { Check, Trash2 } from "lucide-react";
import {
  builtInPresets, countRules, includesRules, noRules, parseRules, ruleKinds, ruleSummary, toggleRules,
} from "../../../frontend/src/services/exclusions.ts";
import type { Rules } from "../../../frontend/src/types/backend.ts";
import { useCore } from "../hooks/useCore.tsx";
import { core } from "../services/core.ts";
import { Sheet } from "./Sheet.tsx";

type Texts = Record<keyof Rules, string>;

const toTexts = (rules: Rules) => Object.fromEntries(ruleKinds.map(({ kind }) => [kind, rules[kind].join(", ")])) as Texts;
const toRules = (texts: Texts) => Object.fromEntries(ruleKinds.map(({ kind }) => [kind, parseRules(texts[kind])])) as unknown as Rules;

/** Chooses what folder transfers leave out. The rules apply only after the user has confirmed them. */
export function ExclusionsSheet({ onClose }: { onClose: () => void }) {
  const { state, act } = useCore();
  const own = state.presets.filter((preset) => preset.kind === "exclusions");
  const [texts, setTexts] = useState(() => toTexts(state.exclusions));
  const [name, setName] = useState("");
  const [deleting, setDeleting] = useState(false);
  const value = toRules(texts);
  const count = countRules(value);
  const same = own.some((preset) => preset.name.toLowerCase() === name.trim().toLowerCase());

  function chip(label: string, content: Rules, id?: string) {
    if (deleting && id) {
      return (
        <button className="chip" type="button" key={id} aria-label={`Delete the preset ${label}`} onClick={() => void act(core.deletePreset(id))}>
          <Trash2 size={15} aria-hidden="true" />{label}
        </button>
      );
    }
    const chosen = includesRules(value, content);
    return (
      <button className="chip" type="button" key={id ?? label} aria-pressed={chosen} aria-description={ruleSummary(content)}
        onClick={() => setTexts(toTexts(toggleRules(value, content)))}>
        {chosen && <Check size={15} aria-hidden="true" />}{label}
      </button>
    );
  }

  return (
    <Sheet title="Leave out files" onClose={onClose} actions={<>
      <button className="button" type="button" disabled={!count} onClick={() => setTexts(toTexts(noRules))}>Clear</button>
      <button className="button primary" type="button" onClick={() => void act(core.setExclusions(value)).then((applied) => applied && onClose())}>
        {count ? `Apply ${count} ${count === 1 ? "rule" : "rules"}` : "Leave nothing out"}
      </button>
    </>}>
      <p className="note">The rules apply to every selected folder. They never delete anything, neither here nor on the other device.</p>
      <div className="chips" role="group" aria-label="Suggested rules">{builtInPresets.map(({ name: label, content }) => chip(label, content))}</div>
      {own.length > 0 && <div>
        <div className="section-heading"><h3>Your presets</h3>
          <button className="text-button" type="button" onClick={() => setDeleting(!deleting)}>{deleting ? "Done" : "Delete…"}</button></div>
        <div className="chips" role="group" aria-label="Your presets">{own.map(({ id, name: label, content }) => chip(label, content, id))}</div>
      </div>}
      {ruleKinds.map(({ kind, label, example }) => (
        <div key={kind}>
          <label htmlFor={`rules-${kind}`}><small>{label}</small></label>
          <input id={`rules-${kind}`} className="field rules" value={texts[kind]} placeholder={example} autoComplete="off" autoCapitalize="off"
            autoCorrect="off" spellCheck={false} enterKeyHint="done" onChange={(event) => setTexts({ ...texts, [kind]: event.target.value })}
            onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }} />
        </div>
      ))}
      <p className="note">Separate rules with commas. A name applies at any depth, and one with a leading / only directly in the folder. * and ? stand for characters, ** for any number of folders.</p>
      {count > 0 && (
        <form className="field-row" onSubmit={(event) => {
          event.preventDefault();
          void act(core.saveExclusions(name.trim(), value)).then((saved) => saved && setName(""));
        }}>
          <input className="field" aria-label="Name of the new preset" placeholder="Save as preset…" maxLength={60} autoComplete="off" enterKeyHint="done"
            value={name} onChange={(event) => setName(event.target.value)} />
          <button className="button" type="submit" disabled={!name.trim()}>{same ? "Replace" : "Save"}</button>
        </form>
      )}
    </Sheet>
  );
}
