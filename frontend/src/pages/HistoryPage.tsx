import { History } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";

export function HistoryPage() {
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
            <tr>
              <td colSpan={6}>
                <EmptyState icon={History} label="History is unavailable while the backend is disconnected." />
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </>
  );
}
