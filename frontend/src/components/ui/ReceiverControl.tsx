import { Power } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";

export function ReceiverControl() {
  const { view, busy, act } = useBackend();
  const job = view.snapshot?.jobs.filter((entry) => entry.kind === "server").pop();
  const listening = job?.ready === true && job.status === "running";
  const starting = job?.status === "starting" || (job?.status === "running" && !job.ready);
  const stopping = job?.status === "stopping";
  const status = view.status !== "connected" ? "Unavailable"
    : listening ? "Listening"
    : starting ? "Starting"
    : stopping ? "Stopping"
    : job?.status === "failed" ? "Failed to start"
    : "Stopped";

  return (
    <div className="receiver-control">
      <div>
        <span className="receiver-label">Receiver</span>
        <span className={listening ? "receiver-status receiver-listening" : "receiver-status"} role="status">{status}</span>
      </div>
      <button
        className="button"
        type="button"
        disabled={view.status !== "connected" || busy !== null || starting || stopping}
        onClick={() => void act(listening ? "stopReceiver" : "startReceiver")}
      >
        <Power size={15} aria-hidden="true" />
        {listening || stopping ? "Stop receiver" : "Start receiver"}
      </button>
    </div>
  );
}
