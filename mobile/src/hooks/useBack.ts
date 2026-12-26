import { useEffect, useRef } from "react";
import type { PluginListener } from "@tauri-apps/api/core";
import { onBackButtonPress } from "@tauri-apps/api/app";

/*
 * While something is open, the back gesture of the system closes the topmost layer. Without
 * any layer there is no listener, and the gesture leaves the app.
 */
const layers: (() => void)[] = [];
let listener: Promise<PluginListener | null> | undefined;

function sync() {
  if (layers.length && !listener) {
    // Only Android has this gesture.
    listener = onBackButtonPress(() => layers[layers.length - 1]?.()).catch(() => null);
  } else if (!layers.length && listener) {
    void listener.then((registered) => registered?.unregister());
    listener = undefined;
  }
}

/** Call `close` on the back gesture while `open` is true. */
export function useBack(open: boolean, close: () => void) {
  const latest = useRef(close);
  useEffect(() => { latest.current = close; });
  useEffect(() => {
    if (!open) return;
    const layer = () => latest.current();
    layers.push(layer);
    // One layer often replaces another.
    setTimeout(sync, 0);
    return () => {
      layers.splice(layers.indexOf(layer), 1);
      setTimeout(sync, 0);
    };
  }, [open]);
}
