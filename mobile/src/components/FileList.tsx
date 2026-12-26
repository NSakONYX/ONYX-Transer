import { useState, type ReactNode } from "react";
import { File, FileArchive, FileAudio, FileImage, FileText, FileVideo } from "lucide-react";
import { formatBytes } from "../../../frontend/src/services/format.ts";

const icons = [
  { icon: FileImage, names: /\.(jpe?g|png|gif|webp|heic|heif|avif|bmp|svg|dng)$/i },
  { icon: FileVideo, names: /\.(mp4|mkv|mov|webm|avi|3gp|m4v)$/i },
  { icon: FileAudio, names: /\.(mp3|m4a|flac|wav|ogg|opus|aac)$/i },
  { icon: FileArchive, names: /\.(zip|rar|7z|tar|gz|xz|zst|apk|iso)$/i },
  { icon: FileText, names: /\.(txt|md|pdf|docx?|xlsx?|pptx?|odt|ods|csv|json|html?)$/i },
];

export function FileIcon({ name }: { name: string }) {
  const Icon = icons.find(({ names }) => names.test(name))?.icon ?? File;
  return <Icon size={20} aria-hidden="true" />;
}

interface FileListProps<T> {
  files: T[];
  /** What is on the right side of a file. */
  action?: (file: T) => ReactNode;
  note?: (file: T) => ReactNode;
}

const SHOWN = 4;

export function FileList<T extends { name: string; bytes: number | null }>({ files, action, note }: FileListProps<T>) {
  const [all, setAll] = useState(false);
  // One hidden file would not save any space.
  const shown = all || files.length <= SHOWN + 1 ? files : files.slice(0, SHOWN);
  return (
    <>
      <ul className="file-list">
        {shown.map((file, index) => (
          <li key={index}>
            <FileIcon name={file.name} />
            <div className="row-text">
              <span className="file-name">{file.name}</span>
              <small>{note?.(file) ?? (file.bytes === null ? "Unknown size" : formatBytes(file.bytes))}</small>
            </div>
            {action?.(file)}
          </li>
        ))}
      </ul>
      {shown.length < files.length && (
        <button className="text-button" type="button" onClick={() => setAll(true)}>Show all {files.length} files</button>
      )}
    </>
  );
}
