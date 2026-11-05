// In-app updates: when OpenPTP checks by itself, and how the update's state reads to the user.

import type { AvailableUpdate, UpdatesOff } from "../../lib/backend/types";
import type { KeyValueStorage } from "./storage";

/** Where OpenPTP remembers when it last checked for updates (milliseconds since 1970). */
export const UPDATE_CHECK_KEY = "openptp.updates.lastCheck";
/** OpenPTP checks for updates by itself at launch, at most this often. */
export const UPDATE_CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;

/** When OpenPTP last checked, or null when it never has (or storage can't say). */
export function lastUpdateCheck(storage: KeyValueStorage | null): number | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(UPDATE_CHECK_KEY);
    if (raw === null) return null;
    const at = Number(raw);
    return Number.isFinite(at) && at > 0 ? at : null;
  } catch {
    return null;
  }
}

export function rememberUpdateCheck(storage: KeyValueStorage | null, at: number): void {
  if (!storage) return;
  try {
    storage.setItem(UPDATE_CHECK_KEY, String(Math.round(at)));
  } catch {
    // Storage full or disabled: the next launch checks again, which does no harm.
  }
}

/**
 * Whether the check at launch is due: OpenPTP never checked, or a day has passed. A last check
 * in the future means the clock went back, so it doesn't count.
 */
export function updateCheckDue(last: number | null, now: number): boolean {
  if (last === null) return true;
  return now < last || now - last >= UPDATE_CHECK_INTERVAL_MS;
}

/** How far the download has got, from 0 to 1, or null when the size isn't known. */
export function downloadFraction(downloaded: number, total: number | null): number | null {
  if (total === null || total <= 0) return null;
  return Math.min(1, Math.max(0, downloaded / total));
}

/** Release notes are Markdown; the UI shows them as plain text. */
export function plainNotes(notes: string | null): string | null {
  if (!notes) return null;
  const text = notes
    .replace(/\r\n?/g, "\n")
    // [label](https://…) reads as its label.
    .replace(/\[([^\]]+)\]\([^)\s]+\)/g, "$1")
    .split("\n")
    .map((line) =>
      line
        .replace(/^\s{0,3}#{1,6}\s+/, "")
        .replace(/^(\s*)[*+]\s+/, "$1- ")
        .replace(/(\*\*|__)(.+?)\1/g, "$2")
        .replace(/`([^`]+)`/g, "$1")
        .trimEnd(),
    )
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return text || null;
}

/** "OpenPTP 0.2.0 is available". */
export function availableTitle(update: Pick<AvailableUpdate, "version">): string {
  return `OpenPTP ${update.version} is available`;
}

/** What the About section says instead of offering updates. */
export function updatesOffText(reason: UpdatesOff): string {
  switch (reason) {
    case "flatpak":
      return "Flatpak keeps this copy of OpenPTP up to date, through your software centre.";
    case "development":
      return "Development builds don't update themselves.";
    case "selfTest":
      return "Updates are off while the self-test runs.";
    case "unpackaged":
      return "This copy wasn't installed from an OpenPTP release, so it doesn't update itself. Update it the way you installed it.";
  }
}
