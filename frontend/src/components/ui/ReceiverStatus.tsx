import { useBackend } from "../../context/BackendProvider";
import { receiverStatusLabels } from "../../types/backend";

export function ReceiverStatus() {
  const { view } = useBackend();
  const receiver = view.status === "connected" ? view.snapshot?.receiver : undefined;

  return (
    <div title={receiver?.error ?? undefined}>
      <span className="receiver-label">Incoming transfers</span>
      <span className="receiver-status" data-status={receiver?.status} role="status">
        {receiver ? receiverStatusLabels[receiver.status] : "Unavailable"}
      </span>
    </div>
  );
}
