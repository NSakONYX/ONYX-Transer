import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useRef } from "react";
import { backendApi } from "../services/backend";

/** Receives what the user has sent to the app with “Send with ONYX” in a file manager. */
export function useSharedPaths(onPaths: (paths: string[]) => void) {
  const handler = useRef(onPaths);
  useEffect(() => { handler.current = onPaths; });

  useEffect(() => {
    if (!isTauri()) return;
    function take() {
      void backendApi.takeSharedPaths().then((paths) => {
        if (paths.length) handler.current(paths);
      }, () => undefined);
    }
    const listening = backendApi.onPathsShared(take);
    // The app may have been started with paths, before anything could listen.
    void listening.then(take, take);
    return () => void listening.then((stop) => stop(), () => undefined);
  }, []);
}
