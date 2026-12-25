import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";

/** What files are dragged over: the window, or an element with a `data-drop-target`. */
export type DropTarget = { id: string | null } | null;

function targetAt({ x, y }: { x: number; y: number }) {
  // The native event counts physical pixels.
  const scale = window.devicePixelRatio || 1;
  const element = document.elementFromPoint(x / scale, y / scale);
  return element?.closest<HTMLElement>("[data-drop-target]")?.dataset.dropTarget ?? null;
}

/** Files that are dragged from a file manager into the window. */
export function useFileDrop(active: boolean, onDrop: (paths: string[], target: string | null) => void) {
  const [over, setOver] = useState<DropTarget>(null);
  const handler = useRef(onDrop);
  useEffect(() => { handler.current = onDrop; });

  useEffect(() => {
    setOver(null);
    if (!active || !isTauri()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void getCurrentWindow().onDragDropEvent(({ payload }) => {
      if (disposed) return;
      if (payload.type === "leave") {
        setOver(null);
        return;
      }
      const id = targetAt(payload.position);
      if (payload.type === "drop") {
        setOver(null);
        handler.current(payload.paths, id);
      } else {
        setOver((previous) => previous?.id === id ? previous : { id });
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    }, () => undefined);

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [active]);

  return over;
}
