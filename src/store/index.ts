import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";

import { api } from "../lib/api";
import { createAppStore } from "./appStore";
import type { AppState } from "./types";
import { selectView, type CatalogView } from "./view";

export { createAppStore, isTransferRunning, isUpdating, updateBlocker } from "./appStore";
export type * from "./types";
export { selectView, selectedVisible, type CatalogView } from "./view";

/** The app's one store, talking to the real or the in-browser backend. */
export const appStore = createAppStore(api);

// The store and the backend are singletons with live state (camera session, running jobs):
// hot-swapping them would leave the UI talking to a fresh, uninitialised copy. Reload instead.
if (import.meta.hot) import.meta.hot.accept(() => window.location.reload());

/** Stable action functions (never change, safe to call from anywhere). */
export const actions = appStore.getState().actions;

export function useApp<T>(selector: (state: AppState) => T): T {
  return useStore(appStore, selector);
}

/** Select several fields at once without re-rendering when none of them changed. */
export function useAppShallow<T extends object>(selector: (state: AppState) => T): T {
  return useStore(appStore, useShallow(selector));
}

export function useView(): CatalogView {
  return useStore(appStore, selectView);
}
