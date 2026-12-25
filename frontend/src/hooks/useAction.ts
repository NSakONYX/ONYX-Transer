import { useCallback, useRef, useState } from "react";
import { describeError } from "../services/backend";

/** Runs one request at a time and keeps its error. */
export function useAction() {
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState("");
  const locked = useRef(false);

  const run = useCallback(async (name: string, action: () => Promise<unknown>) => {
    if (locked.current) return false;
    locked.current = true;
    setPending(name);
    setError("");
    try {
      await action();
      return true;
    } catch (reason) {
      setError(describeError(reason));
      return false;
    } finally {
      locked.current = false;
      setPending(null);
    }
  }, []);

  return { pending, error, setError, run };
}
