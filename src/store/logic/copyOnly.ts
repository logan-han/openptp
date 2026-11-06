// Cameras that only allow copying over USB (DeviceInfo leaves out DeleteObject): OpenPTP explains
// that once per camera, and remembers the cameras whose note was dismissed.

import type { CameraSummary } from "../../lib/types";
import type { KeyValueStorage } from "./storage";

/** Where OpenPTP remembers whose copy-only note was dismissed: a JSON array of camera keys. */
export const COPY_ONLY_DISMISSED_KEY = "openptp.copyOnly.dismissed";
/** The most recent cameras kept, so the list never grows without end. */
export const COPY_ONLY_REMEMBERED = 50;

/** Which camera a dismissal belongs to: its serial, or its model when it reports no serial. */
export function copyOnlyCameraKey(camera: Pick<CameraSummary, "serial" | "model">): string {
  const serial = camera.serial?.trim();
  return serial ? `sn:${serial}` : `model:${camera.model}`;
}

function dismissedKeys(storage: KeyValueStorage | null): string[] {
  if (!storage) return [];
  try {
    const raw = storage.getItem(COPY_ONLY_DISMISSED_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((key): key is string => typeof key === "string") : [];
  } catch {
    // Storage disabled or the value mangled: as if no note had been dismissed.
    return [];
  }
}

/** Whether the copy-only note was dismissed for the camera with this key. */
export function copyOnlyNoteDismissed(storage: KeyValueStorage | null, key: string): boolean {
  return dismissedKeys(storage).includes(key);
}

/** Remember that the copy-only note was dismissed for the camera with this key. */
export function rememberCopyOnlyNoteDismissed(storage: KeyValueStorage | null, key: string): void {
  if (!storage) return;
  try {
    const keys = [...dismissedKeys(storage).filter((k) => k !== key), key].slice(-COPY_ONLY_REMEMBERED);
    storage.setItem(COPY_ONLY_DISMISSED_KEY, JSON.stringify(keys));
  } catch {
    // Storage full or disabled: the note shows again on the next launch, which does no harm.
  }
}
