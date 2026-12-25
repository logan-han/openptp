import type { ApiError, ErrorKind } from "./types";

const KINDS: ReadonlySet<string> = new Set<ErrorKind>([
  "notConnected",
  "notFound",
  "exclusiveAccess",
  "permissionDenied",
  "disconnected",
  "unsupported",
  "writeProtected",
  "busy",
  "cancelled",
  "timeout",
  "protocol",
  "io",
  "diskFull",
  "invalidInput",
  "image",
  "internal",
]);

export function isApiError(value: unknown): value is ApiError {
  return (
    typeof value === "object" &&
    value !== null &&
    "kind" in value &&
    "message" in value &&
    typeof (value as { message: unknown }).message === "string" &&
    KINDS.has(String((value as { kind: unknown }).kind))
  );
}

/** Anything a backend call rejected with, as an ApiError with a readable message. */
export function asApiError(err: unknown): ApiError {
  if (isApiError(err)) return { kind: err.kind, message: err.message, detail: err.detail ?? null };
  if (err instanceof Error) {
    return { kind: "internal", message: "Something went wrong inside OpenPTP.", detail: err.stack ?? err.message };
  }
  return { kind: "internal", message: "Something went wrong inside OpenPTP.", detail: String(err) };
}

export function apiError(kind: ErrorKind, message: string, detail: string | null = null): ApiError {
  return { kind, message, detail };
}
