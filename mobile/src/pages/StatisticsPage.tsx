import { useEffect, useState } from "react";
import { ArrowLeft, ChartColumn, Trash2 } from "lucide-react";
import { formatBytes, formatFiles, formatSpeed } from "../../../frontend/src/services/format.ts";
import { Sheet } from "../components/Sheet.tsx";
import { UsageChart } from "../components/UsageChart.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Statistics, type Totals } from "../services/core.ts";
import { periodOf, type Period, type Range } from "../services/periods.ts";

const ranges: { id: Range; label: string; name: string }[] = [
  { id: "today", label: "Today", name: "Today" },
  { id: "week", label: "7 days", name: "Last 7 days" },
  { id: "month", label: "30 days", name: "Last 30 days" },
  { id: "all", label: "All", name: "All time" },
];

const count = (value: number, one: string, many: string) => `${value.toLocaleString("en")} ${value === 1 ? one : many}`;
const contents = (files: number, folders: number) =>
  formatFiles(files) + (folders ? ` · ${count(folders, "folder", "folders")}` : "");

function Tiles({ totals }: { totals: Totals }) {
  const tiles = [
    { label: "Total sent", value: formatBytes(totals.sent), note: contents(totals.files_sent, totals.folders_sent) },
    { label: "Total received", value: formatBytes(totals.received), note: contents(totals.files_received, totals.folders_received) },
    { label: "Successful", value: totals.successful.toLocaleString("en"), note: "transfers" },
    { label: "Failed", value: totals.failed.toLocaleString("en"), note: "transfers" },
    { label: "Average speed", value: formatSpeed(totals.average), note: "while data was moving" },
    { label: "Peak speed", value: formatSpeed(totals.peak), note: "" },
  ];
  return (
    <dl className="tiles">
      {tiles.map(({ label, value, note }) => <div className="card" key={label}><dt>{label}</dt><dd>{value}</dd>{note && <dd className="tile-note">{note}</dd>}</div>)}
    </dl>
  );
}

function Devices({ devices }: { devices: Statistics["devices"] }) {
  const largest = Math.max(1, ...devices.map(({ sent, received }) => sent + received));
  return (
    <div className="card list">
      {devices.map((device) => (
        <div className="row device-usage" key={device.fingerprint}>
          <div className="device-usage-name">
            <strong className="one-line">{device.name}</strong>
            <small>{count(device.successful + device.failed, "transfer", "transfers")}</small>
          </div>
          <svg viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">
            <rect data-tone="sent" width={(device.sent / largest) * 100} height="8" />
            <rect data-tone="received" x={(device.sent / largest) * 100} width={(device.received / largest) * 100} height="8" />
          </svg>
          <small>Sent {formatBytes(device.sent)} · Received {formatBytes(device.received)}{device.average ? ` · ${formatSpeed(device.average)}` : ""}</small>
        </div>
      ))}
    </div>
  );
}

/** Numbers of this phone. They are never sent anywhere. */
export function StatisticsPage({ onClose }: { onClose: () => void }) {
  const { state, act } = useCore();
  const [range, setRange] = useState<Range>("week");
  const [result, setResult] = useState<{ period: Period; data: Statistics }>();
  const [clearing, setClearing] = useState(false);
  const [cleared, setCleared] = useState(0);
  const revision = state.history_revision;

  useEffect(() => {
    let active = true;
    void act((async () => {
      const first = range === "all" ? (await core.statistics([])).first : null;
      const period = periodOf(range, first);
      const data = await core.statistics(period.edges);
      if (active) setResult({ period, data });
    })());
    return () => { active = false; };
  }, [range, revision, cleared, act]);

  const data = result?.data;
  const empty = data && data.totals.successful + data.totals.failed + data.totals.sent + data.totals.received === 0;
  return (
    <>
      <header className="page-header">
        <button className="icon-button back" type="button" aria-label="Back to the history" onClick={onClose}><ArrowLeft size={22} aria-hidden="true" /></button>
        <h1>Statistics</h1>
        {data?.first != null && (
          <button className="icon-button" type="button" aria-label="Clear statistics" onClick={() => setClearing(true)}><Trash2 size={20} aria-hidden="true" /></button>
        )}
      </header>
      <section>
        <div className="segments" role="radiogroup" aria-label="Period">
          {ranges.map(({ id, label, name }) => (
            <button key={id} type="button" role="radio" aria-checked={range === id} aria-label={name} onClick={() => setRange(id)}>{label}</button>
          ))}
        </div>
      </section>
      {empty && (
        <section className="empty">
          <ChartColumn size={28} aria-hidden="true" />
          <h2>Nothing here yet</h2>
          <p className="note">Transfers count when they have ended.</p>
        </section>
      )}
      {result && data && !empty && <>
        <section><UsageChart key={range} period={result.period} buckets={data.buckets} /></section>
        <section><Tiles totals={data.totals} /></section>
        <section>
          <div className="section-heading"><h2>Devices</h2></div>
          <Devices devices={data.devices} />
        </section>
        <section>
          <p className="note">A paused or resumed transfer counts once, when it ends. Only complete files count as sent or received.
            {data.totals.unmeasured > 0 && ` For ${count(data.totals.unmeasured, "transfer", "transfers")} of an older version, no speed was recorded.`}
            {" "}These numbers stay on this phone.</p>
        </section>
      </>}
      {clearing && (
        <Sheet title="Clear the statistics?" onClose={() => setClearing(false)} actions={<>
          <button className="button" type="button" onClick={() => setClearing(false)}>Keep</button>
          <button className="button danger" type="button" onClick={() => { setClearing(false); void act(core.clearStatistics()).then(() => setCleared(cleared + 1)); }}>Clear</button>
        </>}>
          <p>All totals start from zero. The history and your files stay.</p>
        </Sheet>
      )}
    </>
  );
}
