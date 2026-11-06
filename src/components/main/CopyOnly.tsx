import { Info } from "lucide-react";
import { useId, useRef, type KeyboardEvent, type MouseEvent } from "react";

import { actions, useApp } from "../../store";
import { COPY_ONLY_BADGE, COPY_ONLY_BODY, COPY_ONLY_TIP, COPY_ONLY_TITLE } from "../common/copyOnly";

/**
 * "Copy only", next to the name of a camera that doesn't let computers delete or move photos over
 * USB. Its note says so: by itself once per camera when it connects, and again whenever the badge
 * is clicked, so the explanation stays at hand after "Got it". The note doesn't take the focus
 * or stop the grid from being used, and Esc closes it.
 */
export function CopyOnlyBadge() {
  const open = useApp((s) => s.copyOnlyNote);
  const badgeRef = useRef<HTMLButtonElement>(null);
  const noteId = useId();
  const titleId = useId();

  const dismiss = (e: MouseEvent | KeyboardEvent) => {
    // From the keyboard, the focus goes back to the badge rather than nowhere.
    const hadFocus = e.currentTarget.contains(document.activeElement);
    actions.dismissCopyOnlyNote();
    if (hadFocus) badgeRef.current?.focus({ preventScroll: true });
  };

  return (
    <div
      className="copy-only"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !open) return;
        // Esc closes the note here, before the grid would take it to clear the selection.
        e.preventDefault();
        e.stopPropagation();
        dismiss(e);
      }}
    >
      <button
        ref={badgeRef}
        type="button"
        className="copy-only-badge"
        aria-expanded={open}
        aria-controls={open ? noteId : undefined}
        title={open ? undefined : COPY_ONLY_TIP}
        data-testid="copy-only-badge"
        onClick={() => (open ? actions.dismissCopyOnlyNote() : actions.showCopyOnlyNote())}
      >
        {COPY_ONLY_BADGE}
      </button>
      {open ? (
        <div id={noteId} className="copy-only-note" role="status" aria-labelledby={titleId} data-testid="copy-only-note">
          <Info size={16} className="copy-only-note-icon" aria-hidden />
          <div className="copy-only-note-body">
            <p id={titleId} className="copy-only-note-title">
              {COPY_ONLY_TITLE}
            </p>
            <p className="copy-only-note-text">{COPY_ONLY_BODY}</p>
            <div className="copy-only-note-actions">
              <button type="button" className="btn btn-primary" onClick={dismiss}>
                Got it
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
