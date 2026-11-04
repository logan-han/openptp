import { mockBackend } from "./backend/mock";
import { tauriBackend } from "./backend/tauri";
import type { Backend } from "./backend/types";

export type { Backend, Unlisten } from "./backend/types";

/** True inside the Tauri webview. */
export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** The backend the app uses: real Rust commands in Tauri, the in-browser fake elsewhere. */
export const api: Backend = isTauri() ? tauriBackend : mockBackend;
