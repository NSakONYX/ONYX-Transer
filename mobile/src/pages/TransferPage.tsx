import { useState } from "react";
import { Bookmark, Check, ChevronRight, FileInput, Files, FilterX, Folder, Images, Inbox, Link2, LoaderCircle, Send, Users, WifiOff, X } from "lucide-react";
import { toggleRecipients } from "../../../frontend/src/services/devices.ts";
import { countRules, ruleSummary, wholeFolder } from "../../../frontend/src/services/exclusions.ts";
import { formatBytes, formatFiles } from "../../../frontend/src/services/format.ts";
import type { FileRequest } from "../../../frontend/src/types/backend.ts";
import { PageHeader } from "../components/Brand.tsx";
import { Switch } from "../components/Controls.tsx";
import { DeviceRow } from "../components/DeviceRow.tsx";
import { ExclusionsSheet } from "../components/ExclusionsSheet.tsx";
import { FileList } from "../components/FileList.tsx";
import { HistoryList } from "../components/HistoryList.tsx";
import { OperationCard } from "../components/OperationCard.tsx";
import { PeerRequests, useNames } from "../components/PeerRequests.tsx";
import { PresetList, SavePresetSheet, UsePresetSheet } from "../components/PresetSheets.tsx";
import { PickButtons, SkippedSheet } from "../components/SelectionSheets.tsx";
import { Sheet } from "../components/Sheet.tsx";
import { TransferCard } from "../components/TransferCard.tsx";
import { useCore, usePick } from "../hooks/useCore.tsx";
import { core, type Prepared, type SelectedFile, type Transfer } from "../services/core.ts";
import { countItems, describeFiles, describeSelected, isMoving, sum } from "../services/transfers.ts";

/** Finished transfers that are useful here. The history has all of them. */
const RECENT = 3;

/** How much the rules leave out of all selected folders. */
function savingsOf(selection: SelectedFile[]) {
  const folders = selection.flatMap(({ bytes, folder }) => (folder?.excluded ? { bytes: bytes ?? 0, files: folder.files, excluded: folder.excluded } : []));
  return {
    files: sum(folders.map(({ excluded }) => excluded.files)),
    bytes: sum(folders.map(({ excluded }) => excluded.bytes)),
    complete: folders.every(({ excluded }) => excluded.complete),
    whole: sum(folders.map((item) => wholeFolder(item.bytes, item.files, item.excluded).bytes)),
    rules: folders.flatMap(({ excluded }) => excluded.rules),
  };
}

/** What the rules do to the selected folders. */
function Savings({ selection }: { selection: SelectedFile[] }) {
  const { files, bytes, complete, whole, rules } = savingsOf(selection);
  if (!files) return <p className="note">The rules match nothing in {selection.filter((item) => item.folder).length === 1 ? "this folder" : "these folders"}.</p>;
  const least = complete ? "" : "at least ";
  return (
    <details className="savings">
      <summary>Leaves out {least}{formatFiles(files)} and {least}{formatBytes(bytes)} of {formatBytes(whole)}</summary>
      <ul>{rules.map(({ rule, files, bytes }, index) => <li key={index}><code>{rule}</code> {formatFiles(files)}, {formatBytes(bytes)}</li>)}</ul>
    </details>
  );
}

interface TransferPageProps {
  history: Transfer[] | undefined;
  recipients: string[];
  onRecipients: (fingerprints: string[]) => void;
  /** The request for files that this transfer answers. */
  answering: FileRequest | undefined;
  onStopAnswering: () => void;
  onShow: (target: string) => void;
  onPrepared: (prepared: Prepared) => void;
  onRequest: (id: number) => void;
  onPair: () => void;
  onHistory: () => void;
  onResend: (transfer: Transfer) => void;
}

export function TransferPage({
  history, recipients, onRecipients, answering, onStopAnswering, onShow, onPrepared, onRequest, onPair, onHistory, onResend,
}: TransferPageProps) {
  const { state, act } = useCore();
  const pick = usePick();
  const [reviewing, setReviewing] = useState(false);
  const [sending, setSending] = useState(false);
  const [update, setUpdate] = useState(false);
  const [explained, setExplained] = useState<number>();
  const [excluding, setExcluding] = useState(false);
  const [saving, setSaving] = useState(false);
  const [preset, setPreset] = useState<string>();
  const nameOf = useNames();
  const { selection, requests, transfers, exclusions } = state;
  const presets = state.presets.filter((preset) => preset.kind === "transfer");
  const shownPreset = presets.find(({ id }) => id === preset);
  const rules = countRules(exclusions);
  const paired = state.devices.filter((device) => device.paired);
  const wanted = answering ? [answering.peer_id] : recipients;
  const listed = paired.filter((device) => wanted.includes(device.fingerprint));
  const chosen = listed.length || answering ? listed : paired.length === 1 ? paired : [];
  const names = chosen.map(({ name }) => name).join(", ");
  const measured = selection.every((file) => file.bytes !== null);
  const bytes = sum(selection.map((file) => file.bytes ?? 0));
  const size = measured ? formatBytes(bytes) : bytes ? `at least ${formatBytes(bytes)}` : "unknown size";
  const folders = selection.filter((item) => item.folder);
  const reading = folders.some(({ folder }) => folder?.reading);
  const broken = folders.some(({ folder }) => folder?.error);
  const skipped = sum(folders.map(({ folder }) => folder?.skipped ?? 0));
  const explainedItem = selection.find((item) => item.id === explained);
  const groups = state.groups.filter((group) => group.members.length > 0);
  const known = [...transfers, ...(history ?? [])];
  const operations = state.operations.map((operation) => ({ operation, parts: known.filter(({ id }) => operation.transfers.includes(id)) }))
    .filter(({ parts }) => parts.length > 0);
  // A transfer to several devices has one card for all of them.
  const single = transfers.filter(({ id }) => !state.operations.some((operation) => operation.transfers.includes(id)));
  const waiting = transfers.filter((transfer) => transfer.status === "queued").length;
  const moving = transfers.filter(isMoving).length - waiting;

  async function send() {
    if (!chosen.length || sending) return;
    setSending(true);
    const changes = update && folders.length > 0;
    if (await act(answering ? core.answerFileRequest(answering.id, changes) : core.send(chosen.map(({ fingerprint }) => fingerprint), changes))) {
      setReviewing(false);
      setUpdate(false);
      if (answering) onStopAnswering();
      core.haptic("confirm");
      void core.requestNotifications().catch(() => false);
    }
    setSending(false);
  }

  return (
    <>
      <PageHeader title="Transfer" />

      {!state.device.addresses.length && (
        <section className="card banner" role="status">
          <WifiOff size={20} aria-hidden="true" />
          <p><strong>No local network</strong><br />Connect to the Wi-Fi of your other devices. {transfers.some(isMoving) && "Transfers continue then by themselves."}</p>
        </section>
      )}

      {requests.length > 0 && (
        <section aria-label="Requests">
          {requests.map((request) => (
            <button className="row card request" type="button" key={request.id} onClick={() => onRequest(request.id)}>
              <span className="row-icon"><Inbox size={20} aria-hidden="true" /></span>
              <span className="row-text">
                <strong>{request.peer_name} wants to send {request.folder ? "a folder" : "files"}</strong>
                <small className="one-line">{describeFiles(request.files)} · {formatBytes(request.total_bytes)}</small>
              </span>
              <span className="pill">Answer</span>
            </button>
          ))}
        </section>
      )}

      <PeerRequests all={false} answering={answering?.id} onShow={onShow} />

      {answering && (
        <section className="card banner answering" role="status">
          <FileInput size={20} aria-hidden="true" />
          <p><strong>Files for {nameOf(answering.peer_id)}</strong>{answering.text && <><br /><span className="message">{answering.text}</span></>}</p>
          <button className="icon-button" type="button" aria-label="Answer later" onClick={onStopAnswering}><X size={18} aria-hidden="true" /></button>
        </section>
      )}

      {selection.length === 0 ? (
        <section className="card picker">
          <h2>{answering ? "Choose what to send" : "Send files"}</h2>
          <PickButtons primary />
        </section>
      ) : (
        <>
          <section>
            <div className="section-heading">
              <h2>{countItems(selection)} · {size}</h2>
              <button className="text-button" type="button" onClick={() => void act(core.deselect())}>Clear</button>
            </div>
            <div className="card">
              <FileList files={selection}
                note={(item) => item.folder?.skipped
                  ? <button className="note-button" type="button" onClick={() => setExplained(item.id)}>{describeSelected(item)} · <u>{item.folder.skipped} not included</u></button>
                  : <span data-tone={item.folder?.error ? "bad" : undefined}>{describeSelected(item)}</span>}
                action={(item) => <>
                  {item.folder?.reading && <LoaderCircle className="spinner" size={18} aria-hidden="true" />}
                  <button className="icon-button" type="button" aria-label={`Remove ${item.name}`} onClick={() => void act(core.deselect(item.id))}>
                    <X size={18} aria-hidden="true" />
                  </button>
                </>} />
              <div className="add-row" role="group" aria-label="Add more">
                <span className="note">Add</span>
                <button className="text-button" type="button" onClick={() => void pick("files")}><Files size={17} aria-hidden="true" />Files</button>
                <button className="text-button" type="button" onClick={() => void pick("photos")}><Images size={17} aria-hidden="true" />Photos</button>
                <button className="text-button" type="button" onClick={() => void pick("folder")}><Folder size={17} aria-hidden="true" />Folder</button>
              </div>
            </div>
            {folders.length > 0 && (
              <button className="row card exclusions" type="button" onClick={() => setExcluding(true)}>
                <span className="row-icon"><FilterX size={20} aria-hidden="true" /></span>
                <span className="row-text"><strong>Leave out files</strong><small>{rules ? ruleSummary(exclusions) : "Such as target/ or node_modules/. Nothing is left out now."}</small></span>
                <ChevronRight className="muted" size={20} aria-hidden="true" />
              </button>
            )}
            {rules > 0 && folders.length > 0 && !reading && <Savings selection={selection} />}
          </section>
          <section>
            <div className="section-heading">
              <h2 id="recipients">Send to</h2>
              {!answering && paired.length > 1 && <small>{chosen.length > 1 ? `${chosen.length} devices` : "One or more devices"}</small>}
            </div>
            {!answering && groups.length > 0 && (
              <div className="chips group-chips" role="group" aria-label="Groups">
                {groups.map((group) => (
                  <button className="chip" type="button" key={group.id} aria-pressed={group.members.every((member) => chosen.some(({ fingerprint }) => fingerprint === member))}
                    onClick={() => onRecipients(toggleRecipients(chosen.map(({ fingerprint }) => fingerprint), group.members))}>
                    <Users size={16} aria-hidden="true" /><span className="one-line">{group.name}</span><small>{group.members.length}</small>
                  </button>
                ))}
              </div>
            )}
            {paired.length > 0 ? (
              <div className="card list" role="group" aria-labelledby="recipients">
                {(answering ? chosen : paired).map((device) => {
                  const checked = chosen.includes(device);
                  return (
                    <DeviceRow key={device.fingerprint} device={device} checked={checked} fixed={Boolean(answering)}
                      onPress={() => onRecipients(checked ? wanted.filter((id) => id !== device.fingerprint) : [...chosen.map(({ fingerprint }) => fingerprint), device.fingerprint])}>
                      <span className="check" aria-hidden="true">{checked && <Check size={15} strokeWidth={3} />}</span>
                    </DeviceRow>
                  );
                })}
              </div>
            ) : (
              <div className="card">
                <p>Pair a device first. This has to be done only once.</p>
                <div className="buttons">
                  <button className="button primary" type="button" onClick={onPair}><Link2 size={18} aria-hidden="true" />Pair a device</button>
                </div>
              </div>
            )}
          </section>
          {paired.length > 0 && (
            <button className="button primary large" type="button" disabled={!chosen.length || reading || broken} onClick={() => setReviewing(true)}>
              <Send size={18} aria-hidden="true" />{broken ? "Remove the unreadable folder" : reading ? "Reading the folder…" : chosen.length ? "Continue" : "Choose a device"}
            </button>
          )}
        </>
      )}

      {selection.length === 0 && !answering && presets.length > 0 && (
        <section>
          <div className="section-heading"><h2>Presets</h2></div>
          <PresetList presets={presets} onShow={setPreset} />
        </section>
      )}

      {(transfers.length > 0 || operations.length > 0) && (
        <section>
          <div className="section-heading">
            <h2>Transfers</h2>
            <small>{[moving > 0 && `${moving} active`, waiting > 0 && `${waiting} waiting`].filter(Boolean).join(" · ")}</small>
          </div>
          <div className="stack">
            {operations.map(({ operation, parts }) => <OperationCard key={operation.id} operation={operation} transfers={parts} />)}
            {single.map((transfer) => <TransferCard key={transfer.id} transfer={transfer} />)}
          </div>
        </section>
      )}

      {history && history.length > 0 && (
        <section>
          <div className="section-heading">
            <h2>Recent</h2>
            {history.length > RECENT && <button className="text-button" type="button" onClick={onHistory}>Show all</button>}
          </div>
          <HistoryList history={history.slice(0, RECENT)} onResend={onResend} />
        </section>
      )}

      {reviewing && chosen.length > 0 && selection.length > 0 && (saving
        ? <SavePresetSheet recipients={chosen.map(({ fingerprint }) => fingerprint)} update={update && folders.length > 0} onClose={() => setSaving(false)} />
        : <Sheet title={chosen.length > 1 ? `Send to ${chosen.length} devices?` : `Send to ${names}?`} onClose={() => setReviewing(false)} actions={<>
          <button className="button" type="button" onClick={() => setReviewing(false)}>Back</button>
          <button className="button primary" type="button" disabled={sending || reading || broken} onClick={() => void send()}>
            <Send size={18} aria-hidden="true" />Send
          </button>
        </>}>
          <p className="lead">{countItems(selection)}, {size}{chosen.length > 1 && ` to each of ${names}`}</p>
          <FileList files={selection} note={describeSelected} />
          {skipped > 0 && <p className="note">{skipped === 1 ? "One item in the folder" : `${skipped} items in the folders`} cannot be sent and will be missing.</p>}
          {rules > 0 && folders.length > 0 && <div><p className="note">Left out: {ruleSummary(exclusions)}</p><Savings selection={selection} /></div>}
          {folders.length > 0 && (
            <div className="card list">
              <Switch label="Only send changes" checked={update} onChange={setUpdate}
                note="Compares the folder with an earlier copy on the other device, which is chosen there. Unchanged files are not sent again." />
            </div>
          )}
          <p className="note">{folders.length > 0 && selection.length > 1 ? "Every folder is a transfer of its own, and someone has to accept each of them" : "Someone has to accept this"} on {chosen.length > 1 ? "every device" : names}, unless Auto-Accept is turned on there. The connection is encrypted, and every file is verified.</p>
          {!answering && <button className="text-button" type="button" onClick={() => setSaving(true)}><Bookmark size={16} aria-hidden="true" />Save as preset</button>}
        </Sheet>
      )}
      {excluding && <ExclusionsSheet onClose={() => setExcluding(false)} />}
      {shownPreset && <UsePresetSheet preset={shownPreset} onClose={() => setPreset(undefined)}
        onUse={(prepared) => { setPreset(undefined); setUpdate(prepared.update); onPrepared(prepared); }} />}
      {explainedItem && <SkippedSheet item={explainedItem} onClose={() => setExplained(undefined)} />}
    </>
  );
}
