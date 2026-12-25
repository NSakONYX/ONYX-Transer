import { availabilityLabels } from "../../services/devices";
import type { Availability } from "../../services/devices";

export function AvailabilityBadge({ value }: { value: Availability }) {
  return <span className="availability" data-availability={value}>{availabilityLabels[value]}</span>;
}
