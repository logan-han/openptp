import { X } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";

interface DialogProps {
  title: ReactNode;
  onClose(): void;
  children: ReactNode;
  footer?: ReactNode;
  /** Wider panel for settings and diagnostics. */
  wide?: boolean;
  /** Element to focus first (defaults to the first focusable control). */
  initialFocus?: RefObject<HTMLElement | null>;
  /** Focus the panel itself rather than a control (dialogs that are mostly reading). */
  focusPanel?: boolean;
  /** Clicking the dimmed background closes the dialog (off for destructive confirmations). */
  dismissOnBackdrop?: boolean;
  /** Extra label for tests and assistive tech; defaults to the title. */
  ariaLabel?: string;
  describedBy?: string;
  testId?: string;
}

/**
 * Modal dialog on the native <dialog> element: it sits in the browser's top layer (above
 * the full-screen viewer), makes the rest of the window inert, keeps focus inside and closes
 * on Esc. Key presses don't leak to window-level shortcut handlers while it is open.
 */
export function Dialog({
  title,
  onClose,
  children,
  footer,
  wide,
  initialFocus,
  focusPanel,
  dismissOnBackdrop = true,
  ariaLabel,
  describedBy,
  testId,
}: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) {
      if (typeof dialog.showModal === "function") dialog.showModal();
      else dialog.setAttribute("open", "");
    }
    return () => {
      if (dialog.open && typeof dialog.close === "function") dialog.close();
      dialog.removeAttribute("open");
      // Give focus back to whatever opened the dialog, if it's still around.
      if (previous && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    const target = initialFocus?.current ?? (focusPanel ? panelRef.current : null);
    if (target) target.focus();
  }, [initialFocus, focusPanel]);

  return (
    <dialog
      ref={ref}
      className="dialog-root"
      aria-labelledby={ariaLabel ? undefined : titleId}
      aria-label={ariaLabel}
      aria-describedby={describedBy}
      data-testid={testId}
      onCancel={(e) => {
        // Esc: let React state decide (the dialog unmounts), instead of the browser closing it.
        e.preventDefault();
        onCloseRef.current();
      }}
      onKeyDown={(e) => {
        // Shortcuts listen on window; nothing typed in a dialog should reach them.
        e.stopPropagation();
        if (e.key === "Tab") trapTab(e.nativeEvent, ref.current);
      }}
    >
      <div className="dialog-scrim" onMouseDown={dismissOnBackdrop ? () => onCloseRef.current() : undefined} />
      <div ref={panelRef} className={`dialog-panel${wide ? " wide" : ""}`} tabIndex={-1}>
        <div className="dialog-header">
          <h2 className="dialog-title" id={titleId}>
            {title}
          </h2>
        </div>
        <div className="dialog-body">{children}</div>
        {footer ? <div className="dialog-footer">{footer}</div> : null}
        {/* Last in tab order so the first real control gets focus; shown top-right. */}
        <button
          type="button"
          className="icon-btn dialog-close"
          aria-label="Close"
          title="Close (Esc)"
          onClick={() => onCloseRef.current()}
        >
          <X size={16} />
        </button>
      </div>
    </dialog>
  );
}

const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** Keep Tab inside the dialog (engines without native inertness, such as older WebKitGTK). */
function trapTab(e: KeyboardEvent, root: HTMLElement | null) {
  if (!root) return;
  const items = [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null || el === document.activeElement);
  if (items.length === 0) return;
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (e.shiftKey && (active === first || !root.contains(active))) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && (active === last || !root.contains(active))) {
    e.preventDefault();
    first.focus();
  }
}
