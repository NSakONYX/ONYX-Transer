import { Monitor, Radio, RefreshCw, Link2 } from "lucide-react";
import { EmptyState } from "../components/ui/EmptyState";

export function DevicesPage() {
  return (
    <>
      <header className="page-header">
        <h1>Devices</h1>
        <p>Discover and manage devices on your local network.</p>
      </header>
      <section className="page-section" aria-labelledby="discovered-heading">
        <div className="section-heading">
          <h2 id="discovered-heading">Discovered devices</h2>
          <button className="button" type="button" disabled><RefreshCw size={15} aria-hidden="true" /> Discover</button>
        </div>
        <EmptyState icon={Radio} label="Device discovery is unavailable while the backend is disconnected." />
      </section>
      <section className="page-section separated" aria-labelledby="paired-heading">
        <div className="section-heading">
          <h2 id="paired-heading">Paired devices</h2>
          <button className="button" type="button" disabled><Link2 size={16} aria-hidden="true" /> Pair device</button>
        </div>
        <EmptyState icon={Monitor} label="Paired devices will appear once the backend is connected." />
      </section>
    </>
  );
}
