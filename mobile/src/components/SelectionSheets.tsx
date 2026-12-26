import { FilePlus2, Files, Folder, Images, Replace } from "lucide-react";
import { refusedMessage, useCore, usePick } from "../hooks/useCore.tsx";
import { core, type SelectedFile, type State } from "../services/core.ts";
import { countItems } from "../services/transfers.ts";
import { FileName } from "./FileList.tsx";
import { Sheet } from "./Sheet.tsx";

/** The three ways to select something. */
export function PickButtons({ primary }: { primary?: boolean }) {
  const pick = usePick();
  const style = `button stacked${primary ? " primary" : ""}`;
  return (
    <div className="buttons">
      <button className={style} type="button" onClick={() => void pick("files")}><Files size={20} aria-hidden="true" />Files</button>
      <button className={style} type="button" onClick={() => void pick("photos")}><Images size={20} aria-hidden="true" />Photos</button>
      <button className={style} type="button" onClick={() => void pick("folder")}><Folder size={20} aria-hidden="true" />Folder</button>
    </div>
  );
}

/** Another app has shared files while something else was prepared. */
export function SharedSheet({ shared, selection }: { shared: NonNullable<State["shared"]>; selection: SelectedFile[] }) {
  const { act, tell } = useCore();
  const answer = (action: "add" | "replace" | "forget") => void act(core.answerShare(action).then(({ refused }) => {
    if (refused) tell(refusedMessage(refused));
  }));
  return (
    <Sheet title="Add the shared files?" onClose={() => answer("forget")} actions={<>
      <button className="button" type="button" onClick={() => answer("replace")}><Replace size={18} aria-hidden="true" />Replace</button>
      <button className="button primary" type="button" onClick={() => answer("add")}><FilePlus2 size={18} aria-hidden="true" />Add</button>
    </>}>
      <p className="lead">{shared.count === 1 ? <strong className="file-name">{shared.name}</strong> : <><strong className="file-name">{shared.name}</strong> and {shared.count - 1} more</>}</p>
      <p>You have already selected {countItems(selection)}. Add the shared files to them, or send only the shared files.</p>
    </Sheet>
  );
}

/** Android has ended the access to files that should be sent again. */
export function MissingSheet({ names, onClose }: { names: string[]; onClose: () => void }) {
  return (
    <Sheet title="Select these again" onClose={onClose} actions={<button className="button" type="button" onClick={onClose}>Done</button>}>
      <p>The app can no longer read {names.length === 1 ? "this item" : "these items"}. Android ends the access after some time, or {names.length === 1 ? "it was" : "they were"} moved or deleted.</p>
      <ul className="plain-list">{names.map((name, index) => <li key={index}><FileName name={name} /></li>)}</ul>
      <PickButtons />
    </Sheet>
  );
}

/** What cannot be sent with a folder, and why. */
export function SkippedSheet({ item, onClose }: { item: SelectedFile; onClose: () => void }) {
  const { skipped = 0, skipped_entries: entries = [] } = item.folder ?? {};
  return (
    <Sheet title="Not included" onClose={onClose} actions={<button className="button" type="button" onClick={onClose}>OK</button>}>
      <p>{skipped === 1 ? "One item" : `${skipped} items`} of “{item.name}” cannot be sent. Everything else is sent.</p>
      <ul className="plain-list">
        {entries.map(({ path, reason }) => <li key={path}><FileName name={path} /><small>{reason}</small></li>)}
      </ul>
      {entries.length < skipped && <p className="note">And {skipped - entries.length} more.</p>}
    </Sheet>
  );
}
