// Culling marks. Item ids ("<storage>:<handle>") are only stable for one session, so marks
// are keyed by camera + storage + folder + base name and survive refreshes and reconnects.

import type { CameraSummary, Mark, PhotoItem } from "../../lib/types";

export const MARKS_STORAGE_KEY = "openptp.marks.v1";

export type MarkMap = Record<string, Mark>;

/** Which camera marks belong to: its serial, else its USB identity. */
export function markScope(camera: Pick<CameraSummary, "id" | "serial" | "vendorId" | "productId" | "isDemo">): string {
  if (camera.isDemo) return "demo";
  if (camera.serial) return `sn:${camera.serial}`;
  return `usb:${camera.vendorId.toString(16)}:${camera.productId.toString(16)}:${camera.id}`;
}

export function markKey(scope: string, item: Pick<PhotoItem, "storageId" | "folder" | "baseName">): string {
  return `${scope}|${item.storageId}|${item.folder}|${item.baseName}`;
}

/** Set or clear (`mark` null) the mark of every key; returns the same map when nothing changed. */
export function applyMark(marks: MarkMap, keys: Iterable<string>, mark: Mark | null): MarkMap {
  let next: MarkMap | null = null;
  for (const key of keys) {
    const current = marks[key];
    if (mark === null ? current === undefined : current === mark) continue;
    next ??= { ...marks };
    if (mark === null) delete next[key];
    else next[key] = mark;
  }
  return next ?? marks;
}

/** Remove marks of items that left the camera, so a later file with a reused name starts clean. */
export function forgetMarks(marks: MarkMap, keys: Iterable<string>): MarkMap {
  return applyMark(marks, keys, null);
}

/**
 * After a complete listing of `storageIds` for `scope`, drop marks of files that aren't on
 * the camera any more. Marks of other cameras and storages are untouched.
 */
export function pruneMarks(
  marks: MarkMap,
  scope: string,
  storageIds: ReadonlySet<number>,
  presentKeys: ReadonlySet<string>,
): MarkMap {
  let next: MarkMap | null = null;
  const prefix = `${scope}|`;
  for (const key of Object.keys(marks)) {
    if (!key.startsWith(prefix) || presentKeys.has(key)) continue;
    const storage = Number(key.slice(prefix.length, key.indexOf("|", prefix.length)));
    if (!storageIds.has(storage)) continue;
    next ??= { ...marks };
    delete next[key];
  }
  return next ?? marks;
}

export interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function loadMarks(storage: KeyValueStorage | null): MarkMap {
  if (!storage) return {};
  try {
    const raw = storage.getItem(MARKS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: MarkMap = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (value === "pick" || value === "reject") out[key] = value;
    }
    return out;
  } catch {
    return {};
  }
}

export function saveMarks(storage: KeyValueStorage | null, marks: MarkMap): void {
  if (!storage) return;
  try {
    storage.setItem(MARKS_STORAGE_KEY, JSON.stringify(marks));
  } catch {
    // Storage full or disabled: marks still work for this session.
  }
}

/** window.localStorage when it is usable (it throws in some sandboxed contexts). */
export function browserStorage(): KeyValueStorage | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    return window.localStorage;
  } catch {
    return null;
  }
}
