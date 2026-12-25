import { useState } from "react";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { emptyFilter } from "../../services/history";
import type { HistoryFilter } from "../../types/backend";
import { Dialog } from "./Dialog";

export function ExportDialog({ filter, filtered, onDone, onClose }: {
  filter: HistoryFilter;
  /** Some entries are hidden at the moment. */
  filtered: boolean;
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const [format, setFormat] = useState<"csv" | "json">("csv");
  const [scope, setScope] = useState<"filtered" | "all">(filtered ? "filtered" : "all");
  const { pending, error, run } = useAction();

  async function save() {
    await run("export", async () => {
      const count = await backendApi.exportHistory(scope === "all" ? emptyFilter : filter, format);
      if (count !== null) onDone(`Exported ${count} ${count === 1 ? "entry" : "entries"}.`);
    });
  }

  return (
    <Dialog title="Export history" busy={pending !== null} onClose={onClose} onSubmit={() => void save()}>
      <fieldset className="radio-list" disabled={pending !== null}>
        <legend>Format</legend>
        <label><input type="radio" name="format" checked={format === "csv"} onChange={() => setFormat("csv")} /> CSV for spreadsheets</label>
        <label><input type="radio" name="format" checked={format === "json"} onChange={() => setFormat("json")} /> JSON for other programs</label>
      </fieldset>
      <fieldset className="radio-list" disabled={pending !== null}>
        <legend>Entries</legend>
        <label><input type="radio" name="scope" checked={scope === "all"} onChange={() => setScope("all")} /> Entire history</label>
        <label><input type="radio" name="scope" checked={scope === "filtered"} disabled={!filtered}
          onChange={() => setScope("filtered")} /> Only the entries that match the current filters</label>
      </fieldset>
      <p className="field-note">The file contains names, locations and devices of your transfers. It never contains keys or codes.</p>
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        <button className="button" type="button" disabled={pending !== null} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={pending !== null}>{pending ? "Exporting…" : "Export…"}</button>
      </div>
    </Dialog>
  );
}
