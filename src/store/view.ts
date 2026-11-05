// Derived catalogue data (filtered, sorted and grouped items, counts), memoised on its inputs
// so React selectors get stable references.

import type { PhotoItem, StorageSummary } from "../lib/types";
import { groupItems, kindCounts, matchesKind, sortItems, storageRanks, type ItemGroup, type KindCounts } from "./logic/items";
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
}

const EMPTY_VIEW: CatalogView = {
  byId: new Map(),
  scoped: [],
  visible: [],
  order: [],
  indexById: new Map(),
  groups: [],
  kindCounts: { all: 0, pair: 0, jpeg: 0, raw: 0, video: 0 },
};

interface Inputs {
  items: AppState["catalog"]["items"];
  scope: AppState["storageScope"];
  kind: AppState["kindFilter"];
  sort: AppState["settings"]["sortOrder"];
  camera: AppState["camera"];
}

let lastInputs: Inputs | null = null;
let lastView: CatalogView = EMPTY_VIEW;

function sameInputs(a: Inputs, b: Inputs): boolean {
  return a.items === b.items && a.scope === b.scope && a.kind === b.kind && a.sort === b.sort && a.camera === b.camera;
}

/** Storages that "All" covers: the media ones. */
export function mediaStorageIds(storages: readonly StorageSummary[]): Set<number> {
  return new Set(storages.filter((s) => s.isMedia).map((s) => s.id));
}

export function computeView(inputs: Inputs): CatalogView {
  const { items, scope, kind, sort, camera } = inputs;
  if (!camera) return EMPTY_VIEW;
  const storages = camera.storages;
  const media = mediaStorageIds(storages);

  const byId = new Map<string, PhotoItem>();
  for (const item of items) byId.set(item.id, item);

  const scoped = items.filter((i) => (scope === "all" ? media.has(i.storageId) || media.size === 0 : i.storageId === scope));
  const filtered = scoped.filter((i) => matchesKind(i, kind));
  const visible = sortItems(filtered, sort, storageRanks(storages));
  const order = visible.map((i) => i.id);
  const indexById = new Map(order.map((id, i) => [id, i]));
  const scopedStorages = new Set(scoped.map((i) => i.storageId));
  const labelFor = (id: number) =>
    scopedStorages.size > 1 ? (storages.find((s) => s.id === id)?.label ?? `Storage ${id}`) : null;
  const groups = groupItems(visible, sort, labelFor);
  return { byId, scoped, visible, order, indexById, groups, kindCounts: kindCounts(scoped) };
}

/** Memoised view of the current state (one cache: the app has one store). */
export function selectView(state: AppState): CatalogView {
  const inputs: Inputs = {
    items: state.catalog.items,
    scope: state.storageScope,
    kind: state.kindFilter,
    sort: state.settings.sortOrder,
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
