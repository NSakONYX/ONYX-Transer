import { useId, useState, type ReactNode } from "react";

interface SwitchProps {
  label: string;
  note: ReactNode;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

export function Switch({ label, note, checked, disabled, onChange }: SwitchProps) {
  const id = useId();
  return (
    <button className="row" type="button" role="switch" aria-checked={checked} aria-labelledby={id} aria-describedby={`${id}-note`}
      disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="row-text"><strong id={id}>{label}</strong><small id={`${id}-note`}>{note}</small></span>
      <span className="switch" aria-hidden="true" />
    </button>
  );
}

interface SelectProps<T extends string> {
  label: string;
  note?: ReactNode;
  value: T;
  options: { value: T; label: string }[];
  onChange: (value: T) => void;
}

/** A row with a list of choices, which the system shows in its own way. */
export function SelectRow<T extends string>({ label, note, value, options, onChange }: SelectProps<T>) {
  const id = useId();
  return (
    <div className="row">
      <span className="row-text"><label htmlFor={id}><strong>{label}</strong></label>{note && <small>{note}</small>}</span>
      <Select id={id} value={value} options={options} onChange={onChange} />
    </div>
  );
}

export function Select<T extends string>({ id, label, value, options, onChange }: Omit<SelectProps<T>, "label" | "note"> & { id?: string; label?: string }) {
  return (
    <select id={id} className="select" aria-label={label} value={value} onChange={(event) => onChange(event.target.value as T)}>
      {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
    </select>
  );
}

const MIB = 1024 * 1024;
const speeds = [1, 2, 5, 10, 25, 50, 100];

interface LimitProps {
  label: string;
  /** Bytes per second, or nothing without a limit. */
  value: number | null;
  onChange: (value: number | null) => Promise<boolean>;
}

/** A speed limit. Most people need one of a few values. */
export function LimitRow({ label, value, onChange }: LimitProps) {
  const [custom, setCustom] = useState<string>();
  const listed = value === null || speeds.includes(value / MIB);
  const mib = value === null ? "" : String(Number((value / MIB).toFixed(2)));
  const entered = Number(custom?.replace(",", "."));
  return (
    <>
      <SelectRow label={label} value={custom !== undefined ? "custom" : value === null ? "none" : mib}
        options={[
          { value: "none", label: "Unlimited" },
          ...speeds.map((speed) => ({ value: String(speed), label: `${speed} MiB/s` })),
          ...(listed ? [] : [{ value: mib, label: `${mib} MiB/s` }]),
          { value: "custom", label: "Other…" },
        ]}
        onChange={(choice) => {
          if (choice === "custom") return setCustom(mib);
          setCustom(undefined);
          if (choice !== mib) void onChange(choice === "none" ? null : Number(choice) * MIB);
        }} />
      {custom !== undefined && (
        <form className="row field-row" onSubmit={(event) => {
          event.preventDefault();
          void onChange(Math.round(entered * MIB)).then((saved) => saved && setCustom(undefined));
        }}>
          <input className="field" aria-label={`${label} in MiB per second`} placeholder="MiB per second" inputMode="decimal" autoComplete="off"
            enterKeyHint="done" autoFocus value={custom} onChange={(event) => setCustom(event.target.value)} />
          <button className="button primary" type="submit" disabled={!(entered > 0 && entered < 100_000)}>Save</button>
        </form>
      )}
    </>
  );
}
