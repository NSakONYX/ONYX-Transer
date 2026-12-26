import { useLayoutEffect, useRef } from "react";
import type { FormEvent, PropsWithChildren } from "react";

/**
 * A modal window with a form. While it is busy, Escape does not close it.
 * It focuses the field marked with `data-autofocus`, or itself, so that a stray key presses no button.
 * When it closes, the focus returns to the control that opened it.
 */
export function Dialog({ title, busy = false, wide = false, onClose, onSubmit, children }: PropsWithChildren<{
  title: string;
  busy?: boolean;
  wide?: boolean;
  onClose: () => void;
  onSubmit?: () => void;
}>) {
  const element = useRef<HTMLDialogElement>(null);

  // Closing the window before it leaves the page is what returns the focus.
  useLayoutEffect(() => {
    const dialog = element.current;
    if (!dialog) return;
    dialog.showModal();
    (dialog.querySelector<HTMLElement>("[data-autofocus]") ?? dialog).focus();
    return () => dialog.close();
  }, []);

  // Chromium closes a window on the second Escape in a row, even if the first one was refused.
  function closed() {
    const dialog = element.current;
    if (!dialog || dialog.open) return;
    if (busy) dialog.showModal();
    else onClose();
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    onSubmit?.();
  }

  return (
    <dialog className={wide ? "device-dialog wide-dialog" : "device-dialog"} ref={element} aria-label={title} tabIndex={-1}
      onCancel={(event) => { event.preventDefault(); if (!busy) onClose(); }} onClose={closed}>
      <form onSubmit={submit}>
        <h2>{title}</h2>
        {children}
      </form>
    </dialog>
  );
}
