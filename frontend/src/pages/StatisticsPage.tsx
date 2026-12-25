import { useEffect, useRef, useState } from "react";
import { ChartColumn } from "lucide-react";
import { ColumnChart } from "../components/ui/ColumnChart";
import { EmptyState } from "../components/ui/EmptyState";
import { useBackend } from "../context/BackendProvider";
import { useDeviceNames } from "../hooks/useDevices";
import { backendApi, describeError } from "../services/backend";
import { byteAxis, countAxis } from "../services/charts";
import { formatBytes, formatDate, formatSpeed } from "../services/format";
import type { Statistics, StatisticsDevice, StatisticsQuery, StatisticsRange } from "../types/backend";

const ranges: { id: StatisticsRange; label: string }[] = [
  { id: "today", label: "Today" },
  { id: "week", label: "Last 7 days" },
  { id: "month", label: "Last 30 days" },
  { id: "all", label: "All time" },
  { id: "custom", label: "Custom" },
];

const integer = new Intl.NumberFormat("en");
const count = (value: number) => integer.format(value);

function Summary({ totals }: { totals: Statistics["totals"] }) {
  const tiles: { label: string; value: string; note?: string }[] = [
    { label: "Total sent", value: formatBytes(totals.sent), note: `${count(totals.files_sent)} files · ${count(totals.folders_sent)} folders` },
    { label: "Total received", value: formatBytes(totals.received) },
    { label: "Completed", value: count(totals.completed), note: "transfers" },
    { label: "Failed", value: count(totals.failed), note: "including interrupted" },
    { label: "Cancelled", value: count(totals.cancelled), note: "transfers" },
    { label: "Average speed", value: formatSpeed(totals.average_bps) },
    { label: "Peak speed", value: formatSpeed(totals.peak_bps) },
    { label: "Saved by Smart Folder Update", value: formatBytes(totals.reused_bytes), note: "copied from local files" },
  ];
  return (
    <dl className="stat-tiles">
      {tiles.map(({ label, value, note }) => (
        <div key={label}><dt>{label}</dt><dd>{value}{note && <span>{note}</span>}</dd></div>
      ))}
    </dl>
  );
}

function DeviceTable({ devices, onSelect }: { devices: StatisticsDevice[]; onSelect: (device: StatisticsDevice) => void }) {
  const names = useDeviceNames();
  const largest = Math.max(1, ...devices.map((device) => device.sent + device.received));
  return (
    <div className="table-container">
      <table className="device-table" aria-label="Usage by device">
        <thead><tr>{["Device", "Share", "Sent", "Received", "Transfers", "Average speed", "Last activity"].map((label) =>
          <th scope="col" key={label}>{label}</th>)}</tr></thead>
        <tbody>
          {devices.map((device) => {
            const name = (device.peer_id && names.get(device.peer_id)) || device.name;
            return (
              <tr key={device.id}>
                <td><button className="text-button history-file" type="button" title={name} onClick={() => onSelect(device)}>{name}</button></td>
                <td>
                  <svg className="share-bar" viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">
                    <rect data-tone="sent" width={device.sent / largest * 100} height="8" />
                    <rect data-tone="received" x={device.sent / largest * 100} width={device.received / largest * 100} height="8" />
                  </svg>
                </td>
                <td>{formatBytes(device.sent)}</td>
                <td>{formatBytes(device.received)}</td>
                <td>{count(device.transfers)}</td>
                <td>{formatSpeed(device.average_bps)}</td>
                <td>{device.last_activity ? formatDate(device.last_activity) : "—"}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function StatisticsPage({ onProfile, onHistory }: {
  onProfile: (fingerprint: string) => void;
  /** Opens the history of a device that is no longer paired. */
  onHistory: (peer: string) => void;
}) {
  const { view, peers } = useBackend();
  const [query, setQuery] = useState<StatisticsQuery>({ range: "month", first: null, last: null });
  const [result, setResult] = useState<{ query: StatisticsQuery; data: Statistics } | null>(null);
  const [error, setError] = useState("");
  const latest = useRef(0);
  const connection = view.status === "connected" ? view.connection : 0;
  const revision = view.snapshot?.history_revision;
  const incomplete = query.range === "custom" && (!query.first || !query.last);

  // The revision changes when a transfer starts or ends, and not with its progress.
  useEffect(() => {
    if (!connection || incomplete) return;
    const request = ++latest.current;
    void backendApi.statistics(query).then((data) => {
      if (request !== latest.current) return;
      setResult({ query, data });
      setError("");
    }, (reason: unknown) => { if (request === latest.current) setError(describeError(reason)); });
    return () => { latest.current += 1; };
  }, [connection, revision, query, incomplete]);

  const data = result?.data;
  const loading = Boolean(connection) && !incomplete && result?.query !== query && !error;
  const finished = data ? data.totals.completed + data.totals.failed + data.totals.cancelled : 0;
  const periods = data?.series.map((item) => item.period) ?? [];

  return (
    <>
      <header className="page-header"><h1>Statistics</h1></header>
      <div className="statistics-filters">
        <div className="segmented" role="group" aria-label="Period">
          {ranges.map(({ id, label }) => (
            <button key={id} type="button" aria-pressed={query.range === id}
              onClick={() => setQuery({ range: id, first: id === "custom" ? data?.first ?? null : null,
                last: id === "custom" ? data?.last ?? null : null })}>{label}</button>
          ))}
        </div>
        {query.range === "custom" && <>
          <label className="inline-field">From
            <input type="date" className="text-field" value={query.first ?? ""} max={query.last ?? undefined}
              onChange={(event) => setQuery({ ...query, first: event.target.value || null })} /></label>
          <label className="inline-field">To
            <input type="date" className="text-field" value={query.last ?? ""} min={query.first ?? undefined}
              onChange={(event) => setQuery({ ...query, last: event.target.value || null })} /></label>
        </>}
      </div>
      {error && <p className="connection-notice" role="alert">{error}</p>}
      {!data ? !error && <EmptyState icon={ChartColumn} label={connection ? "Loading statistics…" : "Connect to view statistics."} />
        : !finished ? <EmptyState icon={ChartColumn} label={query.range === "all" ? "No finished transfers yet" : "No finished transfers in this period"} />
          : <div className="statistics" aria-busy={loading}>
            <Summary totals={data.totals} />
            <section className="page-section" aria-label="Charts">
              <ColumnChart title="Data sent and received" periods={periods} bucket={data.bucket} format={formatBytes}
                axis={byteAxis(Math.max(...data.series.map((item) => Math.max(item.sent, item.received))))}
                series={[
                  { label: "Sent", tone: "sent", values: data.series.map((item) => item.sent) },
                  { label: "Received", tone: "received", values: data.series.map((item) => item.received) },
                ]} />
              <ColumnChart title="Completed and failed transfers" periods={periods} bucket={data.bucket} format={count} stacked
                axis={countAxis(Math.max(...data.series.map((item) => item.completed + item.failed)))}
                series={[
                  { label: "Completed", tone: "completed", values: data.series.map((item) => item.completed) },
                  { label: "Failed", tone: "failed", values: data.series.map((item) => item.failed) },
                ]} />
            </section>
            <section className="page-section separated" aria-labelledby="usage-heading">
              <div className="section-heading">
                <h2 id="usage-heading">Devices</h2>
                <span className="chart-legend"><span><i data-tone="sent" aria-hidden="true" />Sent</span>
                  <span><i data-tone="received" aria-hidden="true" />Received</span></span>
              </div>
              <DeviceTable devices={data.devices} onSelect={(device) => {
                if (device.peer_id && peers?.data?.some((peer) => peer.fingerprint === device.peer_id)) onProfile(device.peer_id);
                else onHistory(device.id);
              }} />
            </section>
            <details className="statistics-notes">
              <summary>How these numbers are counted</summary>
              <ul>
                <li>Sent and received data is the full size of completed transfers, also if a part was copied locally.</li>
                <li>Over the network went {formatBytes(data.totals.network_sent)} out and {formatBytes(data.totals.network_received)} in.
                  This includes failed attempts and data that was transferred again.</li>
                <li>A resumed transfer counts once, when it finishes. Paused and active transfers are not included.</li>
                <li>The average speed leaves out pauses, waiting and local copying.</li>
                <li>The data comes only from the history on this computer. Removed entries no longer count.</li>
              </ul>
            </details>
            {data.totals.unmeasured > 0 && <p className="field-note">
              {count(data.totals.unmeasured)} {data.totals.unmeasured === 1 ? "transfer comes" : "transfers come"} from an older version
              that did not record network data and speeds. {data.totals.unmeasured === 1 ? "Its size is" : "Their sizes are"} included.
            </p>}
          </div>}
    </>
  );
}
