import { useEffect, useId, useRef, type ReactNode } from "react";
import { X } from "lucide-react";
import { useBack } from "../hooks/useBack.ts";

interface SheetProps {
  title: string;
  onClose: () => void;
  children: ReactNode;
  /** Buttons that stay visible while the content scrolls. */
  actions?: ReactNode;
}

/** A dialog at the lower edge of the screen, where a thumb reaches it. */
export function Sheet({ title, onClose, children, actions }: SheetProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useBack(true, onClose);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  return (
    <dialog ref={dialog} className="sheet" aria-labelledby={titleId}
      onCancel={(event) => { event.preventDefault(); onClose(); }}
      onClick={(event) => { if (event.target === dialog.current) onClose(); }}>
      <div className="sheet-body">
        <header className="sheet-header">
          <h2 id={titleId} tabIndex={-1} autoFocus>{title}</h2>
          <button className="icon-button" type="button" aria-label="Close" onClick={onClose}><X size={20} aria-hidden="true" /></button>
        </header>
        <div className="sheet-content">{children}</div>
        {actions && <footer className="sheet-actions">{actions}</footer>}
      </div>
    </dialog>
  );
}
