import { isTauri } from "@tauri-apps/api/core";
import { useEffect } from "react";
import { backendApi } from "../services/backend";

export const requestElementId = (id: string) => `request-${id}`;

// Focus the request itself and not one of its buttons, so that a stray key
// press cannot answer it. An expired request has no element any more.
function focusRequest(id: string) {
  const element = document.getElementById(requestElementId(id));
  element?.scrollIntoView({ block: "center" });
  element?.focus({ preventScroll: true });
}

/** Show the request whose system notification was clicked. */
export function useNotificationFocus() {
  useEffect(() => {
    if (!isTauri()) return;
    const listening = backendApi.onNotificationOpened(focusRequest);
    return () => void listening.then((stop) => stop(), () => undefined);
  }, []);
}
