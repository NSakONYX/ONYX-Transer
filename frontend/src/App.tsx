import { useLayoutEffect, useRef, useState } from "react";
import { Sidebar } from "./components/layout/Sidebar";
import type { Page } from "./components/layout/Sidebar";
import { useFileSelection } from "./hooks/useFileSelection";
import { DevicesPage } from "./pages/DevicesPage";
import { HistoryPage } from "./pages/HistoryPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TransferPage } from "./pages/TransferPage";

export function App() {
  const [page, setPage] = useState<Page>("transfer");
  const content = useRef<HTMLElement>(null);
  const selection = useFileSelection();

  useLayoutEffect(() => {
    if (content.current) content.current.scrollTop = 0;
  }, [page]);

  return (
    <div className="app-shell">
      <Sidebar page={page} onNavigate={setPage} />
      <main className="workspace" ref={content}>
        <div className="page-content">
          {page === "transfer" && <TransferPage selection={selection} />}
          {page === "devices" && <DevicesPage />}
          {page === "history" && <HistoryPage />}
          {page === "settings" && <SettingsPage />}
        </div>
      </main>
    </div>
  );
}
