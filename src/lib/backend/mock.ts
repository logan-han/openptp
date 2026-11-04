import type { Backend } from "./types";

/**
 * In-browser fake backend (owned by the frontend-shell agent). Simulates a GR IV with two
 * storages, ~150 items (RAW+JPEG pairs, a portrait, a protected file, a video), realistic
 * latency, transfer progress and failures. Behaviour switches via URL query parameters for
 * Playwright, e.g. `?mock=exclusive` (first connect fails with exclusiveAccess),
 * `?mock=permission`, `?mock=empty`, `?mock=nodelete`, `?mock=nocamera`.
 */
export const mockBackend: Backend = undefined as unknown as Backend;
