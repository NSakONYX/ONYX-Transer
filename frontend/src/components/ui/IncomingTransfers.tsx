import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { PropsWithChildren } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { X } from "lucide-react";
import { useBackend } from "../../context/BackendProvider";
import { useAction } from "../../hooks/useAction";
import { useDeviceNames } from "../../hooks/useDevices";
import { requestElementId } from "../../hooks/useNotificationFocus";
import { backendApi, describeError } from "../../services/backend";
import { formatBytes, formatDate, formatFiles } from "../../services/format";
import { takenNote } from "../../services/transfers";
import type { AutoAccepted, IncomingRequest, RequestResult } from "../../types/backend";
import { BaseChoice } from "./BaseChoice";
import type { Base } from "./BaseChoice";
import { SessionControls } from "./SessionControls";

type Decision = { state: "choosing" | "sending" | "submitted" | "closed" | "failed"; error?: string };
const emptyRequests: IncomingRequest[] = [];
const outcomes: Record<RequestResult["decision"], string> = {
  rejected: "declined",
  expired: "expired",
  interrupted: "interrupted",
  cancelled: "cancelled",
};

// A modal dialog stays above every page and any other open dialog. The dialog
// itself takes the initial focus, so a stray key press cannot accept a file.
function ApprovalDialog({ children }: PropsWithChildren) {
  const element = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    const dialog = element.current;
    if (!dialog) return;
    dialog.showModal();
    dialog.focus();
    // Closing before removal returns the focus to its previous place.
    return () => dialog.close();
  }, []);

  return (
    <dialog className="device-dialog incoming-dialog" ref={element} tabIndex={-1}
      aria-labelledby="approval-heading" onCancel={(event) => event.preventDefault()}
      onClose={({ currentTarget }) => {
        // The browser can force a dialog closed. Requests still need an answer.
        if (currentTarget.isConnected && !currentTarget.open) currentTarget.showModal();
      }}>
      <h2 id="approval-heading">Incoming transfer request</h2>
      {children}
    </dialog>
  );
}

/** Tells about a transfer that a rule of the user has accepted. */
function AcceptedNotice({ item, name, online, onDismiss }: {
  item: AutoAccepted;
  name: string;
  online: boolean;
  onDismiss: () => void;
}) {
  const { pending, error, run } = useAction();
  const { view } = useBackend();
  const enabled = view.snapshot?.device_profiles.some((profile) => profile.fingerprint === item.peer_id && profile.auto_accept);
  return (
    <li className="live-row">
      <div className="file-details" role="status">
        <strong title={item.filename}>{item.filename}</strong>
        <span title={item.receive_directory}>Accepted automatically from {name} · {formatBytes(item.total_bytes)} · {
          formatDate(item.accepted_at)} · {item.receive_directory}</span>
        {error && <span className="error-text" role="alert">{error}</span>}
      </div>
      {enabled && <button type="button" className="text-button" disabled={!online || pending !== null}
        aria-label={`Turn off Auto-Accept for ${name}`}
        onClick={() => void run("off", () => backendApi.changeProfile(item.peer_id, { auto_accept: false }))}>
        Turn off Auto-Accept
      </button>}
      <button type="button" className="icon-button" aria-label={`Dismiss notice for ${item.filename}`} onClick={onDismiss}>
        <X size={15} aria-hidden="true" />
      </button>
    </li>
  );
}

export function IncomingTransfers() {
  const { view } = useBackend();
  const names = useDeviceNames();
  const requests = view.snapshot?.pending_requests ?? emptyRequests;
  // The rules of a device are applied to a new request before the user sees it.
  const shown = requests.filter((request) => request.status !== "preparing");
  const results = view.snapshot?.request_results ?? [];
  const sessions = new Map(view.snapshot?.sessions.map((session) => [session.id, session]));
  const [decisions, setDecisions] = useState<Record<string, Decision>>({});
  const [dismissed, setDismissed] = useState<string[]>([]);
  const [bases, setBases] = useState<Record<string, Base>>({});
  // The numbers of the files that the user does not want, by request.
  const [unwanted, setUnwanted] = useState<Record<string, number[]>>({});
  const locked = useRef(new Set<string>());

  useEffect(() => {
    if (view.status !== "connected") return;
    const pending = new Set(requests.map((request) => request.id));
    for (const id of locked.current) if (!pending.has(id)) locked.current.delete(id);
    setDecisions((previous) => {
      const current = Object.entries(previous).filter(([id]) => pending.has(id));
      return current.length === Object.keys(previous).length ? previous : Object.fromEntries(current);
    });
  }, [requests, view.status, decisions]);

  const wantedFiles = ({ id, files, selectable }: IncomingRequest) => files && selectable
    ? files.map((_, index) => index).filter((index) => !unwanted[id]?.includes(index)) : null;

  async function decide(id: string, accept: boolean) {
    if (locked.current.has(id) || view.status !== "connected"
      || !requests.some((request) => request.id === id && request.status === "pending")) return;
    locked.current.add(id);
    setDecisions((current) => ({ ...current, [id]: { state: "sending" } }));
    try {
      const request = requests.find((item) => item.id === id);
      const wanted = accept && request ? wantedFiles(request) : null;
      const part = wanted && wanted.length < (request?.files?.length ?? 0) ? wanted : null;
      await backendApi.decide(id, accept, accept ? bases[id] ?? null : null, part);
      setDecisions((current) => ({ ...current, [id]: { state: "submitted" } }));
    } catch (error) {
      const closed = typeof error === "object" && error !== null && "code" in error
        && (error.code === "not_found" || error.code === "conflict");
      if (!closed) locked.current.delete(id);
      setDecisions((current) => ({
        ...current,
        [id]: { state: closed ? "closed" : "failed", error: describeError(error) },
      }));
    }
  }

  // The chosen folder applies to this transfer only.
  async function changeFolder({ id, receive_directory }: IncomingRequest) {
    if (locked.current.has(id) || view.status !== "connected") return;
    locked.current.add(id);
    setDecisions((current) => ({ ...current, [id]: { state: "choosing" } }));
    let failure: Decision | undefined;
    try {
      const directory = await open({
        directory: true,
        multiple: false,
        defaultPath: receive_directory ?? undefined,
        title: "Choose a folder for this transfer",
      });
      if (directory !== null) await backendApi.changeLocation(id, directory);
    } catch (error) {
      failure = { state: "failed", error: describeError(error) };
    }
    locked.current.delete(id);
    setDecisions(({ [id]: _, ...current }) => failure ? { ...current, [id]: failure } : current);
  }

  const visibleResults = results.filter((result) => !dismissed.includes(result.id)).reverse();
  const accepted = view.snapshot?.auto_accepted ?? [];
  const visibleAccepted = accepted.filter((item) => !dismissed.includes(item.id)).reverse();
  if (!shown.length && !visibleResults.length && !visibleAccepted.length) return null;

  function dismiss(ids: string[]) {
    const known = new Set([...results, ...accepted].map((item) => item.id));
    setDismissed((previous) => [...previous.filter((id) => known.has(id)), ...ids]);
  }

  return (
    <>
      {shown.length > 0 && <ApprovalDialog>
        <ul className="live-list">
          {shown.map((request) => {
            const decision = decisions[request.id];
            const submitted = request.status === "responded" || decision?.state === "submitted";
            const identity = request.peer_id.slice(0, 12);
            const session = request.session_id ? sessions.get(request.session_id) : undefined;
            const unavailable = view.status !== "connected" || session?.cancel_requested
              || (decision !== undefined && decision.state !== "failed");
            const title = request.files ? formatFiles(request.files.length) : request.filename;
            const wanted = wantedFiles(request);
            const chosen = wanted ? wanted.map((index) => request.files?.[index]).filter((file) => file !== undefined) : null;
            const partly = wanted !== null && wanted.length < (request.files?.length ?? 0);
            // A name that is taken only matters for a file that the user wants.
            const taken = takenNote(chosen ? { ...request,
              taken_names: request.taken_names.filter((name) => chosen.some((file) => file.name === name)) } : request);
            return (
              <li className="live-row" key={request.id} id={requestElementId(request.id)} tabIndex={-1}>
                <div className="file-details">
                  <strong title={request.filename}>{title}</strong>
                  {request.resuming && <span>Resume requested</span>}
                  {request.update && <span>Smart Folder Update</span>}
                  <span title={request.peer_id}>{names.get(request.peer_id) ?? identity} · Verified TLS identity</span>
                  <span>{request.file_count !== null && `Folder with ${formatFiles(request.file_count)} · `}{formatBytes(request.total_bytes)}</span>
                  {request.notice && <span className="request-notice">{request.notice}</span>}
                  {chosen && !submitted && <div className="selection-bar">
                    <span role="status">{chosen.length} of {formatFiles(request.files?.length ?? 0)} selected · {
                      formatBytes(chosen.reduce((sum, file) => sum + file.bytes, 0))}</span>
                    <span>
                      <button className="text-button" type="button" disabled={Boolean(unavailable) || !partly}
                        onClick={() => setUnwanted((current) => ({ ...current, [request.id]: [] }))}>Select all</button>
                      <button className="text-button" type="button" disabled={Boolean(unavailable) || !chosen.length}
                        onClick={() => setUnwanted((current) => ({ ...current, [request.id]: request.files?.map((_, index) => index) ?? [] }))}>
                        Deselect all</button>
                    </span>
                  </div>}
                  {request.files && <ul className="offered-files" aria-label="Files in this transfer" tabIndex={0}>
                    {request.files.map((file, index) => (
                      <li key={file.name}>
                        {wanted ? <label className="offered-choice">
                          <input type="checkbox" checked={wanted.includes(index)} disabled={Boolean(unavailable) || submitted}
                            onChange={(event) => {
                              const others = (unwanted[request.id] ?? []).filter((number) => number !== index);
                              setUnwanted((current) => ({ ...current, [request.id]: event.target.checked ? others : [...others, index] }));
                            }} />
                          <span title={file.name}>{file.name}</span>
                          <span>{request.subfolders[index] && `${request.subfolders[index]} · `}{formatBytes(file.bytes)}</span>
                        </label> : <>
                          <span title={file.name}>{file.name}</span>
                          <span>{request.subfolders[index] && `${request.subfolders[index]} · `}{formatBytes(file.bytes)}</span>
                        </>}
                      </li>
                    ))}
                  </ul>}
                  {request.receive_directory && <div className="save-location">
                    <span title={request.receive_directory}>Save to {request.receive_directory}{
                      !request.files && request.subfolders[0] ? ` in ${request.subfolders[0]}`
                        : request.subfolders.length > 0 && " in a folder for each file type"}</span>
                    {!request.resuming && !submitted && (
                      <button className="text-button" type="button" aria-label={`Change folder for ${title}`}
                        disabled={unavailable} onClick={() => void changeFolder(request)}>Change folder</button>
                    )}
                  </div>}
                  {taken && <span className="error-text" role="status">{taken}</span>}
                  {request.saved_name && request.saved_name !== request.filename && (
                    <span title={request.saved_name}>The name is taken. The folder will be saved as {request.saved_name}</span>
                  )}
                  {request.update && !submitted && <BaseChoice request={request} value={bases[request.id]} disabled={Boolean(unavailable)}
                    onChange={(base) => setBases((current) => ({ ...current, [request.id]: base }))} />}
                  {decision?.error && <span className="error-text" role="alert">{decision.error}</span>}
                </div>
                <div className="button-group">
                  {submitted ? <span className="field-note">Decision submitted</span> : <>
                    <button className="button" type="button" aria-label={`Decline ${title}`}
                      disabled={unavailable}
                      onClick={() => void decide(request.id, false)}>{request.files ? "Decline all" : "Decline"}</button>
                    <button className="button primary-button" type="button" aria-label={`Accept ${title}`}
                      disabled={unavailable || taken !== null || chosen?.length === 0 || (request.update && bases[request.id] === undefined)}
                      onClick={(event) => {
                          // The next request can move under the pointer during a double click.
                          if (event.detail < 2) void decide(request.id, true);
                        }}>{partly ? "Accept selected" : request.files ? "Accept all" : "Accept"}</button>
                  </>}
                  {session && session.file_count > 1 && !request.files && <SessionControls session={session} online={view.status === "connected"} />}
                </div>
              </li>
            );
          })}
        </ul>
      </ApprovalDialog>}
      {visibleResults.length + visibleAccepted.length > 0 && <section className="incoming-notices" aria-labelledby="incoming-heading">
        <div className="section-heading">
          <h2 id="incoming-heading">Incoming transfers</h2>
          {visibleResults.length + visibleAccepted.length > 1 && <button type="button" className="text-button"
            onClick={() => dismiss([...visibleResults, ...visibleAccepted].map((item) => item.id))}>Dismiss all</button>}
        </div>
        <ul className="live-list">
          {visibleAccepted.map((item) => (
            <AcceptedNotice key={item.id} item={item} name={names.get(item.peer_id) ?? item.peer_id.slice(0, 12)}
              online={view.status === "connected"} onDismiss={() => dismiss([item.id])} />
          ))}
          {visibleResults.map((result) => (
            <li className="live-row" key={result.id}>
              <div className="file-details" role="status">
                <strong>{result.filename}</strong>
                <span>Incoming request {outcomes[result.decision]}.</span>
              </div>
              <button type="button" className="icon-button" aria-label={`Dismiss notice for ${result.filename}`}
                onClick={() => dismiss([result.id])}>
                <X size={15} aria-hidden="true" />
              </button>
            </li>
          ))}
        </ul>
      </section>}
    </>
  );
}
