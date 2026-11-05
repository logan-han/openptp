// The few small values the UI keeps in the webview's localStorage, when it may use it.

export interface KeyValueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem?(key: string): void;
}

/**
 * Keys earlier versions wrote that nothing reads any more: the pick and reject marks, which
 * the selection replaced. The store removes them when it starts.
 */
export const RETIRED_STORAGE_KEYS: readonly string[] = ["openptp.marks.v1", "openptp.marks.v2"];

/** Remove what earlier versions left in `storage` and this one never reads. */
export function forgetRetiredKeys(storage: KeyValueStorage | null): void {
  if (!storage) return;
  for (const key of RETIRED_STORAGE_KEYS) {
    try {
      storage.removeItem?.(key);
    } catch {
      // Storage disabled: there's nothing to clean up then either.
    }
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
