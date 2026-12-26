/** Rules for what a folder transfer leaves out. Both apps share this file. */
import type { Excluded, Rules } from "../types/backend";

export const noRules: Rules = { directories: [], files: [], extensions: [], patterns: [] };
export const MAX_RULES = 200;

export const ruleKinds: { kind: keyof Rules; label: string; example: string }[] = [
  { kind: "directories", label: "Folders", example: "target, node_modules, /build" },
  { kind: "files", label: "Files", example: ".env, Thumbs.db" },
  { kind: "extensions", label: "Extensions", example: "tmp, log" },
  { kind: "patterns", label: "Path patterns", example: "docs/**/*.pdf, src/generated/" },
];

const rules = (changes: Partial<Rules>): Rules => ({ ...noRules, ...changes });

/** They only add their rules when the user chooses them. */
export const builtInPresets: { name: string; content: Rules }[] = [
  { name: "Rust", content: rules({ directories: ["target"] }) },
  { name: "Python", content: rules({ directories: [".venv", "__pycache__", ".pytest_cache"] }) },
  { name: "Node.js", content: rules({ directories: ["node_modules", "dist", ".next"] }) },
  { name: ".NET", content: rules({ directories: ["bin", "obj"] }) },
  { name: "Git data", content: rules({ directories: [".git"] }) },
  {
    name: "Caches and temporary files",
    content: rules({ directories: [".cache", "tmp", "temp"], files: [".DS_Store", "Thumbs.db"], extensions: ["tmp"] }),
  },
];

const kinds = ruleKinds.map(({ kind }) => kind);

export const countRules = (value: Rules | null) => value ? kinds.reduce((sum, kind) => sum + value[kind].length, 0) : 0;

const same = (first: string, second: string) => first.toLowerCase() === second.toLowerCase();

export function includesRules(value: Rules, part: Rules) {
  return kinds.every((kind) => part[kind].every((rule) => value[kind].some((own) => same(own, rule))));
}

/** Add the rules of a preset, or remove them if all of them are there already. */
export function toggleRules(value: Rules, part: Rules): Rules {
  const remove = includesRules(value, part);
  const changed = kinds.map((kind) => {
    const others = value[kind].filter((rule) => !part[kind].some((own) => same(own, rule)));
    return [kind, remove ? others : [...others, ...part[kind]]];
  });
  return Object.fromEntries(changed) as unknown as Rules;
}

/** Rules are separated by commas or line breaks. */
export function parseRules(text: string) {
  const found = text.split(/[,\n]/).map((rule) => rule.trim()).filter(Boolean);
  return found.filter((rule, index) => found.findIndex((other) => same(other, rule)) === index);
}

export function ruleSummary(value: Rules | null) {
  const all = value ? kinds.flatMap((kind) => value[kind].map((rule) => kind === "extensions" ? `*.${rule.replace(/^\*?\./, "")}`
    : kind === "directories" ? `${rule.replace(/\/+$/, "")}/` : rule)) : [];
  if (!all.length) return "Nothing is left out";
  const rest = all.length - 4;
  return all.slice(0, 4).join(", ") + (rest > 0 ? ` and ${rest} more` : "");
}

/** How much a folder has without any rules, as far as it could be counted. */
export function wholeFolder(bytes: number, files: number, excluded: Excluded) {
  return { bytes: bytes + excluded.bytes, files: files + excluded.files, atLeast: !excluded.complete };
}
