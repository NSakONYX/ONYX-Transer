import { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Download, History as HistoryIcon } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { ExportDialog } from "../components/ui/ExportDialog";
import { HistoryDetails } from "../components/ui/HistoryDetails";
import type { Resend } from "../components/ui/HistoryDetails";
import { OpenLocation } from "../components/ui/OpenLocation";
import { Select } from "../components/ui/Select";
import { useBackend } from "../context/BackendProvider";
import { backendApi, describeError } from "../services/backend";
import { formatBytes, formatDate, formatDuration, formatFiles } from "../services/format";
import {
  directionLabels, elapsedSeconds, emptyFilter, historyDevice, historyStatuses, isFiltered, PAGE_SIZE, sortings,
} from "../services/history";
import type { History, HistoryDevice, HistoryFilter, HistoryItem, HistoryPage as Page } from "../types/backend";

export type { Resend };

/** Another page asks for the entries of a device. */
export interface HistoryRequest {
  peer: string;
}

interface Query {
  filter: HistoryFilter;
  page: Page;
}

const initialQuery: Query = { filter: emptyFilter, page: { limit: PAGE_SIZE, offset: 0, sort: "date", order: "desc" } };
const resultCount = new Intl.NumberFormat("en");

type HistoryResult = {
  connection: number;
  query: Query;
  data: History | null;
  error: string | null;
};

export function HistoryPage({ active, request, onResend }: {
  active: boolean;
  request: HistoryRequest | null;
  onResend: (request: Resend) => void;
}) {
  const { view } = useBackend();
  const connection = active && view.status === "connected" ? view.connection : 0;
  const historyRevision = view.snapshot?.history_revision;
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState(initialQuery);
  const [result, setResult] = useState<HistoryResult | null>(null);
  const [retry, setRetry] = useState(0);
  const [selection, select] = useState<HistoryItem | null>(null);
  const [devices, setDevices] = useState<HistoryDevice[]>([]);
  const [exporting, setExporting] = useState(false);
  const [notice, setNotice] = useState("");
  const pending = useRef<Promise<History> | null>(null);

  // A request from another page replaces the filters that are set here.
  const [handled, setHandled] = useState(request);
  if (request !== handled) {
    setHandled(request);
    setSearch("");
    if (request) setQuery({ ...initialQuery, filter: { ...emptyFilter, peer: request.peer } });
  }

  useEffect(() => {
    const timer = setTimeout(() => {
      const term = search.trim();
      setQuery((previous) => previous.filter.search === term ? previous
        : { filter: { ...previous.filter, search: term }, page: { ...previous.page, offset: 0 } });
    }, 250);
    return () => clearTimeout(timer);
  }, [search]);

  useEffect(() => {
    if (!connection) return;
    let current = true;
    async function load() {
      // Multiple invalidations during a request collapse into the latest query.
      await pending.current?.catch(() => undefined);
      if (!current) return;
      const loading = backendApi.history(query.filter, query.page);
      pending.current = loading;
      try {
        const data = await loading;
        if (!current) return;
        const lastOffset = Math.max(0, Math.ceil(data.total / data.limit) - 1) * data.limit;
        if (query.page.offset > lastOffset) {
          setQuery((previous) => previous === query ? { ...query, page: { ...query.page, offset: lastOffset } } : previous);
          return;
        }
        setResult({ connection, query, data, error: null });
      } catch (error) {
        if (current) setResult({ connection, query, data: null, error: describeError(error) });
      } finally {
        if (pending.current === loading) pending.current = null;
      }
    }
    void load();
    return () => { current = false; };
  }, [connection, historyRevision, query, retry]);

  useEffect(() => {
    if (!connection) return;
    let current = true;
    // The list of devices only helps to filter. The history works without it.
    void backendApi.historyDevices().then((found) => { if (current) setDevices(found); }, () => undefined);
    return () => { current = false; };
  }, [connection, historyRevision]);

  // “Send with ONYX” can change the page while a dialog is open.
  useEffect(() => {
    if (active) return;
    select(null);
    setExporting(false);
    setNotice("");
  }, [active]);

  if (!active) return null;

  const { filter, page: position } = query;
  const response = result?.connection === connection && result.query === query ? result : null;
  const page = response?.data;
  const filterPending = search.trim() !== filter.search;
  const online = connection > 0;
  const filtered = isFiltered(filter);
  const pageNumber = position.offset / position.limit + 1;
  const pageCount = page ? Math.max(1, Math.ceil(page.total / page.limit)) : null;
  const sorting = sortings.findIndex(({ value }) => value.sort === position.sort && value.order === position.order);

  function change(changes: Partial<HistoryFilter>) {
    setQuery((previous) => ({
      filter: { ...previous.filter, ...changes, search: search.trim() }, page: { ...previous.page, offset: 0 },
    }));
  }

  function reset() {
    setSearch("");
    setQuery((previous) => ({ filter: emptyFilter, page: { ...previous.page, offset: 0 } }));
  }

  return (
    <>
      <header className="page-header page-header-with-controls">
        <h1 id="history-heading">History</h1>
        <button className="button" type="button" disabled={!online || (!filtered && !page?.total)}
          onClick={() => { setNotice(""); setExporting(true); }}>
          <Download size={15} aria-hidden="true" /> Export
        </button>
      </header>
      {notice && <p className="connection-notice" role="status">{notice}</p>}
      <div className="history-filters">
        <label>
          Search
          <input type="search" placeholder="File, folder or device" maxLength={128}
            value={search} onChange={(event) => setSearch(event.currentTarget.value)} />
        </label>
        <label>
          Device
          <Select value={filter.peer ?? ""} onChange={(event) => change({ peer: event.currentTarget.value || null })}>
            <option value="">All devices</option>
            {filter.peer && !devices.some((device) => device.id === filter.peer) && <option value={filter.peer}>Selected device</option>}
            {devices.map((device) => <option key={device.id} value={device.id}>{device.name}</option>)}
          </Select>
        </label>
        <label>
          Direction
          <Select value={filter.direction ?? ""}
            onChange={(event) => change({ direction: (event.currentTarget.value || null) as HistoryFilter["direction"] })}>
            <option value="">Sent and received</option>
            <option value="send">Sent</option>
            <option value="receive">Received</option>
          </Select>
        </label>
        <label>
          Status
          <Select value={filter.status ?? ""}
            onChange={(event) => change({ status: (event.currentTarget.value || null) as HistoryFilter["status"] })}>
            <option value="">All statuses</option>
            {Object.entries(historyStatuses).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
          </Select>
        </label>
        <label>
          Type
          <Select value={filter.mode ?? ""}
            onChange={(event) => change({ mode: (event.currentTarget.value || null) as HistoryFilter["mode"] })}>
            <option value="">All types</option>
            <option value="file">Files</option>
            <option value="folder">Folders</option>
            <option value="update">Smart Folder Updates</option>
          </Select>
        </label>
        <label>
          From
          <input type="date" value={filter.first ?? ""} max={filter.last ?? undefined}
            onChange={(event) => change({ first: event.currentTarget.value || null })} />
        </label>
        <label>
          To
          <input type="date" value={filter.last ?? ""} min={filter.first ?? undefined}
            onChange={(event) => change({ last: event.currentTarget.value || null })} />
        </label>
        <label>
          Sort
          <Select value={sorting} onChange={(event) => {
            const chosen = sortings[Number(event.currentTarget.value)];
            if (chosen) setQuery({ filter: { ...filter, search: search.trim() }, page: { ...position, ...chosen.value, offset: 0 } });
          }}>
            {sortings.map(({ label }, index) => <option key={label} value={index}>{label}</option>)}
          </Select>
        </label>
      </div>
      {response?.error && (
        <div className="connection-notice" role="alert">
          <span>{response.error}</span>
          <button className="button" type="button" onClick={() => { setResult(null); setRetry((value) => value + 1); }}>Retry</button>
        </div>
      )}
      <div className="table-container history-table" role="region" aria-labelledby="history-heading" tabIndex={0}
        aria-busy={online && !response}>
        <table aria-label="Transfer history">
          <thead>
            <tr>
              {["Name", "Device", "Direction", "Size", "Status", "Date", "Duration"].map((label) => (
                <th scope="col" key={label}>{label}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {page?.items.length ? page.items.map((row) => (
              <tr key={row.id}>
                <td>
                  <div className="history-item">
                    <button className="text-button history-file" type="button" onClick={() => select(row)}
                      title={row.filename} aria-label={"Show details for " + row.filename}>{row.filename}</button>
                    <OpenLocation transfer={row} icon />
                  </div>
                  {row.mode === "update" && <span className="field-note">Smart Folder Update</span>}
                </td>
                <td><span className="history-device" title={historyDevice(row)}>{historyDevice(row)}</span></td>
                <td>{directionLabels[row.direction]}</td>
                <td>{formatBytes(row.total_bytes)}{row.file_count !== null && <span className="field-note">{formatFiles(row.file_count)}</span>}</td>
                <td>
                  {historyStatuses[row.status]}
                  {row.error && <span className="history-row-error" title={row.error}>{row.error}</span>}
                </td>
                <td>{formatDate(row.finished_at ?? row.started_at)}</td>
                <td>{formatDuration(elapsedSeconds(row))}</td>
              </tr>
            )) : (
              <tr><td colSpan={7}>
                <EmptyState icon={HistoryIcon} label={
                  !online ? "Connect to view transfer history."
                    : response?.error ? "History is unavailable."
                    : !page ? "Loading history\u2026"
                    : filtered ? "No matching transfers." : "No transfer history."
                } />
              </td></tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="history-pagination">
        <span className="history-count" aria-live="polite">
          {page && resultCount.format(page.total) + (page.total === 1 ? " result" : " results")}
          {(filtered || search) && <button className="text-button" type="button" onClick={reset}>Reset filters</button>}
        </span>
        <button className="icon-button" type="button" aria-label="Previous page"
          disabled={!online || filterPending || position.offset === 0}
          onClick={() => setQuery({ filter, page: { ...position, offset: Math.max(0, position.offset - position.limit) } })}>
          <ChevronLeft size={16} aria-hidden="true" />
        </button>
        <span>{"Page " + pageNumber + (pageCount !== null ? " of " + pageCount : "")}</span>
        <button className="icon-button" type="button" aria-label="Next page"
          disabled={filterPending || !page || page.offset + page.limit >= page.total}
          onClick={() => setQuery({ filter, page: { ...position, offset: position.offset + position.limit } })}>
          <ChevronRight size={16} aria-hidden="true" />
        </button>
      </div>
      {selection && <HistoryDetails key={selection.id}
        item={page?.items.find((item) => item.id === selection.id) ?? selection} onClose={() => select(null)}
        onResend={(resend) => { select(null); onResend(resend); }} />}
      {exporting && <ExportDialog filter={{ ...filter, search: search.trim() }} filtered={filtered || Boolean(search.trim())}
        onClose={() => setExporting(false)} onDone={(message) => { setExporting(false); setNotice(message); }} />}
    </>
  );
}
