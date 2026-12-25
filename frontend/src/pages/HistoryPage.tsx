import { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, History as HistoryIcon } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { OpenLocation } from "../components/ui/OpenLocation";
import { useBackend } from "../context/BackendProvider";
import { backendApi, describeError } from "../services/backend";
import { formatBytes, formatDate, formatFiles, formatFilesDone } from "../services/format";
import type { History, HistoryItem, HistoryQuery } from "../types/backend";

const initialQuery: HistoryQuery = {
  limit: 50, offset: 0, search: "", direction: null, status: null, order: "desc",
};

const resultCount = new Intl.NumberFormat("en");

const statuses: Record<HistoryItem["status"], string> = {
  active: "Active", completed: "Completed", failed: "Failed", interrupted: "Interrupted", cancelled: "Cancelled",
  paused: "Paused",
};

function directionLabel(item: HistoryItem) {
  return item.direction === "receive" ? "Received" : "Sent";
}

function duration(item: HistoryItem) {
  if (!item.finished_at) return null;
  const seconds = (Date.parse(item.finished_at) - Date.parse(item.started_at)) / 1000;
  if (!Number.isFinite(seconds) || seconds < 0) return null;
  if (seconds < 1) return "<1 s";
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const parts = [hours ? hours + " h" : "", minutes ? minutes + " min" : "", Math.floor(seconds) % 60 + " s"];
  return parts.filter(Boolean).join(" ");
}

function HistoryDetails({ item, close }: { item: HistoryItem; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    if (dialog.current && !dialog.current.open) dialog.current.showModal();
  }, []);
  const elapsed = duration(item);

  return (
    <dialog className="device-dialog history-details" ref={dialog} onClose={close} aria-labelledby="history-details-heading">
      <form method="dialog">
        <h2 id="history-details-heading">Transfer details</h2>
        <dl>
          <dt>{item.file_count === null ? "File" : "Folder"}</dt><dd>{item.filename}</dd>
          <dt>Device</dt><dd>{item.peer_name ?? item.peer}</dd>
          {item.peer_name && item.peer_name !== item.peer && <><dt>Address</dt><dd>{item.peer}</dd></>}
          <dt>Direction</dt><dd>{directionLabel(item)}</dd>
          <dt>Size</dt><dd>{formatBytes(item.total_bytes)}</dd>
          {item.file_count !== null && <><dt>Files</dt><dd>{formatFilesDone(item.files_done, item.file_count)}</dd></>}
          <dt>Status</dt><dd>{statuses[item.status]}</dd>
          <dt>Started</dt><dd>{formatDate(item.started_at, true)}</dd>
          {item.finished_at && <><dt>Finished</dt><dd>{formatDate(item.finished_at, true)}</dd></>}
          {elapsed && <><dt>Duration</dt><dd>{elapsed}</dd></>}
          {item.location && <><dt>Saved to</dt><dd>{item.location}</dd></>}
          {item.error && <><dt>Error</dt><dd>{item.error}</dd></>}
          {item.file_count !== null && item.status === "completed" && <><dt>SHA-256</dt><dd>Verified for every file</dd></>}
          {item.sha256 && <><dt>SHA-256</dt><dd><code>{item.sha256}</code></dd></>}
        </dl>
        <div className="button-group">
          <OpenLocation transfer={item} />
          <button className="button" type="submit">Close</button>
        </div>
      </form>
    </dialog>
  );
}

type HistoryResult = {
  connection: number;
  query: HistoryQuery;
  data: History | null;
  error: string | null;
};

export function HistoryPage({ active }: { active: boolean }) {
  const { view } = useBackend();
  const connection = active && view.status === "connected" ? view.connection : 0;
  const historyRevision = view.snapshot?.history_revision;
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState(initialQuery);
  const [result, setResult] = useState<HistoryResult | null>(null);
  const [retry, setRetry] = useState(0);
  const [selection, select] = useState<HistoryItem | null>(null);
  const pending = useRef<Promise<History> | null>(null);

  useEffect(() => {
    const timer = setTimeout(() => {
      const term = search.trim();
      setQuery((previous) => previous.search === term ? previous : { ...previous, search: term, offset: 0 });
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
      const request = backendApi.history(query);
      pending.current = request;
      try {
        const data = await request;
        if (!current) return;
        const lastOffset = Math.max(0, Math.ceil(data.total / data.limit) - 1) * data.limit;
        if (query.offset > lastOffset) {
          setQuery((previous) => previous === query ? { ...query, offset: lastOffset } : previous);
          return;
        }
        setResult({ connection, query, data, error: null });
      } catch (error) {
        if (current) setResult({ connection, query, data: null, error: describeError(error) });
      } finally {
        if (pending.current === request) pending.current = null;
      }
    }
    void load();
    return () => { current = false; };
  }, [connection, historyRevision, query, retry]);

  if (!active) return null;

  const response = result?.connection === connection && result.query === query ? result : null;
  const page = response?.data;
  const filterPending = search.trim() !== query.search;
  const online = connection > 0;
  const pageNumber = query.offset / query.limit + 1;
  const pageCount = page ? Math.max(1, Math.ceil(page.total / page.limit)) : null;

  function filter(changes: Partial<Pick<HistoryQuery, "direction" | "order" | "status">>) {
    setQuery((previous) => ({ ...previous, ...changes, search: search.trim(), offset: 0 }));
  }

  return (
    <>
      <header className="page-header"><h1 id="history-heading">History</h1></header>
      <div className="history-filters">
        <label>
          Search
          <input type="search" placeholder="File or device name" maxLength={128}
            value={search} onChange={(event) => setSearch(event.currentTarget.value)} />
        </label>
        <label>
          Direction
          <select value={query.direction ?? ""}
            onChange={(event) => filter({ direction: (event.currentTarget.value || null) as HistoryQuery["direction"] })}>
            <option value="">All directions</option>
            <option value="send">Sent</option>
            <option value="receive">Received</option>
          </select>
        </label>
        <label>
          Status
          <select value={query.status ?? ""}
            onChange={(event) => filter({ status: (event.currentTarget.value || null) as HistoryQuery["status"] })}>
            <option value="">All statuses</option>
            {Object.entries(statuses).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
          </select>
        </label>
        <label>
          Order
          <select value={query.order}
            onChange={(event) => filter({ order: event.currentTarget.value === "asc" ? "asc" : "desc" })}>
            <option value="desc">Newest first</option>
            <option value="asc">Oldest first</option>
          </select>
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
              {["File", "Device", "Direction", "Size", "Status", "Date", "Duration"].map((label) => (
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
                </td>
                <td>{row.peer_name ?? row.peer}</td>
                <td>{directionLabel(row)}</td>
                <td>{formatBytes(row.total_bytes)}{row.file_count !== null && ` · ${formatFiles(row.file_count)}`}</td>
                <td>
                  {statuses[row.status]}
                  {row.error && <span className="history-row-error" title={row.error}>{row.error}</span>}
                </td>
                <td>{formatDate(row.finished_at ?? row.started_at)}</td>
                <td>{duration(row) ?? "\u2014"}</td>
              </tr>
            )) : (
              <tr><td colSpan={7}>
                <EmptyState icon={HistoryIcon} label={
                  !online ? "Connect to view transfer history."
                    : response?.error ? "History is unavailable."
                    : !page ? "Loading history\u2026"
                    : query.search || query.direction || query.status ? "No matching transfers." : "No transfer history."
                } />
              </td></tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="history-pagination">
        <span className="history-count" aria-live="polite">
          {page && resultCount.format(page.total) + (page.total === 1 ? " result" : " results")}
        </span>
        <button className="icon-button" type="button" aria-label="Previous page"
          disabled={!online || filterPending || query.offset === 0}
          onClick={() => setQuery({ ...query, offset: Math.max(0, query.offset - query.limit) })}>
          <ChevronLeft size={16} aria-hidden="true" />
        </button>
        <span>{"Page " + pageNumber + (pageCount !== null ? " of " + pageCount : "")}</span>
        <button className="icon-button" type="button" aria-label="Next page"
          disabled={filterPending || !page || page.offset + page.limit >= page.total}
          onClick={() => setQuery({ ...query, offset: query.offset + query.limit })}>
          <ChevronRight size={16} aria-hidden="true" />
        </button>
      </div>
      {selection && <HistoryDetails
        item={page?.items.find((item) => item.id === selection.id) ?? selection} close={() => select(null)} />}
    </>
  );
}
