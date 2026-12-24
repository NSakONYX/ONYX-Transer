import { isTauri } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";

export function useFileSelection() {
  const [paths, setPaths] = useState<string[]>([]);
  const [isPicking, setIsPicking] = useState(false);
  const [error, setError] = useState("");

  async function pickFiles() {
    if (isPicking) return;
    if (!isTauri()) {
      setError("Open the desktop app to use the system file picker.");
      return;
    }

    setIsPicking(true);
    setError("");
    try {
      const selected = await open({ title: "Select files", multiple: true, directory: false });
      if (selected) setPaths((previous) => [...new Set([...previous, ...selected])]);
    } catch {
      setError("Could not open the file picker. Try again.");
    } finally {
      setIsPicking(false);
    }
  }

  return {
    paths,
    isPicking,
    error,
    pickFiles,
    removeFile: (path: string) => setPaths((previous) => previous.filter((file) => file !== path)),
    clearFiles: () => setPaths([]),
  };
}
