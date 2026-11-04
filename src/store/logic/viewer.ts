// Where the viewer should be when the list it browses changes under it.

export interface ViewerPosition {
  itemId: string;
  /** Last known index, used when the item itself has gone. */
  index: number;
}

/**
 * Index to show: the item's current position if it's still listed; otherwise the same
 * position, which now holds the next photo (or the last one when the end was removed);
 * -1 when the viewer is closed or nothing is left.
 */
export function resolveViewerIndex(
  viewer: ViewerPosition | null,
  order: readonly string[],
  indexById: ReadonlyMap<string, number>,
): number {
  if (viewer === null || order.length === 0) return -1;
  const known = indexById.get(viewer.itemId);
  if (known !== undefined) return known;
  return Math.min(Math.max(0, viewer.index), order.length - 1);
}
