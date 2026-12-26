import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { core, listen, type State } from "../services/core.ts";
import { useSearching } from "./useSearching.ts";

interface CoreContext {
  state: State;
  /** Devices that are there may not have answered yet. */
  searching: boolean;
  /** Show a short message. */
  tell: (message: string) => void;
  /** Run an action and show why it failed. Returns whether it worked. */
  act: (action: Promise<unknown>) => Promise<boolean>;
}

const Context = createContext<CoreContext | null>(null);

export function useCore() {
  const context = useContext(Context);
  if (!context) throw new Error("The core is not available here.");
  return context;
}

function describeError(error: unknown) {
  return typeof error === "string" ? error : error instanceof Error ? error.message : "Something went wrong.";
}

function Toast({ text, onClose }: { text: string; onClose: () => void }) {
  const toast = useRef<HTMLButtonElement>(null);
  // Only a popover is visible in front of an open sheet. It has to be opened after the sheet.
  useEffect(() => { toast.current?.showPopover?.(); }, []);
  return <button ref={toast} className="toast" type="button" role="status" popover="manual" onClick={onClose}>{text}</button>;
}

interface ProviderProps {
  children: ReactNode;
  /** Another app has shared files. */
  onShared: () => void;
  waiting: ReactNode;
}

export function CoreProvider({ children, onShared, waiting }: ProviderProps) {
  const [state, setState] = useState<State>();
  const [broken, setBroken] = useState("");
  const [message, setMessage] = useState<{ id: number; text: string }>();
  const shared = useRef(onShared);
  useEffect(() => { shared.current = onShared; });

  const tell = useCallback((text: string) => setMessage({ id: Date.now(), text }), []);
  const act = useCallback(async (action: Promise<unknown>) => {
    try {
      await action;
      return true;
    } catch (error) {
      tell(describeError(error));
      return false;
    }
  }, [tell]);

  useEffect(() => {
    listen((update) => {
      if (update.type === "state") {
        setState(update.state);
        setBroken("");
      } else if (update.type === "broken") {
        setBroken(update.message);
      } else {
        if (update.added) shared.current();
        if (update.refused) tell(refusedMessage(update.refused));
      }
    }).catch((error: unknown) => setBroken(describeError(error)));
  }, [tell]);

  const theme = state?.settings.theme;
  useEffect(() => {
    if (theme) document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    if (!message) return;
    const timer = setTimeout(() => setMessage(undefined), 5000);
    return () => clearTimeout(timer);
  }, [message]);

  const recent = useSearching();
  const searching = recent && Boolean(state?.settings.automatic_discovery);
  const context = useMemo(() => state && { state, searching, tell, act }, [state, searching, tell, act]);
  if (broken) {
    return (
      <main className="broken" role="alert">
        <h1>ONYX Transfer could not start</h1>
        <p>{broken}</p>
      </main>
    );
  }
  return (
    <Context value={context ?? null}>
      {context ? children : waiting}
      {message && <Toast key={message.id} text={message.text} onClose={() => setMessage(undefined)} />}
    </Context>
  );
}

function refusedMessage(refused: number) {
  return `${refused === 1 ? "One file was" : `${refused} files were`} not added. A transfer can hold up to 256 files.`;
}

/** Let the user select files. */
export function usePickFiles() {
  const { act, tell } = useCore();
  return useCallback((media: boolean) => act(core.pickFiles(media).then(({ refused }) => {
    if (refused) tell(refusedMessage(refused));
  })), [act, tell]);
}
