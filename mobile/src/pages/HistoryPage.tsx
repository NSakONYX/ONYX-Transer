import { useMemo, useState } from "react";
import { ChartColumn, ChevronRight, Clock, FolderOpen, Search, SlidersHorizontal, Trash2 } from "lucide-react";
import { PageHeader } from "../components/Brand.tsx";
import { SelectRow } from "../components/Controls.tsx";
import { HistoryList } from "../components/HistoryList.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";
import { defaultFilter, filterHistory, type HistoryFilter } from "../services/history.ts";

const PAGE = 40;

interface HistoryPageProps {
  history: Transfer[] | undefined;
  onResend: (transfer: Transfer) => void;
  onStatistics: () => void;
}

export function HistoryPage({ history, onResend, onStatistics }: HistoryPageProps) {
  const { act } = useCore();
  const [clearing, setClearing] = useState(false);
  const [filter, setFilter] = useState<HistoryFilter>(defaultFilter);
  const [filtering, setFiltering] = useState(false);
  const [limit, setLimit] = useState(PAGE);
  const change = (changes: Partial<HistoryFilter>) => {
    setFilter({ ...filter, ...changes });
    setLimit(PAGE);
  };
  const found = useMemo(() => filterHistory(history ?? [], filter), [history, filter]);
  const devices = useMemo(() => {
    const names = new Map<string, string>();
    // The newest entry has the current name.
    for (const { peer_id, peer_name } of history ?? []) if (!names.has(peer_id)) names.set(peer_id, peer_name);
    return [...names].map(([value, label]) => ({ value, label }));
  }, [history]);
  const active = (Object.keys(defaultFilter) as (keyof HistoryFilter)[]).filter((key) => key !== "text" && filter[key] !== defaultFilter[key]).length;

  return (
    <>
      <PageHeader title="History">
        {history && history.length > 0 && (
          <button className="icon-button" type="button" aria-label="Clear history" onClick={() => setClearing(true)}><Trash2 size={20} aria-hidden="true" /></button>
        )}
      </PageHeader>
      <section className="shortcuts">
        <button className="row card" type="button" onClick={onStatistics}>
          <span className="row-icon"><ChartColumn size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong>Statistics</strong><small>Totals, speeds and devices</small></span>
          <ChevronRight className="muted" size={20} aria-hidden="true" />
        </button>
        <button className="row card" type="button" onClick={() => void act(core.showSaved())}>
          <span className="row-icon"><FolderOpen size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong>Received files</strong><small>Open the save location</small></span>
          <ChevronRight className="muted" size={20} aria-hidden="true" />
        </button>
      </section>
      {history?.length === 0 && (
        <section className="empty">
          <Clock size={28} aria-hidden="true" />
          <h2>No transfers yet</h2>
          <p className="note">Finished transfers appear here.</p>
        </section>
      )}
      {history && history.length > 0 && (
        <section>
          <div className="search">
            <Search size={18} aria-hidden="true" />
            <input className="field" type="search" aria-label="Search the history" placeholder="Files and devices" autoComplete="off" enterKeyHint="search"
              value={filter.text} onChange={(event) => change({ text: event.target.value })}
              onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }} />
            <button className="icon-button" type="button" aria-label={active ? `Filters, ${active} active` : "Filters"} data-active={active > 0 || undefined}
              onClick={() => setFiltering(true)}><SlidersHorizontal size={20} aria-hidden="true" /></button>
          </div>
          {found.length > 0 ? <HistoryList history={found.slice(0, limit)} onResend={onResend} /> : (
            <div className="empty">
              <h2>Nothing found</h2>
              <button className="text-button" type="button" onClick={() => change(defaultFilter)}>Show everything</button>
            </div>
          )}
          {found.length > limit && <button className="text-button" type="button" onClick={() => setLimit(limit + PAGE)}>Show more</button>}
        </section>
      )}
      {filtering && (
        <Sheet title="Filter and sort" onClose={() => setFiltering(false)} actions={<>
          <button className="button" type="button" disabled={!active} onClick={() => change({ ...defaultFilter, text: filter.text })}>Reset</button>
          <button className="button primary" type="button" onClick={() => setFiltering(false)}>Show {found.length}</button>
        </>}>
          <div className="card list">
            <SelectRow label="Direction" value={filter.direction} onChange={(direction) => change({ direction })}
              options={[{ value: "all", label: "All" }, { value: "send", label: "Sent" }, { value: "receive", label: "Received" }]} />
            <SelectRow label="Status" value={filter.status} onChange={(status) => change({ status })}
              options={[{ value: "all", label: "All" }, { value: "completed", label: "Completed" }, { value: "failed", label: "Failed" }, { value: "cancelled", label: "Cancelled or declined" }]} />
            <SelectRow label="Device" value={filter.device} onChange={(device) => change({ device })}
              options={[{ value: "", label: "All" }, ...devices]} />
            <SelectRow label="Sort by" value={filter.order} onChange={(order) => change({ order })}
              options={[{ value: "newest", label: "Newest first" }, { value: "oldest", label: "Oldest first" }, { value: "largest", label: "Largest first" }, { value: "name", label: "Name" }]} />
          </div>
        </Sheet>
      )}
      {clearing && (
        <Sheet title="Clear the history?" onClose={() => setClearing(false)} actions={<>
          <button className="button" type="button" onClick={() => setClearing(false)}>Keep</button>
          <button className="button danger" type="button" onClick={() => { setClearing(false); void act(core.clearHistory()); }}>Clear</button>
        </>}>
          <p>Received files stay on this phone, and so do the statistics.</p>
        </Sheet>
      )}
    </>
  );
}
