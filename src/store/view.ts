// Derived catalogue data (filtered, sorted and grouped items, counts, marks by item id),
// memoised on its inputs so React selectors get stable references.

import type { Mark, PhotoItem, StorageSummary } from "../lib/types";
import {
  facetCounts,
  groupItems,
  matchesKind,
  matchesMark,
  sortItems,
  storageRanks,
  type ItemGroup,
  type KindCounts,
  type MarkCounts,
} from "./logic/items";
import { itemMarkKeys, markOfKeys, markScope } from "./logic/marks";
import type { AppState } from "./types";

export interface CatalogView {
  /** Every loaded item by id (all storages). */
  byId: ReadonlyMap<string, PhotoItem>;
  /** Items in the selected storage scope, before filters. */
  scoped: readonly PhotoItem[];
  /** Filtered and sorted: what the grid shows, in order. Treat as read-only. */
  visible: PhotoItem[];
  order: readonly string[];
  indexById: ReadonlyMap<string, number>;
  groups: readonly ItemGroup[];
  kindCounts: KindCounts;
  markCounts: MarkCounts;
  /** Marks of scoped items, by item id (what PreviewModal and tiles want). Treat as read-only. */
  marksById: Record<string, Mark>;
  /** Mark keys of the files of loaded items, by item id. */
  keysById: ReadonlyMap<string, readonly string[]>;
}

const EMPTY_VIEW: CatalogView = {
  byId: new Map(),
  scoped: [],
  visible: [],
  order: [],
  indexById: new Map(),
  groups: [],
  kindCounts: { all: 0, pair: 0, jpeg: 0, raw: 0, video: 0 },
  markCounts: { all: 0, pick: 0, reject: 0, unmarked: 0 },
  marksById: {},
  keysById: new Map(),
};

interface Inputs {
  items: AppState["catalog"]["items"];
  scope: AppState["storageScope"];
  kind: AppState["kindFilter"];
  mark: AppState["markFilter"];
  sort: AppState["settings"]["sortOrder"];
  marks: AppState["marks"];
  camera: AppState["camera"];
}

let lastInputs: Inputs | null = null;
let lastView: CatalogView = EMPTY_VIEW;

function sameInputs(a: Inputs, b: Inputs): boolean {
  return (
    a.items === b.items &&
    a.scope === b.scope &&
    a.kind === b.kind &&
    a.mark === b.mark &&
    a.sort === b.sort &&
    a.marks === b.marks &&
    a.camera === b.camera
  );
}

/** Storages that "All" covers: the media ones. */
export function mediaStorageIds(storages: readonly StorageSummary[]): Set<number> {
  return new Set(storages.filter((s) => s.isMedia).map((s) => s.id));
}

/** Mark keys per item object: items are immutable, so keys are worked out once per camera. */
const keyCache = new WeakMap<PhotoItem, { scope: string; keys: readonly string[] }>();

function keysOf(scope: string, item: PhotoItem): readonly string[] {
  const hit = keyCache.get(item);
  if (hit && hit.scope === scope) return hit.keys;
  const keys = itemMarkKeys(scope, item);
  keyCache.set(item, { scope, keys });
  return keys;
}

export function computeView(inputs: Inputs): CatalogView {
  const { items, scope, kind, mark, sort, marks, camera } = inputs;
  if (!camera) return EMPTY_VIEW;
  const storages = camera.storages;
  const markScopeKey = markScope(camera.summary);
  const media = mediaStorageIds(storages);

  const byId = new Map<string, PhotoItem>();
  const keysById = new Map<string, readonly string[]>();
  for (const item of items) {
    byId.set(item.id, item);
    keysById.set(item.id, keysOf(markScopeKey, item));
  }
  const markOf = (item: PhotoItem) => markOfKeys(marks, keysById.get(item.id)!);

  const scoped = items.filter((i) => (scope === "all" ? media.has(i.storageId) || media.size === 0 : i.storageId === scope));
  const marksById: Record<string, Mark> = {};
  for (const item of scoped) {
    const m = markOf(item);
    if (m) marksById[item.id] = m;
  }
  const filtered = scoped.filter((i) => matchesKind(i, kind) && matchesMark(marksById[i.id], mark));
  const visible = sortItems(filtered, sort, storageRanks(storages));
  const order = visible.map((i) => i.id);
  const indexById = new Map(order.map((id, i) => [id, i]));
  const scopedStorages = new Set(scoped.map((i) => i.storageId));
  const labelFor = (id: number) =>
    scopedStorages.size > 1 ? (storages.find((s) => s.id === id)?.label ?? `Storage ${id}`) : null;
  const groups = groupItems(visible, sort, labelFor);
  const { kinds, marks: markCounts } = facetCounts(scoped, (i) => marksById[i.id], kind, mark);
  return { byId, scoped, visible, order, indexById, groups, kindCounts: kinds, markCounts, marksById, keysById };
}

/** Memoised view of the current state (one cache: the app has one store). */
export function selectView(state: AppState): CatalogView {
  const inputs: Inputs = {
    items: state.catalog.items,
    scope: state.storageScope,
    kind: state.kindFilter,
    mark: state.markFilter,
    sort: state.settings.sortOrder,
    marks: state.marks,
    camera: state.camera,
  };
  if (lastInputs && sameInputs(lastInputs, inputs)) return lastView;
  lastInputs = inputs;
  lastView = computeView(inputs);
  return lastView;
}

/** Visible items that are selected, in grid order. */
export function selectedVisible(state: AppState, view: CatalogView = selectView(state)): PhotoItem[] {
  const sel = state.selection.selected;
  if (sel.size === 0) return [];
  return view.visible.filter((i) => sel.has(i.id));
}
