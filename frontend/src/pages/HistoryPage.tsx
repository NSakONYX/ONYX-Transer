import { ChevronLeft, ChevronRight, History } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";
import { useBackend } from "../context/BackendProvider";
import { formatBytes, formatDate } from "../services/format";

export function HistoryPage() {
  const { view, history, historyOffset, setHistoryOffset } = useBackend();
  const page = history?.data;
  const rows = page?.items ?? [];
  const online = view.status === "connected";

  return (
    <>
      <header className="page-header">
        <h1 id="history-heading">History</h1>
        <p>Review previous transfers and their results.</p>
      </header>
      <div className="table-container" role="region" aria-labelledby="history-heading" tabIndex={0}>
        <table aria-label="Transfer history">
          <thead>
            <tr>
              <th scope="col">File</th>
              <th scope="col">Device</th>
              <th scope="col">Direction</th>
              <th scope="col">Size</th>
              <th scope="col">Status</th>
              <th scope="col">Date</th>
            </tr>
          </thead>
          <tbody>
            {rows.length ? rows.map((row) => (
              <tr key={row.id}>
                <td>{row.filename}</td>
                <td>{row.peer}</td>
                <td>{row.direction === "receive" ? "Received" : "Sent"}</td>
                <td>{formatBytes(row.total_bytes)}</td>
                <td className="row-status">{row.status}</td>
                <td>{formatDate(row.finished_at ?? row.started_at)}</td>
              </tr>
            )) : (
              <tr>
                <td colSpan={6}>
                  <EmptyState icon={History} label={!online ? "Connect to view transfer history." : history?.error ?? (page ? "No transfer history" : "Loading history…")} />
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      {(historyOffset > 0 || (page && page.total > page.limit)) && (
        <div className="history-pagination">
          <button className="icon-button" type="button" aria-label="Previous page"
            disabled={!online || historyOffset === 0} onClick={() => setHistoryOffset(Math.max(0, historyOffset - 50))}>
            <ChevronLeft size={16} aria-hidden="true" />
          </button>
          <span>{`Page ${Math.floor(historyOffset / 50) + 1}`}</span>
          <button className="icon-button" type="button" aria-label="Next page"
            disabled={!page || page.offset + page.limit >= page.total}
            onClick={() => setHistoryOffset(historyOffset + 50)}>
            <ChevronRight size={16} aria-hidden="true" />
          </button>
        </div>
      )}
    </>
  );
}
