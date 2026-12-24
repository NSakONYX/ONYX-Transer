import { isTauri } from "@tauri-apps/api/core";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { PropsWithChildren } from "react";
import { backendApi, describeError } from "../services/backend";
import type { BackendView, History, Peer } from "../types/backend";

const initialView: BackendView = {
  revision: -1,
  connection: 0,
  status: "starting",
  message: null,
  snapshot: null,
};

type ReceiverAction = "startReceiver" | "stopReceiver" | "discover" | "restart";
type TrustAction = "pair" | "removePeer";
type BackendAction = ReceiverAction | TrustAction;

type Result<T> = {
  connection: number;
  data: T | null;
  error: string | null;
};

interface BackendContextValue {
  view: BackendView;
  peers: Result<Peer[]> | null;
  history: Result<History> | null;
  historyOffset: number;
  setHistoryOffset: (offset: number) => void;
  busy: BackendAction | null;
  actionError: string | null;
  clearActionError: () => void;
  act: (action: ReceiverAction) => Promise<void>;
  pair: (id: number, expected: string) => Promise<void>;
  removePeer: (fingerprint: string) => Promise<void>;
}

const BackendContext = createContext<BackendContextValue | null>(null);

export function BackendProvider({ children }: PropsWithChildren) {
  const [view, setView] = useState(initialView);
  const [peers, setPeers] = useState<(Result<Peer[]> & { revision: number; refresh: number }) | null>(null);
  const [peerRefresh, setPeerRefresh] = useState(0);
  const [history, setHistory] = useState<(Result<History> & { offset: number }) | null>(null);
  const [historyOffset, setHistoryOffset] = useState(0);
  const [busy, setBusy] = useState<BackendAction | null>(null);
  const operation = useRef(false);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauri()) {
      setView({ ...initialView, status: "disconnected", message: "Open the desktop app to connect to the backend." });
      return;
    }

    let disposed = false;
    let unlisten: (() => void) | undefined;

    function update(next: BackendView) {
      if (!disposed) setView((previous) => next.revision > previous.revision ? next : previous);
    }

    async function subscribe() {
      try {
        const stop = await backendApi.listen(update);
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;
        update(await backendApi.getView());
      } catch (error) {
        if (!disposed) {
          setView((previous) => previous.revision >= 0 ? previous : {
            ...initialView, status: "error", message: describeError(error),
          });
        }
      }
    }

    void subscribe();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const connection = view.status === "connected" ? view.connection : 0;
  const trustRevision = view.snapshot?.trust_revision ?? 0;
  const terminalTransfers = view.snapshot?.transfers.reduce(
    (count, transfer) => count + (transfer.status === "active" ? 0 : 1), 0,
  ) ?? 0;

  useEffect(() => {
    if (!connection) return;
    let current = true;
    void backendApi.peers().then(
      (data) => {
        if (current) setPeers({ connection, revision: trustRevision, refresh: peerRefresh, data, error: null });
      },
      (error: unknown) => {
        if (current) setPeers({ connection, revision: trustRevision, refresh: peerRefresh, data: null, error: describeError(error) });
      },
    );
    return () => { current = false; };
  }, [connection, peerRefresh, trustRevision]);

  useEffect(() => {
    if (!connection) return;
    let current = true;
    void backendApi.history(historyOffset).then(
      (data) => { if (current) setHistory({ connection, offset: historyOffset, data, error: null }); },
      (error: unknown) => {
        if (current) setHistory({ connection, offset: historyOffset, data: null, error: describeError(error) });
      },
    );
    return () => { current = false; };
  }, [connection, historyOffset, terminalTransfers]);

  const run = useCallback(async (action: BackendAction, request: () => Promise<unknown>) => {
    if (operation.current) throw new Error("Wait for the current desktop operation to finish.");
    operation.current = true;
    setBusy(action);
    setActionError(null);
    try {
      await request();
    } finally {
      operation.current = false;
      setBusy(null);
    }
  }, []);

  const act = useCallback((action: ReceiverAction) => run(action, async () => {
    await backendApi[action]();
    if (action === "discover") setPeerRefresh((previous) => previous + 1);
  }).catch((error: unknown) => setActionError(describeError(error))), [run]);

  const changeTrust = useCallback((action: TrustAction, request: () => Promise<unknown>) =>
    run(action, async () => {
      try {
        await request();
      } finally {
        // Even a lost response may follow a committed change.
        setPeerRefresh((previous) => previous + 1);
      }
    }), [run]);
  const pair = useCallback((id: number, expected: string) =>
    changeTrust("pair", () => backendApi.pair(id, expected)), [changeTrust]);
  const removePeer = useCallback((fingerprint: string) =>
    changeTrust("removePeer", () => backendApi.removePeer(fingerprint)), [changeTrust]);
  const clearActionError = useCallback(() => setActionError(null), []);

  const value = useMemo(() => ({
    view,
    peers: peers?.connection === connection && peers.revision === trustRevision && peers.refresh === peerRefresh ? peers : null,
    history: history?.connection === connection && history.offset === historyOffset ? history : null,
    historyOffset,
    setHistoryOffset,
    busy,
    actionError,
    clearActionError,
    act,
    pair,
    removePeer,
  }), [view, peers, history, connection, trustRevision, peerRefresh, historyOffset, busy, actionError, clearActionError, act, pair, removePeer]);

  return <BackendContext.Provider value={value}>{children}</BackendContext.Provider>;
}

export function useBackend() {
  const value = useContext(BackendContext);
  if (!value) throw new Error("BackendProvider is required");
  return value;
}
