import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState } from "react";
import { backendApi, describeError } from "../services/backend";
import { mergeFiles, removeFile, sendBlocker } from "../services/transfers";
import type { BackendStatus, Device, SelectedFile } from "../types/backend";

type Activity = "select" | "send";

export function useFileSelection(acceptDrops: boolean) {
  const [files, setFiles] = useState<SelectedFile[]>([]);
  const [activity, setActivity] = useState<Activity | null>(null);
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const operation = useRef<Activity | null>(null);

  const run = useCallback(async (action: Activity, task: () => Promise<void>) => {
    if (operation.current) return;
    if (!isTauri()) {
      setError("Open the desktop app to select and send files.");
      return;
    }
    operation.current = action;
    setActivity(action);
    setError("");
    setNotice("");
    try {
      await task();
    } catch (error) {
      setError(describeError(error));
    } finally {
      operation.current = null;
      setActivity(null);
    }
  }, []);

  const addPaths = useCallback(async (paths: string[]) => {
    const inspected = await backendApi.inspectFiles(paths);
    setFiles((previous) => mergeFiles(previous, inspected));
  }, []);

  const pickFiles = useCallback(() => run("select", async () => {
    const selected = await open({ title: "Select files", multiple: true, directory: false });
    if (selected) await addPaths(Array.isArray(selected) ? selected : [selected]);
  }), [addPaths, run]);

  useEffect(() => {
    setDragging(false);
    if (!acceptDrops || !isTauri()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void getCurrentWindow().onDragDropEvent(({ payload }) => {
      if (disposed) return;
      setDragging(payload.type === "enter" || payload.type === "over");
      if (payload.type === "drop") void run("select", () => addPaths(payload.paths));
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    }).catch(() => {
      if (!disposed) setError("Could not enable file drag and drop. Use Select files.");
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [acceptDrops, addPaths, run]);

  function send(status: BackendStatus, destination: Device | undefined) {
    if (!destination || sendBlocker(status, files, destination)) return;
    return run("send", async () => {
      const checked = await backendApi.inspectFiles(files.map((file) => file.path));
      setFiles(mergeFiles([], checked));
      if (checked.some((file, index) => file.id !== files[index]?.id && !file.error)) {
        setError("A selected path now points to a different file. Review the queue before sending.");
        return;
      }
      const problem = sendBlocker(status, checked, destination);
      if (problem) {
        setError(problem);
        return;
      }
      await backendApi.send({
        address: destination.address,
        peer_id: destination.peer_id,
        files: checked.map((file) => file.path),
      });
      setFiles([]);
      setNotice("Transfer request accepted.");
    });
  }

  const remove = useCallback((id: string) => {
    if (!operation.current) setFiles((previous) => removeFile(previous, id));
  }, []);

  const clear = useCallback(() => {
    if (operation.current) return;
    setFiles([]);
    setError("");
  }, []);

  return { files, activity, dragging: acceptDrops && dragging, error, notice, pickFiles, send, remove, clear };
}
