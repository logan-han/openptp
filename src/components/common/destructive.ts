import type { KeyboardEvent } from "react";

/**
 * Buttons that delete photos from the camera, or move them off it, are never pressed by Space.
 * Space closes the viewer and opens it from the grid, and a click can leave the focus on such
 * a button, so a Space meant for something else must not delete or move another photo. Enter
 * and clicks still press them.
 */
export const DESTRUCTIVE_ATTRIBUTE = "data-destructive";

/** True when `target` is, or is inside, a button that deletes or moves photos. */
export function isDestructiveTarget(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest(`[${DESTRUCTIVE_ATTRIBUTE}]`) !== null;
}

function swallowSpace(e: KeyboardEvent<HTMLElement>): void {
  // Browsers press a focused button on the Space key's release, and only if its press went
  // through, so stopping both keeps Space away from the button.
  if (e.key === " ") e.preventDefault();
}

/** Spread on a button that deletes or moves photos (when it has no key handlers of its own). */
export const destructiveButton = {
  [DESTRUCTIVE_ATTRIBUTE]: "",
  onKeyDown: swallowSpace,
  onKeyUp: swallowSpace,
} as const;
