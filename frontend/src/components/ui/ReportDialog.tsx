import { useState } from "react";
import { useAction } from "../../hooks/useAction";
import { backendApi } from "../../services/backend";
import { Dialog } from "./Dialog";

export function ReportDialog({ fingerprint, onDone, onClose }: {
  fingerprint: string;
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const [format, setFormat] = useState<"txt" | "json">("txt");
  const [details, setDetails] = useState(false);
  const { pending, error, run } = useAction();

  async function save() {
    await run("export", async () => {
      if (await backendApi.exportLinkReport(fingerprint, format, !details)) onDone("Report saved.");
    });
  }

  return (
    <Dialog title="Export diagnostic report" busy={pending !== null} onClose={onClose} onSubmit={() => void save()}>
      <fieldset className="radio-list" disabled={pending !== null}>
        <legend>Format</legend>
        <label><input type="radio" name="report-format" checked={format === "txt"} onChange={() => setFormat("txt")} /> Text to read</label>
        <label><input type="radio" name="report-format" checked={format === "json"} onChange={() => setFormat("json")} /> JSON for other programs</label>
      </fieldset>
      <label className="option-row">
        <input type="checkbox" className="settings-checkbox" checked={details} disabled={pending !== null}
          onChange={(event) => setDetails(event.target.checked)} />
        <span><strong>Include names, addresses and paths</strong>
          <span className="field-note">Leave this off if you share the report. It then contains only versions, results, limits and errors.</span></span>
      </label>
      <p className="field-note">The report is saved on this computer only. It never contains keys, tokens or pairing codes.</p>
      {error && <p className="error-text" role="alert">{error}</p>}
      <div className="button-group">
        <button className="button" type="button" disabled={pending !== null} onClick={onClose}>Cancel</button>
        <button className="button primary-button" type="submit" disabled={pending !== null}>{pending ? "Exporting…" : "Export…"}</button>
      </div>
    </Dialog>
  );
}
