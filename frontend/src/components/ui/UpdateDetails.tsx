import { formatBytes, formatFiles, formatProgress } from "../../services/format";
import { savedShare } from "../../services/transfers";
import type { UpdateSummary } from "../../types/backend";

/** How a Smart Folder Update compared with the earlier version, as rows of a description list. */
export function UpdateDetails({ summary, total }: { summary: UpdateSummary | null; total: number }) {
  if (!summary) return <><dt>Smart Folder Update</dt><dd>The folder has not been compared yet.</dd></>;
  if (!summary.based) {
    return <><dt>Smart Folder Update</dt><dd>No earlier version was chosen. The whole folder is transferred.</dd></>;
  }
  return (
    <>
      <dt>Identical</dt><dd>{formatFiles(summary.identical_files)} · {formatBytes(summary.identical_bytes)}, copied on the receiver</dd>
      {summary.new_files !== null && <><dt>New</dt><dd>{formatFiles(summary.new_files)}</dd></>}
      {summary.changed_files !== null && <><dt>Changed</dt><dd>{formatFiles(summary.changed_files)}</dd></>}
      <dt>To transfer</dt><dd>{formatFiles(summary.needed_files)} · {formatBytes(summary.needed_bytes)} of {formatBytes(total)}</dd>
      <dt>Saved</dt><dd>{formatProgress(savedShare(summary))} of the network data</dd>
    </>
  );
}
