// Culling marks. Item ids ("<storage>:<handle>") are only stable for one session, so a mark
// belongs to the files of a shot and is keyed by what identifies each file across sessions:
// the camera, storage, folder, file name, capture time and size. Marks survive refreshes,
// reconnects and restarts, but not a reused card: a new photo that gets an old name (numbering
// reset after a format in the camera, or a second card) was taken at another time or has
// another size, so it starts unmarked. An item shows a mark only when all its files carry it.

import type { CameraFile, CameraSummary, Mark, PhotoItem } from "../../lib/types";

export const MARKS_STORAGE_KEY = "openptp.marks.v2";
/**
 * Where earlier versions kept marks, keyed by name alone. Those can't tell a reused name from
 * the photo that was marked, so they are dropped rather than carried over.
 */
export const LEGACY_MARKS_STORAGE_KEYS: readonly string[] = ["openptp.marks.v1"];

export type MarkMap = Record<string, Mark>;

/** What identifies a file across sessions (its handle doesn't). */
export type FileIdentity = Pick<CameraFile, "storageId" | "folder" | "filename" | "capturedAt" | "modifiedAt" | "size">;

/** Which camera marks belong to: its serial, else its USB identity. */
export function markScope(camera: Pick<CameraSummary, "id" | "serial" | "vendorId" | "productId" | "isDemo">): string {
  if (camera.isDemo) return "demo";
  if (camera.serial) return `sn:${camera.serial}`;
  return `usb:${camera.vendorId.toString(16)}:${camera.productId.toString(16)}:${camera.id}`;
}

/** The mark key of one file: a JSON array, so no name can run into the next part. */
export function fileMarkKey(scope: string, file: FileIdentity): string {
  return JSON.stringify([scope, file.storageId, file.folder, file.filename, file.capturedAt ?? file.modifiedAt ?? null, file.size]);
}

/** The mark keys of every file of an item. */
export function itemMarkKeys(scope: string, item: Pick<PhotoItem, "files">): string[] {
  return item.files.map((f) => fileMarkKey(scope, f));
}

/** The mark that every key carries; none when a key is unmarked or the marks differ. */
export function markOfKeys(marks: MarkMap, keys: readonly string[]): Mark | undefined {
  let mark: Mark | undefined;
  for (const key of keys) {
    const m = marks[key];
    if (m === undefined || (mark !== undefined && m !== mark)) return undefined;
    mark = m;
  }
  return mark;
}

/** The camera and storage a mark key belongs to, or null when it isn't a mark key. */
function keyOwner(key: string): { scope: string; storageId: number } | null {
  try {
    const parts: unknown = JSON.parse(key);
    if (
      Array.isArray(parts) &&
      parts.length === 6 &&
      typeof parts[0] === "string" &&
      typeof parts[1] === "number" &&
      typeof parts[2] === "string" &&
      typeof parts[3] === "string" &&
      (typeof parts[4] === "string" || parts[4] === null) &&
      typeof parts[5] === "number"
    ) {
      return { scope: parts[0], storageId: parts[1] };
    }
  } catch {
    // Not JSON: not a key of this format.
  }
  return null;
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

/** Remove the marks of files that left the camera. */
export function forgetMarks(marks: MarkMap, keys: Iterable<string>): MarkMap {
  return applyMark(marks, keys, null);
}

/**
 * After a complete listing of `storageIds` for `scope`, drop marks of files that aren't on
 * the camera any more (including files whose name came back on a different photo). Marks of
 * other cameras and storages are untouched.
 */
export function pruneMarks(
  marks: MarkMap,
  scope: string,
  storageIds: ReadonlySet<number>,
  presentKeys: ReadonlySet<string>,
): MarkMap {
  let next: MarkMap | null = null;
  for (const key of Object.keys(marks)) {
    if (presentKeys.has(key)) continue;
    const owner = keyOwner(key);
    if (owner && (owner.scope !== scope || !storageIds.has(owner.storageId))) continue;
    next ??= { ...marks };
    delete next[key];
  }
  return next ?? marks;
}

export interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem?(key: string): void;
}

/** The saved marks. Marks saved by earlier versions are removed from `storage`, never loaded. */
export function loadMarks(storage: KeyValueStorage | null): MarkMap {
  if (!storage) return {};
  for (const legacy of LEGACY_MARKS_STORAGE_KEYS) {
    try {
      storage.removeItem?.(legacy);
    } catch {
      // Storage disabled: there's nothing to clean up then either.
    }
  }
  try {
    const raw = storage.getItem(MARKS_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: MarkMap = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if ((value === "pick" || value === "reject") && keyOwner(key)) out[key] = value;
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
