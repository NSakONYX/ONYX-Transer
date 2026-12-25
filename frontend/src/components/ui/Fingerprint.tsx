import { useState } from "react";
import { Copy } from "lucide-react";

export function Fingerprint({ value }: { value: string }) {
  const [message, setMessage] = useState("");
  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      setMessage("Fingerprint copied.");
    } catch {
      const field = document.createElement("textarea");
      field.value = value;
      field.readOnly = true;
      field.className = "visually-hidden";
      const focused = document.activeElement;
      (document.querySelector("dialog[open]") ?? document.body).append(field);
      field.select();
      let copied = false;
      try {
        copied = document.execCommand("copy");
      } finally {
        field.remove();
        if (focused instanceof HTMLElement) focused.focus();
        setMessage(copied ? "Fingerprint copied." : "Select the fingerprint and copy it manually.");
      }
    }
  }

  return (
    <div>
      <div className="fingerprint-line">
        <code className="fingerprint">{value}</code>
        <button className="icon-button" type="button" aria-label="Copy fingerprint" title="Copy fingerprint"
          onClick={() => void copy().catch(() => setMessage("Select the fingerprint and copy it manually."))}>
          <Copy size={16} aria-hidden="true" />
        </button>
      </div>
      {message && <p className="field-note" role="status">{message}</p>}
    </div>
  );
}
