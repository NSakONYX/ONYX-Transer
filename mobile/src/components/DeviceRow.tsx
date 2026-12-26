import type { ReactNode } from "react";
import { Monitor, Star } from "lucide-react";
import { useCore } from "../hooks/useCore.tsx";
import { availability } from "../services/transfers.ts";
import type { Device } from "../services/core.ts";

export function Badge({ tone, children }: { tone?: string; children: ReactNode }) {
  return <span className="badge" data-tone={tone}><i aria-hidden="true" />{children}</span>;
}

interface DeviceRowProps {
  device: Device;
  /** The device can be chosen as the recipient. */
  checked?: boolean;
  /** The choice is already made. */
  fixed?: boolean;
  onPress: () => void;
  children?: ReactNode;
}

export function DeviceRow({ device, checked, fixed, onPress, children }: DeviceRowProps) {
  const { searching } = useCore();
  const { label, tone } = availability(device, searching);
  return (
    <button className="row" type="button" role={checked === undefined ? undefined : "checkbox"} aria-checked={checked} aria-disabled={fixed} onClick={fixed ? undefined : onPress}>
      <span className="row-icon"><Monitor size={20} aria-hidden="true" /></span>
      <span className="row-text">
        <strong className="one-line">{device.name}{device.profile?.favorite && <Star className="star" size={14} aria-label="Favorite" />}</strong>
        <Badge tone={tone}>{label}</Badge>
      </span>
      {children}
    </button>
  );
}
