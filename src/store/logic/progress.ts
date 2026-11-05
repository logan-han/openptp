// How far reading the camera has got, summed over the storages being read, and how it reads.

import { formatNumber, plural } from "../../lib/format";

/** The latest progress message of one storage. */
export interface StorageProgress {
  scanned: number;
  /** Objects the camera listed for the storage, once known. */
  total: number | null;
  currentFolder: string | null;
}

/** Progress of the catalogue load, over every storage being read. */
export interface LoadProgress {
  scanned: number;
  /** Objects listed on every storage being read; null until each of them is known. */
  total: number | null;
  currentFolder: string | null;
}

export const NO_PROGRESS: LoadProgress = { scanned: 0, total: null, currentFolder: null };

/** Sum the storages' progress. A storage whose total isn't known yet leaves the total unknown. */
export function summariseProgress(byStorage: Iterable<StorageProgress>): LoadProgress {
  let scanned = 0;
  let total = 0;
  let known = true;
  let any = false;
  let currentFolder: string | null = null;
  for (const p of byStorage) {
    any = true;
    scanned += p.total === null ? p.scanned : Math.min(p.scanned, p.total);
    if (p.total === null) known = false;
    else total += p.total;
    if (p.currentFolder) currentFolder = p.currentFolder;
  }
  return { scanned, total: any && known ? total : null, currentFolder };
}

/** "Reading camera… 400 of 1,354", or "Reading camera… 400 items" before the total is known. */
export function readingText(p: LoadProgress | null): string {
  if (p && p.total !== null && p.total > 0) {
    return `Reading camera… ${formatNumber(Math.min(p.scanned, p.total))} of ${formatNumber(p.total)}`;
  }
  if (p && p.scanned > 0) return `Reading camera… ${plural(p.scanned, "item")}`;
  return "Reading camera…";
}

/** How much of the camera has been read, 0 to 1, or null when the total isn't known. */
export function readFraction(p: LoadProgress | null): number | null {
  if (!p || p.total === null || p.total <= 0) return null;
  return Math.min(1, Math.max(0, p.scanned / p.total));
}
