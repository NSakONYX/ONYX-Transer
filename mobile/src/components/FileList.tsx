import { useState, type ReactNode } from "react";
import { File, FileArchive, FileAudio, FileImage, FileText, FileVideo, Folder } from "lucide-react";
import { formatBytes } from "../../../frontend/src/services/format.ts";

const icons = [
  { icon: FileImage, names: /\.(jpe?g|png|gif|webp|heic|heif|avif|bmp|svg|dng)$/i },
  { icon: FileVideo, names: /\.(mp4|mkv|mov|webm|avi|3gp|m4v)$/i },
  { icon: FileAudio, names: /\.(mp3|m4a|flac|wav|ogg|opus|aac)$/i },
  { icon: FileArchive, names: /\.(zip|rar|7z|tar|gz|xz|zst|apk|iso)$/i },
  { icon: FileText, names: /\.(txt|md|pdf|docx?|xlsx?|pptx?|odt|ods|csv|json|html?)$/i },
];

export function FileIcon({ name, folder }: { name: string; folder?: boolean }) {
  const Icon = folder ? Folder : icons.find(({ names }) => names.test(name))?.icon ?? File;
  return <Icon size={20} aria-hidden="true" />;
}

/** A long name in one line. A press shows all of it. */
export function FileName({ name }: { name: string }) {
  const [full, setFull] = useState(false);
  return <button className="file-name-button" type="button" aria-expanded={full} onClick={() => setFull(!full)}>{name}</button>;
}

interface Item {
  name: string;
  bytes: number | null;
  folder?: object | undefined;
}

interface FileListProps<T> {
  files: T[];
  /** What is on the right side of a file. */
  action?: (file: T) => ReactNode;
  note?: (file: T) => ReactNode;
}

const SHOWN = 4;

export function FileList<T extends Item>({ files, action, note }: FileListProps<T>) {
  const [all, setAll] = useState(false);
  // One hidden file would not save any space.
  const shown = all || files.length <= SHOWN + 1 ? files : files.slice(0, SHOWN);
  return (
    <>
      <ul className="file-list">
        {shown.map((file, index) => (
          <li key={index}>
            <FileIcon name={file.name} folder={Boolean(file.folder)} />
            <div className="row-text">
              <FileName name={file.name} />
              <small>{note?.(file) ?? (file.bytes === null ? "Unknown size" : formatBytes(file.bytes))}</small>
            </div>
            {action?.(file)}
          </li>
        ))}
      </ul>
      {shown.length < files.length && (
        <button className="text-button" type="button" onClick={() => setAll(true)}>Show all {files.length} items</button>
      )}
    </>
  );
}
