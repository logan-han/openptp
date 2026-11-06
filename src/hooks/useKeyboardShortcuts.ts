import { useEffect } from "react";

import { hasPrimaryModifier } from "../lib/platform";
import { appStore } from "../store";
import type { NavDirection } from "../store/types";

const NON_TEXT_INPUTS = new Set(["checkbox", "radio", "button", "submit", "reset", "color", "file", "image"]);

/** Fields where keys mean text (or, for sliders and selects, values): shortcuts stay out. */
export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") return !NON_TEXT_INPUTS.has((target as HTMLInputElement).type);
  return false;
}

/** Controls that Space and Enter already activate. */
function isActivatable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.closest("button, a[href], input, summary, [role='button'], [role='checkbox']") !== null;
}

const NAV_KEYS: Record<string, NavDirection> = {
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
  Home: "home",
  End: "end",
  PageUp: "pageUp",
  PageDown: "pageDown",
};

/**
 * App-wide shortcuts (see the "?" overlay). Grid shortcuts only apply on the main screen
 * with no dialog or viewer open, and never while typing.
 */
export function handleShortcut(e: KeyboardEvent): void {
  if (e.defaultPrevented || e.isComposing) return;
  const state = appStore.getState();
  const a = state.actions;
  if (isTypingTarget(e.target)) return;
  // Dialogs and the viewer own the keyboard while they're open.
  if (state.dialog || state.pendingDelete || state.viewer) return;
  const mod = hasPrimaryModifier(e);

  if (mod && e.key === ",") {
    e.preventDefault();
    a.openDialog("settings");
    return;
  }
  if (e.key === "?" && !mod && !e.altKey) {
    e.preventDefault();
    a.openDialog("shortcuts");
    return;
  }
  if (!state.camera) return;

  const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  if (mod && !e.altKey) {
    if (key === "r") {
      e.preventDefault();
      void a.refresh();
    } else if (key === "a") {
      e.preventDefault();
      a.selectAll();
    }
    return;
  }
  if (e.altKey || e.metaKey || e.ctrlKey) return;

  const nav = NAV_KEYS[e.key];
  if (nav) {
    e.preventDefault();
    a.moveFocus(nav, e.shiftKey);
    return;
  }
  switch (key) {
    case " ":
    case "Enter":
      if (isActivatable(e.target)) return;
      e.preventDefault();
      a.openViewer();
      return;
    case "Escape":
      // The copy-only note closes first, as a popover would.
      if (state.copyOnlyNote) {
        e.preventDefault();
        a.dismissCopyOnlyNote();
      } else if (state.selection.selected.size > 0) {
        e.preventDefault();
        a.clearSelection();
      }
      return;
    case "Delete":
    case "Backspace":
      // On a camera that only allows copying, this brings up the copy-only note instead.
      e.preventDefault();
      a.deleteCurrent();
      return;
    default:
      return;
  }
}

export function useKeyboardShortcuts(): void {
  useEffect(() => {
    window.addEventListener("keydown", handleShortcut);
    return () => window.removeEventListener("keydown", handleShortcut);
  }, []);
}
