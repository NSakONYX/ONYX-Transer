import { ArrowLeftRight, Hexagon, History, Monitor, Settings } from "lucide-react";

const pages = [
  { id: "transfer", label: "Transfer", icon: ArrowLeftRight },
  { id: "devices", label: "Devices", icon: Monitor },
  { id: "history", label: "History", icon: History },
  { id: "settings", label: "Settings", icon: Settings },
] as const;

export type Page = (typeof pages)[number]["id"];

export function Sidebar({ page, onNavigate }: { page: Page; onNavigate: (page: Page) => void }) {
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
      <div className="backend-status">
        <span className="status-dot" aria-hidden="true" />
        <div>
          <strong>Offline</strong>
          <span>Backend disconnected</span>
        </div>
      </div>
    </aside>
  );
}
