// Grid rows (group headers + rows of tiles) and keyboard navigation over them.

import type { ItemGroup } from "./items";

export type GridRow =
  | { type: "header"; key: string; groupIndex: number }
  | {
      type: "tiles";
      key: string;
      groupIndex: number;
      /** [start, end) indices into the sorted visible list. */
      start: number;
      end: number;
    };

export function buildRows(groups: readonly ItemGroup[], columns: number): GridRow[] {
  const cols = Math.max(1, Math.floor(columns));
  const rows: GridRow[] = [];
  groups.forEach((g, groupIndex) => {
    rows.push({ type: "header", key: `h:${g.key}`, groupIndex });
    for (let start = g.start, r = 0; start < g.start + g.count; start += cols, r += 1) {
      rows.push({
        type: "tiles",
        key: `t:${g.key}:${r}`,
        groupIndex,
        start,
        end: Math.min(start + cols, g.start + g.count),
      });
    }
  });
  return rows;
}

/** Index in `rows` of the tile row holding item `index`, or -1. Binary search. */
export function rowOfItem(rows: readonly GridRow[], index: number): number {
  let lo = 0;
  let hi = rows.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const row = rows[mid];
    if (row.type === "header") {
      // Headers sit before their group's first tile row; look at the neighbour to decide.
      const next = rows[mid + 1];
      if (next && next.type === "tiles" && index >= next.start) lo = mid + 1;
      else hi = mid - 1;
      continue;
    }
    if (index < row.start) hi = mid - 1;
    else if (index >= row.end) lo = mid + 1;
    else return mid;
  }
  return -1;
}

export type NavDirection = "left" | "right" | "up" | "down" | "home" | "end" | "pageUp" | "pageDown";

function tileRowNear(rows: readonly GridRow[], from: number, step: 1 | -1, count: number): number {
  let found = from;
  let remaining = count;
  for (let i = from + step; i >= 0 && i < rows.length && remaining > 0; i += step) {
    if (rows[i].type === "tiles") {
      found = i;
      remaining -= 1;
    }
  }
  return found;
}

/**
 * Item index after a keyboard move from `index` among `total` items. Up/Down keep the
 * column (clamped to shorter rows) and cross group boundaries; page moves jump `pageRows`
 * tile rows. With nothing focused (`index` < 0) every key lands on the first item.
 */
export function navigate(
  rows: readonly GridRow[],
  total: number,
  index: number,
  direction: NavDirection,
  pageRows = 5,
): number {
  if (total <= 0) return -1;
  if (index < 0 || index >= total) return direction === "end" ? total - 1 : 0;
  switch (direction) {
    case "left":
      return Math.max(0, index - 1);
    case "right":
      return Math.min(total - 1, index + 1);
    case "home":
      return 0;
    case "end":
      return total - 1;
    default:
      break;
  }
  const r = rowOfItem(rows, index);
  if (r < 0) return index;
  const row = rows[r];
  if (row.type !== "tiles") return index;
  const column = index - row.start;
  const step = direction === "up" || direction === "pageUp" ? -1 : 1;
  const count = direction === "pageUp" || direction === "pageDown" ? Math.max(1, pageRows) : 1;
  const target = tileRowNear(rows, r, step, count);
  if (target === r) {
    // Already on the first/last row: page keys go to the very first/last item.
    if (direction === "pageUp") return 0;
    if (direction === "pageDown") return total - 1;
    return index;
  }
  const t = rows[target];
  if (t.type !== "tiles") return index;
  return Math.min(t.start + column, t.end - 1);
}
