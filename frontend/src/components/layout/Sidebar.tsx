import { ArrowLeftRight, Hexagon, History, Monitor, Settings } from "lucide-react";

import { useBackend } from "../../context/BackendProvider";
import { backendStatusLabels } from "../../types/backend";

const pages = [
  { id: "transfer", label: "Transfer", icon: ArrowLeftRight },
  { id: "devices", label: "Devices", icon: Monitor },
  { id: "history", label: "History", icon: History },
  { id: "settings", label: "Settings", icon: Settings },
] as const;

export type Page = (typeof pages)[number]["id"];

export function Sidebar({ page, onNavigate }: { page: Page; onNavigate: (page: Page) => void }) {
  const { view } = useBackend();

  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark"><Hexagon size={18} aria-hidden="true" /></span>
        <span className="brand-name">ONYX Transfer</span>
      </div>
      <nav className="navigation" aria-label="Main navigation">
        {pages.map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            className="nav-item"
            aria-current={page === id ? "page" : undefined}
            onClick={() => onNavigate(id)}
            type="button"
          >
            <Icon size={17} aria-hidden="true" />
            <span>{label}</span>
          </button>
        ))}
      </nav>
      <div className="backend-status" data-status={view.status} title={backendStatusLabels[view.status]} role="status">
        <span className="status-dot" aria-hidden="true" />
        <div>
          <strong>{backendStatusLabels[view.status]}</strong>
          <span>Local backend</span>
        </div>
      </div>
    </aside>
  );
}
