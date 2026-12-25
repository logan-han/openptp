// Pure functions over catalogue items: classification, filters, sorting, day groups and the
// bookkeeping after files leave the camera. No React, no store, no backend.

import { cameraDayKey, formatLongDate, parseCameraDate, plural } from "../../lib/format";
import type { CameraFile, PhotoItem, SortOrder, StorageSummary } from "../../lib/types";

export type KindFilter = "all" | "pair" | "jpeg" | "raw" | "video";
export type ItemClass = "pair" | "jpeg" | "raw" | "video" | "other";

export const KIND_FILTERS: readonly KindFilter[] = ["all", "pair", "jpeg", "raw", "video"];

export const KIND_FILTER_LABELS: Record<KindFilter, string> = {
  all: "All",
  pair: "RAW+JPEG",
  jpeg: "JPEG",
  raw: "RAW",
  video: "Video",
};

export function isRawFile(f: CameraFile): boolean {
  return f.format === "dng" || f.format === "raw";
}

export function classifyItem(item: PhotoItem): ItemClass {
  if (item.kind === "video") return "video";
  if (item.hasRaw && item.hasJpeg) return "pair";
  if (item.hasJpeg) return "jpeg";
  if (item.hasRaw) return "raw";
  return "other";
}

export function matchesKind(item: PhotoItem, filter: KindFilter): boolean {
  return filter === "all" || classifyItem(item) === filter;
}

/** Whether every file of the shot has been copied to this computer: a RAW without its JPEG hasn't. */
export function isCopied(item: PhotoItem, copied: ReadonlySet<number>): boolean {
  return copied.size > 0 && item.files.every((f) => copied.has(f.handle));
}

function primaryFile(item: PhotoItem): CameraFile | undefined {
  return item.files.find((f) => f.handle === item.primary) ?? item.files[0];
}

export function extensionOf(filename: string): string {
  const i = filename.lastIndexOf(".");
  return i > 0 ? filename.slice(i + 1).toUpperCase() : "";
}

/** Tile badge: "RAW+JPG" for pairs, otherwise the primary file's extension ("JPG", "DNG", "MOV"). */
export function itemBadge(item: PhotoItem): string {
  if (item.hasRaw && item.hasJpeg) return "RAW+JPG";
  const f = primaryFile(item);
  return f ? extensionOf(f.filename) || f.format.toUpperCase() : "";
}

/** Capture date, falling back to the primary file's modified date (as the Rust side does). */
export function itemDate(item: PhotoItem): string | null {
  return item.capturedAt ?? primaryFile(item)?.modifiedAt ?? null;
}

// ---------------------------------------------------------------------------------------------
// Sorting & grouping
// ---------------------------------------------------------------------------------------------

const collator = new Intl.Collator("en-AU", { numeric: true, sensitivity: "base" });

/** Wall-clock part only, so "+10:00" suffixes don't affect ordering. */
function dateSortKey(item: PhotoItem): string | null {
  const d = itemDate(item);
  return d ? d.slice(0, 19).replace(" ", "T") : null;
}

function compareNames(a: PhotoItem, b: PhotoItem): number {
  return (
    collator.compare(a.baseName, b.baseName) ||
    collator.compare(a.folder, b.folder) ||
    a.storageId - b.storageId ||
    a.primary - b.primary
  );
}

/**
 * Sort a copy of `items`. Date orders put undated items last. "name" sorts by storage (in
 * camera order), then folder, then name, so that folder groups are contiguous.
 */
export function sortItems(
  items: readonly PhotoItem[],
  order: SortOrder,
  storageOrder: ReadonlyMap<number, number> = new Map(),
): PhotoItem[] {
  const keyed = items.map((item) => ({ item, date: dateSortKey(item) }));
  if (order === "name") {
    const rank = (id: number) => storageOrder.get(id) ?? Number.MAX_SAFE_INTEGER;
    keyed.sort(
      (a, b) =>
        rank(a.item.storageId) - rank(b.item.storageId) ||
        a.item.storageId - b.item.storageId ||
        collator.compare(a.item.folder, b.item.folder) ||
        compareNames(a.item, b.item),
    );
  } else {
    const dir = order === "newestFirst" ? -1 : 1;
    keyed.sort((a, b) => {
      if (a.date === null || b.date === null) {
        if (a.date !== b.date) return a.date === null ? 1 : -1;
        return dir * compareNames(a.item, b.item);
      }
      if (a.date !== b.date) return a.date < b.date ? -dir : dir;
      return dir * compareNames(a.item, b.item);
    });
  }
  return keyed.map((k) => k.item);
}

export interface ItemGroup {
  key: string;
  /** "Wednesday 4 November 2026", "No date", or "Internal memory · DCIM/100MEDIA" */
  title: string;
  /** "34 photos", "33 photos, 1 video" */
  summary: string;
  /** Index of the group's first item in the sorted list. */
  start: number;
  count: number;
}

export interface ContentCounts {
  photos: number;
  videos: number;
  others: number;
}

export function countContent(items: Iterable<PhotoItem>): ContentCounts {
  const c: ContentCounts = { photos: 0, videos: 0, others: 0 };
  for (const item of items) {
    if (item.kind === "photo") c.photos += 1;
    else if (item.kind === "video") c.videos += 1;
    else c.others += 1;
  }
  return c;
}

/** "a", "a and b", "a, b and c" */
export function joinList(parts: readonly string[]): string {
  if (parts.length <= 1) return parts[0] ?? "";
  return `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
}

function contentParts(c: ContentCounts): string[] {
  const parts: string[] = [];
  if (c.photos) parts.push(plural(c.photos, "photo"));
  if (c.videos) parts.push(plural(c.videos, "video"));
  if (c.others) parts.push(plural(c.others, c.photos || c.videos ? "other file" : "file"));
  return parts;
}

/** "12 photos", "1 video", "11 photos and 1 video", "nothing". */
export function describeContent(c: ContentCounts): string {
  const parts = contentParts(c);
  return parts.length ? joinList(parts) : "nothing";
}

/** Group header summary: "34 photos", "33 photos, 1 video". */
export function groupSummary(c: ContentCounts): string {
  return contentParts(c).join(", ");
}

export function describeItems(items: Iterable<PhotoItem>): string {
  return describeContent(countContent(items));
}

/**
 * Split a sorted list into contiguous groups: by capture day for date orders, by storage and
 * folder for name order. `storageLabel` names a storage when several are in view.
 */
export function groupItems(
  sorted: readonly PhotoItem[],
  order: SortOrder,
  storageLabel?: (storageId: number) => string | null,
): ItemGroup[] {
  const groups: ItemGroup[] = [];
  let current: { key: string; title: string; start: number; counts: ContentCounts } | null = null;
  const close = (end: number) => {
    if (!current) return;
    groups.push({
      key: current.key,
      title: current.title,
      summary: groupSummary(current.counts),
      start: current.start,
      count: end - current.start,
    });
  };
  sorted.forEach((item, index) => {
    let key: string;
    let title: string;
    if (order === "name") {
      key = `f:${item.storageId}:${item.folder}`;
      const label = storageLabel?.(item.storageId);
      const folder = item.folder || "Top level";
      title = label ? `${label} · ${folder}` : folder;
    } else {
      const day = cameraDayKey(itemDate(item));
      const date = day ? parseCameraDate(day) : null;
      key = date ? `d:${day}` : "d:none";
      title = date ? formatLongDate(date) : "No date";
    }
    if (!current || current.key !== key) {
      close(index);
      current = { key, title, start: index, counts: { photos: 0, videos: 0, others: 0 } };
    }
    if (item.kind === "photo") current.counts.photos += 1;
    else if (item.kind === "video") current.counts.videos += 1;
    else current.counts.others += 1;
  });
  close(sorted.length);
  return groups;
}

// ---------------------------------------------------------------------------------------------
// Counts for the filter bar
// ---------------------------------------------------------------------------------------------

export type KindCounts = Record<KindFilter, number>;

/** What each kind chip would show. */
export function kindCounts(items: Iterable<PhotoItem>): KindCounts {
  const kinds: KindCounts = { all: 0, pair: 0, jpeg: 0, raw: 0, video: 0 };
  for (const item of items) {
    const cls = classifyItem(item);
    kinds.all += 1;
    if (cls !== "other") kinds[cls] += 1;
  }
  return kinds;
}

// ---------------------------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------------------------

/** Every file handle of `items`, primary first within each item, without duplicates. */
export function expandHandles(items: Iterable<PhotoItem>): number[] {
  const seen = new Set<number>();
  const out: number[] = [];
  for (const item of items) {
    for (const f of item.files) {
      if (!seen.has(f.handle)) {
        seen.add(f.handle);
        out.push(f.handle);
      }
    }
  }
  return out;
}

export function fileCount(items: Iterable<PhotoItem>): number {
  let n = 0;
  for (const item of items) n += item.files.length;
  return n;
}

export function totalBytes(items: Iterable<PhotoItem>): number {
  let n = 0;
  for (const item of items) n += item.totalSize;
  return n;
}

/** Primary file rule from the Rust catalogue: the JPEG if present, else the RAW, else the first. */
export function choosePrimary(files: readonly CameraFile[]): CameraFile {
  return files.find((f) => f.format === "jpeg") ?? files.find(isRawFile) ?? files[0];
}

export function itemId(storageId: number, primary: number): string {
  return `${storageId}:${primary}`;
}

/** The same shot made of fewer files (some were moved or deleted). */
export function rebuildItem(item: PhotoItem, files: readonly CameraFile[]): PhotoItem {
  const primary = choosePrimary(files);
  const ordered = [primary, ...files.filter((f) => f !== primary)];
  return {
    ...item,
    id: itemId(item.storageId, primary.handle),
    primary: primary.handle,
    files: ordered,
    totalSize: ordered.reduce((n, f) => n + f.size, 0),
    protected: ordered.some((f) => f.protected),
    hasRaw: ordered.some(isRawFile),
    hasJpeg: ordered.some((f) => f.format === "jpeg"),
  };
}

export interface RemovalResult {
  items: PhotoItem[];
  /** Items with no files left. */
  removed: PhotoItem[];
  /** Items that lost their primary file and so got a new id: old id -> new id. */
  renamed: Map<string, string>;
  /** Whether anything changed. */
  changed: boolean;
}

/** Drop `handles` from the catalogue: items whose files are all gone disappear, others shrink. */
export function removeHandles(items: readonly PhotoItem[], handles: Iterable<number>): RemovalResult {
  const gone = new Set(handles);
  const renamed = new Map<string, string>();
  const removed: PhotoItem[] = [];
  if (gone.size === 0) return { items: items as PhotoItem[], removed, renamed, changed: false };
  let changed = false;
  const next: PhotoItem[] = [];
  for (const item of items) {
    if (!item.files.some((f) => gone.has(f.handle))) {
      next.push(item);
      continue;
    }
    changed = true;
    const left = item.files.filter((f) => !gone.has(f.handle));
    if (left.length === 0) {
      removed.push(item);
      continue;
    }
    const rebuilt = rebuildItem(item, left);
    if (rebuilt.id !== item.id) renamed.set(item.id, rebuilt.id);
    next.push(rebuilt);
  }
  return { items: changed ? next : (items as PhotoItem[]), removed, renamed, changed };
}

/** Replace the items of `storageIds` with `incoming`, keeping other storages' items. */
export function mergeStorageItems(
  existing: readonly PhotoItem[],
  incoming: readonly PhotoItem[],
  storageIds: ReadonlySet<number>,
): PhotoItem[] {
  return [...existing.filter((i) => !storageIds.has(i.storageId)), ...incoming];
}

/**
 * Add shots that streamed in while the camera is being read. A shot already shown is replaced
 * by its new version, and a file that now belongs to an incoming shot leaves the shot it was
 * in, so no file is ever shown twice (pairing grouped it differently, say). The grid sorts
 * for itself, so new shots simply go at the end.
 */
export function mergeStreamedItems(existing: readonly PhotoItem[], incoming: readonly PhotoItem[]): PhotoItem[] {
  if (incoming.length === 0) return existing as PhotoItem[];
  // The latest version of each shot, in the order they came.
  const latest = new Map<string, PhotoItem>();
  for (const item of incoming) {
    latest.delete(item.id);
    latest.set(item.id, item);
  }
  const handles = new Set<number>();
  for (const item of latest.values()) for (const f of item.files) handles.add(f.handle);
  const kept = removeHandles(
    existing.filter((i) => !latest.has(i.id)),
    handles,
  ).items;
  return [...kept, ...latest.values()];
}

/** Camera storages in display order, as a rank map for sorting. */
export function storageRanks(storages: readonly StorageSummary[]): Map<number, number> {
  return new Map(storages.map((s, i) => [s.id, i]));
}
