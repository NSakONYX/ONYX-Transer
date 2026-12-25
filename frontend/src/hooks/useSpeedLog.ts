import { useEffect, useRef } from "react";
import { SpeedLog } from "../services/speed";
import type { BackendView } from "../types/backend";

/** Collects the speeds of active transfers, also while another page is open. */
export function useSpeedLog(view: BackendView) {
  const log = useRef<SpeedLog>(null);
  log.current ??= new SpeedLog();
  const transfers = view.snapshot?.transfers;
  useEffect(() => {
    if (transfers) log.current?.record(transfers, Date.now());
  }, [transfers]);
  return log.current;
}
