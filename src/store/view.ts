// Derived catalogue data (filtered, sorted and grouped items, counts), memoised on its inputs
// so React selectors get stable references.

import type { PhotoItem, StorageSummary } from "../lib/types";
import { groupItems, isCopied, kindCounts, matchesKind, sortItems, storageRanks, type ItemGroup, type KindCounts } from "./logic/items";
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
  /** What each kind would show, with the New filter as it is. */
  kindCounts: KindCounts;
  /** What the New filter would show of the chosen kind. */
  newCount: number;
}

const EMPTY_VIEW: CatalogView = {
  byId: new Map(),
  scoped: [],
  visible: [],
  order: [],
  indexById: new Map(),
  groups: [],
  kindCounts: { all: 0, pair: 0, jpeg: 0, raw: 0, video: 0 },
  newCount: 0,
};

interface Inputs {
  items: AppState["catalog"]["items"];
  copied: AppState["catalog"]["copied"];
  stillNew: AppState["catalog"]["stillNew"];
  scope: AppState["storageScope"];
  kind: AppState["kindFilter"];
  newOnly: AppState["newOnly"];
  sort: AppState["settings"]["sortOrder"];
  camera: AppState["camera"];
}

let lastInputs: Inputs | null = null;
let lastView: CatalogView = EMPTY_VIEW;

function sameInputs(a: Inputs, b: Inputs): boolean {
  return (Object.keys(a) as (keyof Inputs)[]).every((key) => a[key] === b[key]);
}

/** Storages that "All" covers: the media ones. */
export function mediaStorageIds(storages: readonly StorageSummary[]): Set<number> {
  return new Set(storages.filter((s) => s.isMedia).map((s) => s.id));
}

export function computeView(inputs: Inputs): CatalogView {
  const { items, copied, stillNew, scope, kind, newOnly, sort, camera } = inputs;
  if (!camera) return EMPTY_VIEW;
  const storages = camera.storages;
  const media = mediaStorageIds(storages);

  const byId = new Map<string, PhotoItem>();
  for (const item of items) byId.set(item.id, item);

  const scoped = items.filter((i) => (scope === "all" ? media.has(i.storageId) || media.size === 0 : i.storageId === scope));
  const isNew = (i: PhotoItem) => !isCopied(i, copied) || i.files.some((f) => stillNew.has(f.handle));
  const fresh = scoped.filter(isNew);
  const freshOfKind = fresh.filter((i) => matchesKind(i, kind));
  const filtered = newOnly ? freshOfKind : scoped.filter((i) => matchesKind(i, kind));
  const visible = sortItems(filtered, sort, storageRanks(storages));
  const order = visible.map((i) => i.id);
  const indexById = new Map(order.map((id, i) => [id, i]));
  const scopedStorages = new Set(scoped.map((i) => i.storageId));
  const labelFor = (id: number) =>
    scopedStorages.size > 1 ? (storages.find((s) => s.id === id)?.label ?? `Storage ${id}`) : null;
  const groups = groupItems(visible, sort, labelFor);
  return {
    byId,
    scoped,
    visible,
    order,
    indexById,
    groups,
    kindCounts: kindCounts(newOnly ? fresh : scoped),
    newCount: freshOfKind.length,
  };
}

/** Memoised view of the current state (one cache: the app has one store). */
export function selectView(state: AppState): CatalogView {
  const inputs: Inputs = {
    items: state.catalog.items,
    copied: state.catalog.copied,
    stillNew: state.catalog.stillNew,
    scope: state.storageScope,
    kind: state.kindFilter,
    newOnly: state.newOnly,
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
