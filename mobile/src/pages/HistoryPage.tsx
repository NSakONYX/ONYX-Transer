import { useState } from "react";
import { Clock, FolderOpen, Trash2 } from "lucide-react";
import { PageHeader } from "../components/Brand.tsx";
import { HistoryList } from "../components/HistoryList.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { useCore } from "../hooks/useCore.tsx";
import { core, type Transfer } from "../services/core.ts";

export function HistoryPage({ history }: { history: Transfer[] | undefined }) {
  const { act } = useCore();
  const [clearing, setClearing] = useState(false);

  return (
    <>
      <PageHeader title="History">
        {history && history.length > 0 && (
          <button className="icon-button" type="button" aria-label="Clear history" onClick={() => setClearing(true)}><Trash2 size={20} aria-hidden="true" /></button>
        )}
      </PageHeader>
      <section>
        <button className="row card" type="button" onClick={() => void act(core.showSaved())}>
          <span className="row-icon"><FolderOpen size={20} aria-hidden="true" /></span>
          <span className="row-text"><strong>Received files</strong><small>Open the save location</small></span>
        </button>
      </section>
      {history?.length === 0 && (
        <section className="empty">
          <Clock size={28} aria-hidden="true" />
          <h2>No transfers yet</h2>
          <p className="note">Finished transfers appear here.</p>
        </section>
      )}
      {history && history.length > 0 && <section><HistoryList history={history} /></section>}
      {clearing && (
        <Sheet title="Clear the history?" onClose={() => setClearing(false)} actions={<>
          <button className="button" type="button" onClick={() => setClearing(false)}>Keep</button>
          <button className="button danger" type="button" onClick={() => { setClearing(false); void act(core.clearHistory()); }}>Clear</button>
        </>}>
          <p>Received files stay on this phone.</p>
        </Sheet>
      )}
    </>
  );
}
