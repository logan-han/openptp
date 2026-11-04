/** Buttons, cards and spinners used across the viewer and crop editor. */
import { LoaderCircle } from "lucide-react";
import type { ButtonHTMLAttributes, ReactNode, Ref } from "react";

export function cx(...names: Array<string | false | null | undefined>): string {
  return names.filter(Boolean).join(" ");
}

export interface IconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "aria-label" | "aria-pressed"> {
  /** Accessible name, also shown in the tooltip. */
  label: string;
  /** Shortcut shown in the tooltip, for example "I" or "Esc". */
  shortcut?: string;
  /** `aria-keyshortcuts` value when it differs from `shortcut`. */
  keyShortcuts?: string;
  /** Tooltip text when the button is disabled, explaining why. */
  disabledReason?: string;
  pressed?: boolean;
  tone?: "pick" | "reject" | "danger";
  tipAlign?: "start" | "end";
  tipSide?: "above";
  ref?: Ref<HTMLButtonElement>;
  children: ReactNode;
}

/** Square icon button with a tooltip naming the action and its shortcut. */
export function IconButton({
  label,
  shortcut,
  keyShortcuts,
  disabledReason,
  pressed,
  tone,
  tipAlign,
  tipSide,
  className,
  disabled,
  children,
  ref,
  ...rest
}: IconButtonProps) {
  const tip = disabled && disabledReason ? disabledReason : shortcut ? `${label} (${shortcut})` : label;
  return (
    <button
      ref={ref}
      type="button"
      className={cx("pv-icon-btn", "pv-tip", tone && `pv-icon-btn--${tone}`, className)}
      aria-label={label}
      aria-pressed={pressed}
      aria-keyshortcuts={keyShortcuts ?? (shortcut && shortcut.length === 1 ? shortcut : undefined)}
      data-tip={tip}
      data-tip-align={tipAlign}
      data-tip-side={tipSide}
      disabled={disabled}
      {...rest}
    >
      {children}
    </button>
  );
}

export function Spinner({ label, size = 20 }: { label?: string; size?: number }) {
  return (
    <LoaderCircle
      className="pv-spin"
      size={size}
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    />
  );
}

export interface StateCardProps {
  icon: ReactNode;
  title: string;
  children?: ReactNode;
  actions?: ReactNode;
  tone?: "error";
}

/** Centred message over the stage: videos, unsupported files and load failures. */
export function StateCard({ icon, title, children, actions, tone }: StateCardProps) {
  return (
    <div className="pv-card" data-tone={tone} role={tone === "error" ? "alert" : "status"}>
      <div className="pv-card-icon" aria-hidden="true">
        {icon}
      </div>
      <p className="pv-card-title">{title}</p>
      {children ? <p className="pv-card-body">{children}</p> : null}
      {actions ? <div className="pv-card-actions">{actions}</div> : null}
    </div>
  );
}

/** True when keys typed here belong to the control (text fields, sliders, menus). */
export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag !== "INPUT") return false;
  const type = (target as HTMLInputElement).type;
  return type !== "checkbox" && type !== "radio" && type !== "button" && type !== "submit" && type !== "reset";
}

/** True when Enter or Space already does something here (buttons, links, checkboxes). */
export function isActivatableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "BUTTON" || tag === "A" || tag === "SUMMARY" || tag === "SELECT" || tag === "TEXTAREA") return true;
  if (tag === "INPUT") {
    const type = (target as HTMLInputElement).type;
    return type === "checkbox" || type === "radio" || type === "button" || type === "submit" || type === "reset";
  }
  return false;
}

const FOCUSABLE =
  'a[href], button, input, select, textarea, summary, [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

/** Focusable elements inside `root`, in tab order of the DOM. */
export function focusableWithin(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    (el) => el.tabIndex >= 0 && !el.hasAttribute("disabled") && !el.closest("[hidden], [inert], [aria-hidden='true']"),
  );
}

/** Keep Tab and Shift+Tab inside `root`. Returns true when it moved focus itself. */
export function trapTab(event: { shiftKey: boolean; preventDefault(): void }, root: HTMLElement): boolean {
  const items = focusableWithin(root);
  if (items.length === 0) {
    event.preventDefault();
    root.focus();
    return true;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  const inside = active instanceof HTMLElement && root.contains(active);
  if (event.shiftKey && (!inside || active === first || active === root)) {
    event.preventDefault();
    last.focus();
    return true;
  }
  if (!event.shiftKey && (!inside || active === last)) {
    event.preventDefault();
    first.focus();
    return true;
  }
  return false;
}
