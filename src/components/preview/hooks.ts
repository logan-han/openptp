/** Small hooks shared by the viewer and the crop editor. */
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import { api } from "../../lib/api";
import type { ApiError, FileFormat, ItemMetadata } from "../../lib/types";
import type { Size } from "./cropMath";
import { asApiError } from "./format";

// ---------------------------------------------------------------------------------------------
// Element size
// ---------------------------------------------------------------------------------------------

/**
 * Track an element's size. Returns a callback ref and the latest size (0 x 0 until measured).
 * Uses ResizeObserver, falling back to window resizes where it doesn't exist.
 */
export function useElementSize<T extends HTMLElement>(): [(el: T | null) => void, Size] {
  const [element, setElement] = useState<T | null>(null);
  const [size, setSize] = useState<Size>({ width: 0, height: 0 });

  useLayoutEffect(() => {
    if (!element) return;
    const update = (width: number, height: number) =>
      setSize((prev) => (prev.width === width && prev.height === height ? prev : { width, height }));
    const measure = () => {
      const rect = element.getBoundingClientRect();
      update(rect.width, rect.height);
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (entry) update(entry.contentRect.width, entry.contentRect.height);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);

  return [setElement, size];
}

// ---------------------------------------------------------------------------------------------
// Item metadata
// ---------------------------------------------------------------------------------------------

export type MetadataStatus = "idle" | "loading" | "ready" | "error";

export interface MetadataState {
  status: MetadataStatus;
  data: ItemMetadata | null;
  error: ApiError | null;
  retry(): void;
}

/** Metadata already fetched this session, so flicking back and forth costs nothing. */
const metadataCache = new Map<string, ItemMetadata>();
const MAX_CACHED_METADATA = 200;

function rememberMetadata(key: string, value: ItemMetadata): void {
  metadataCache.delete(key);
  metadataCache.set(key, value);
  while (metadataCache.size > MAX_CACHED_METADATA) {
    const oldest = metadataCache.keys().next().value;
    if (oldest === undefined) break;
    metadataCache.delete(oldest);
  }
}

/** Forget cached metadata (tests, or a new connection). */
export function clearMetadataCache(): void {
  metadataCache.clear();
}

/** Wait this long before asking the camera, so items flicked past are never requested. */
const METADATA_SETTLE_MS = 120;

/** Formats the backend reads EXIF or a picture size from: the head of the file, or the cached original. */
const READ_FROM_THE_FILE: ReadonlySet<FileFormat> = new Set<FileFormat>(["jpeg", "dng", "raw", "tiff", "png"]);

/**
 * True for an answer that has neither EXIF nor a crop source size for a format that has them.
 * That can just mean the backend couldn't read the file yet (a camera without partial reads,
 * with the original still downloading for the preview), so such an answer isn't kept.
 */
export function isPartialMetadata(data: ItemMetadata): boolean {
  return (
    READ_FROM_THE_FILE.has(data.file.format) &&
    data.exif === null &&
    data.cropSourceWidth === null &&
    data.cropSourceHeight === null
  );
}

/**
 * `api.itemMetadata(handle)`, cached per session and handle. Nothing is fetched while
 * `enabled` is false. A partial answer ({@link isPartialMetadata}) is shown but not cached, and
 * is asked for again when `previewLoaded` turns true: the backend has the original by then.
 */
export function useItemMetadata(session: number, handle: number, enabled: boolean, previewLoaded = false): MetadataState {
  const key = `${session}:${handle}`;
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{ key: string; data: ItemMetadata | null; error: ApiError | null } | null>(null);

  const cached = metadataCache.get(key) ?? null;

  useEffect(() => {
    if (!enabled || metadataCache.has(key)) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      if (metadataCache.has(key)) return;
      api.itemMetadata(handle).then(
        (data) => {
          if (!isPartialMetadata(data)) rememberMetadata(key, data);
          if (!cancelled) setResult({ key, data, error: null });
        },
        (err: unknown) => {
          if (!cancelled) {
            setResult({ key, data: null, error: asApiError(err, "Couldn't read the details of this photo.") });
          }
        },
      );
    }, METADATA_SETTLE_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [key, handle, enabled, attempt, previewLoaded]);

  const retry = useCallback(() => {
    setResult(null);
    setAttempt((n) => n + 1);
  }, []);

  if (cached) return { status: "ready", data: cached, error: null, retry };
  if (!enabled) return { status: "idle", data: null, error: null, retry };
  if (result && result.key === key) {
    if (result.data) return { status: "ready", data: result.data, error: null, retry };
    if (result.error) return { status: "error", data: null, error: result.error, retry };
  }
  return { status: "loading", data: null, error: null, retry };
}

// ---------------------------------------------------------------------------------------------
// Small state helpers
// ---------------------------------------------------------------------------------------------

function readFlag(key: string, fallback: boolean): boolean {
  try {
    const value = window.localStorage.getItem(key);
    return value === null ? fallback : value === "1";
  } catch {
    return fallback;
  }
}

/** A boolean remembered in localStorage (ignored when storage isn't available). */
export function usePersistentFlag(key: string, fallback: boolean): [boolean, (value: boolean) => void] {
  const [value, setValue] = useState(() => readFlag(key, fallback));
  const set = useCallback(
    (next: boolean) => {
      setValue(next);
      try {
        window.localStorage.setItem(key, next ? "1" : "0");
      } catch {
        // Private mode or storage disabled: the choice lasts for this session only.
      }
    },
    [key],
  );
  return [value, set];
}

/** True once `active` has stayed true for `delayMs` (spinners that don't flash). */
export function useDelayedFlag(active: boolean, delayMs: number): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!active) {
      setShown(false);
      return;
    }
    const timer = window.setTimeout(() => setShown(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [active, delayMs]);
  return active && shown;
}

/**
 * Run `callback` at most once per animation frame with the latest arguments. `flush` runs a
 * pending call immediately (for pointerup), `cancel` drops it.
 */
export function useFrameCallback<A extends unknown[]>(callback: (...args: A) => void) {
  const callbackRef = useLatest(callback);
  const frame = useRef(0);
  const pending = useRef<A | null>(null);

  const run = useCallback(() => {
    frame.current = 0;
    const args = pending.current;
    pending.current = null;
    if (args) callbackRef.current(...args);
  }, [callbackRef]);

  const schedule = useCallback(
    (...args: A) => {
      pending.current = args;
      if (frame.current === 0) frame.current = window.requestAnimationFrame(run);
    },
    [run],
  );

  const flush = useCallback(() => {
    if (frame.current !== 0) window.cancelAnimationFrame(frame.current);
    run();
  }, [run]);

  const cancel = useCallback(() => {
    if (frame.current !== 0) window.cancelAnimationFrame(frame.current);
    frame.current = 0;
    pending.current = null;
  }, []);

  useEffect(() => cancel, [cancel]);

  return { schedule, flush, cancel };
}

/** A function with a stable identity that always calls the latest `fn` (for memo children). */
export function useStableCallback<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const ref = useLatest(fn);
  return useCallback((...args: A) => ref.current(...args), [ref]);
}

/** The latest committed value in a ref, for event handlers and frames that must not go stale. */
export function useLatest<T>(value: T) {
  const ref = useRef(value);
  useLayoutEffect(() => {
    ref.current = value;
  });
  return ref;
}
