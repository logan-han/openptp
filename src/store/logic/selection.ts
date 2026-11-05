// Selection rules for the grid, as pure functions over the current visible order.

export interface SelectionState {
  selected: ReadonlySet<string>;
  /** Where Shift+click / Shift+arrow ranges start. */
  anchorId: string | null;
  /** The keyboard focus (roving tab stop). */
  focusId: string | null;
  /**
   * The selection is only the photo a plain click or an arrow key moved to, as in Finder,
   * rather than photos chosen one by one. The viewer starts without it, so selecting photos
   * there never takes along the one that was clicked to open it.
   */
  followsFocus?: boolean;
}

export const EMPTY_SELECTION: SelectionState = { selected: new Set(), anchorId: null, focusId: null };

export interface ClickModifiers {
  /** Cmd (macOS) or Ctrl (Linux). */
  toggle: boolean;
  /** Shift. */
  range: boolean;
}

/** Ids from `fromId` to `toId` inclusive, in list order (either direction). */
export function rangeIds(
  order: readonly string[],
  indexById: ReadonlyMap<string, number>,
  fromId: string,
  toId: string,
): string[] {
  const a = indexById.get(fromId);
  const b = indexById.get(toId);
  if (a === undefined || b === undefined) return b === undefined ? [] : [toId];
  const [lo, hi] = a <= b ? [a, b] : [b, a];
  return order.slice(lo, hi + 1);
}

/**
 * Click: select only this item. Cmd/Ctrl+click: toggle it. Shift+click: select the range
 * from the anchor to this item (replacing the selection). Cmd/Ctrl+Shift+click: add that range.
 */
export function applyClick(
  state: SelectionState,
  id: string,
  mods: ClickModifiers,
  order: readonly string[],
  indexById: ReadonlyMap<string, number>,
): SelectionState {
  if (!indexById.has(id)) return state;
  if (mods.range) {
    const anchor = state.anchorId && indexById.has(state.anchorId) ? state.anchorId : null;
    if (anchor) {
      const range = rangeIds(order, indexById, anchor, id);
      const selected = mods.toggle ? new Set([...state.selected, ...range]) : new Set(range);
      return { selected, anchorId: anchor, focusId: id };
    }
  }
  if (mods.toggle) {
    const selected = new Set(state.selected);
    if (selected.has(id)) selected.delete(id);
    else selected.add(id);
    return { selected, anchorId: id, focusId: id };
  }
  return { selected: new Set([id]), anchorId: id, focusId: id, followsFocus: true };
}

/** Toggle one item (the tile checkbox), leaving the rest of the selection alone. */
export function toggleOne(state: SelectionState, id: string): SelectionState {
  return applyClick(state, id, { toggle: true, range: false }, [id], new Map([[id, 0]]));
}

/**
 * Keyboard move to `targetId`. Without `extend` the selection follows the focus (like
 * Finder); with `extend` it becomes the range from the anchor to the target.
 */
export function moveTo(
  state: SelectionState,
  targetId: string,
  extend: boolean,
  order: readonly string[],
  indexById: ReadonlyMap<string, number>,
): SelectionState {
  if (!indexById.has(targetId)) return state;
  if (extend) {
    const anchor =
      state.anchorId && indexById.has(state.anchorId)
        ? state.anchorId
        : state.focusId && indexById.has(state.focusId)
          ? state.focusId
          : targetId;
    return { selected: new Set(rangeIds(order, indexById, anchor, targetId)), anchorId: anchor, focusId: targetId };
  }
  return { selected: new Set([targetId]), anchorId: targetId, focusId: targetId, followsFocus: true };
}

export function selectAll(state: SelectionState, order: readonly string[]): SelectionState {
  if (order.length === 0) return state;
  const focusId = state.focusId && order.includes(state.focusId) ? state.focusId : order[0];
  return { selected: new Set(order), anchorId: state.anchorId ?? order[0], focusId };
}

export function clearSelection(state: SelectionState): SelectionState {
  if (state.selected.size === 0) return state;
  return { selected: new Set(), anchorId: state.anchorId, focusId: state.focusId };
}

/** Add or remove a block of ids (select-all-for-the-day). */
export function setMany(state: SelectionState, ids: readonly string[], on: boolean): SelectionState {
  const selected = new Set(state.selected);
  for (const id of ids) {
    if (on) selected.add(id);
    else selected.delete(id);
  }
  const first = ids[0] ?? null;
  return { selected, anchorId: on && first ? first : state.anchorId, focusId: state.focusId ?? first };
}

/**
 * Keep only ids that still exist, following renames (an item whose primary file left gets a
 * new id). Returns the same object when nothing changed.
 */
export function pruneSelection(
  state: SelectionState,
  exists: (id: string) => boolean,
  renamed: ReadonlyMap<string, string> = new Map(),
): SelectionState {
  const follow = (id: string | null) => {
    if (id === null) return null;
    const next = renamed.get(id) ?? id;
    return exists(next) ? next : null;
  };
  let changed = false;
  const selected = new Set<string>();
  for (const id of state.selected) {
    const next = follow(id);
    if (next !== id) changed = true;
    if (next !== null) selected.add(next);
  }
  const anchorId = follow(state.anchorId);
  const focusId = follow(state.focusId);
  if (!changed && anchorId === state.anchorId && focusId === state.focusId) return state;
  // The photo the focus moved to is still the only one when its id changed.
  return state.followsFocus && selected.size === 1 ? { selected, anchorId, focusId, followsFocus: true } : { selected, anchorId, focusId };
}
