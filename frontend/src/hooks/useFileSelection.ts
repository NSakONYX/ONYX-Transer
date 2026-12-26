import { isTauri } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState } from "react";
import { backendApi, describeError } from "../services/backend";
import { mergeFiles, removeFile, sendBlocker, skipsMore } from "../services/transfers";
import type { BackendStatus, Priority, Rules, SelectedFile } from "../types/backend";

type Activity = "select" | "send";

export interface SendOptions {
  priority: Priority | null;
  update: boolean;
}

/** A file request of another device that the user answers with the selection. */
export interface Answering {
  id: string;
  peerId: string;
}

export function useFileSelection() {
  const [files, setFiles] = useState<SelectedFile[]>([]);
  const [activity, setActivity] = useState<Activity | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  // What folders of this selection leave out. Every new selection starts without rules.
  const [exclusions, setExclusions] = useState<Rules | null>(null);
  const rules = useRef<Rules | null>(null);
  const operation = useRef<Activity | null>(null);
  // Paths can arrive at any time, one by one from a file manager or while files are sent.
  const waiting = useRef<string[]>([]);

  const run = useCallback(async (action: Activity, task: () => Promise<void>) => {
    if (operation.current) return;
    if (!isTauri()) {
      setError("Open the desktop app to select and send files and folders.");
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

  const readWaiting = useCallback(async () => {
    while (waiting.current.length) {
      const inspected = await backendApi.inspectFiles(waiting.current.splice(0), rules.current);
      setFiles((previous) => mergeFiles(previous, inspected));
    }
  }, []);

  /** Add files and folders. They are never sent without a further action of the user. */
  const addPaths = useCallback((paths: string[]) => {
    waiting.current.push(...paths);
    void run("select", readWaiting);
  }, [readWaiting, run]);

  // Paths that arrived during another operation follow when it has ended.
  useEffect(() => {
    if (!activity && waiting.current.length) void run("select", readWaiting);
  }, [activity, readWaiting, run]);

  const pick = useCallback((directory: boolean) => run("select", async () => {
    const selected = await open({ title: directory ? "Select folders" : "Select files", multiple: true, directory });
    if (!selected) return;
    waiting.current.push(...(Array.isArray(selected) ? selected : [selected]));
    await readWaiting();
  }), [readWaiting, run]);

  const changeRules = useCallback((next: Rules | null) => {
    rules.current = next;
    setExclusions(next);
  }, []);

  /** Measure all folders with other rules. They only change if every rule can be used. */
  async function exclude(next: Rules | null) {
    if (operation.current) throw new Error("Wait until the selection has been read.");
    operation.current = "select";
    setActivity("select");
    setError("");
    try {
      const inspected = await backendApi.inspectFiles(files.map((file) => file.path), next);
      changeRules(next);
      setFiles(mergeFiles([], inspected));
    } finally {
      operation.current = null;
      setActivity(null);
    }
  }

  /** Replace the selection by the contents of a preset. */
  function replace(paths: string[], next: Rules | null) {
    if (operation.current) return;
    changeRules(next);
    setFiles([]);
    addPaths(paths);
  }

  function send(status: BackendStatus, recipients: string[], options: SendOptions, answering: Answering | null, onSent: () => void) {
    if (sendBlocker(status, files, recipients.length)) return;
    return run("send", async () => {
      const checked = await backendApi.inspectFiles(files.map((file) => file.path), rules.current);
      setFiles(mergeFiles([], checked));
      if (checked.some((file, index) => file.id !== files[index]?.id && !file.error)) {
        setError("A selected path now points to a different file or folder. Review the list before sending.");
        return;
      }
      if (skipsMore(files, checked)) {
        setError("A folder now has more items that cannot be sent. Review the list before sending.");
        return;
      }
      const problem = sendBlocker(status, checked, recipients.length);
      if (problem) {
        setError(problem);
        return;
      }
      const folders = checked.filter((file) => file.folder).map((file) => file.path);
      const contents = {
        files: checked.filter((file) => !file.folder).map((file) => file.path),
        folders,
        update: options.update && folders.length > 0,
        exclusions: folders.length > 0 ? rules.current : null,
      };
      if (answering) await backendApi.sendForRequest(answering.id, contents);
      else await backendApi.send({ recipients, priority: options.priority, ...contents });
      setFiles([]);
      changeRules(null);
      setNotice(recipients.length > 1 ? `Transfers to ${recipients.length} devices added.` : "Transfer added.");
      onSent();
    });
  }

  const remove = useCallback((id: string) => {
    if (!operation.current) setFiles((previous) => removeFile(previous, id));
  }, []);

  const clear = useCallback(() => {
    if (operation.current) return;
    setFiles([]);
    changeRules(null);
    setError("");
  }, [changeRules]);

  return { files, activity, error, notice, exclusions, addPaths, pick, exclude, replace, send, remove, clear };
}
