import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type DownloadEvent, type Update } from "@tauri-apps/plugin-updater";

import { apiError } from "../errors";
import type { ApiError, CatalogProgress, TransferEvent } from "../types";
import type { Backend, UpdateDownloadEvent } from "./types";

/** Normalise anything a command can reject with into an ApiError. */
export function toApiError(err: unknown): ApiError {
  if (err && typeof err === "object" && "kind" in err && "message" in err) {
    const e = err as { kind: ApiError["kind"]; message: string; detail?: string | null };
    return { kind: e.kind, message: e.message, detail: e.detail ?? null };
  }
  return { kind: "internal", message: String(err), detail: null };
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    throw toApiError(err);
  }
}

const isWindows = typeof navigator !== "undefined" && /windows/i.test(navigator.userAgent);
const mediaBase = isWindows ? "http://openptp.localhost" : "openptp://localhost";

function mediaUrl(kind: "thumb" | "preview" | "full", session: number, handle: number, v: string): string {
  return `${mediaBase}/${session}/${kind}/${handle}?v=${encodeURIComponent(v)}`;
}

/** Asking for `latest.json` gives up after this long. */
const CHECK_TIMEOUT_MS = 30_000;
/** Downloading an update (tens of MB) gives up after this long, so a stalled one can't hang. */
const DOWNLOAD_TIMEOUT_MS = 15 * 60_000;

/** The update the last check found, kept for installing it. */
let pendingUpdate: Update | null = null;

/** The updater plugin rejects with its error as plain text: a sentence for the user, the text as detail. */
function updateError(message: string, err: unknown): ApiError {
  const detail = typeof err === "string" ? err : err instanceof Error ? err.message : JSON.stringify(err);
  return apiError("io", message, detail || null);
}

function downloadEvent(e: DownloadEvent): UpdateDownloadEvent {
  switch (e.event) {
    case "Started":
      return { event: "started", contentLength: e.data.contentLength ?? null };
    case "Progress":
      return { event: "progress", chunkLength: e.data.chunkLength };
    case "Finished":
      return { event: "finished" };
  }
}

export const tauriBackend: Backend = {
  kind: "tauri",

  listCameras: () => call("list_cameras"),
  connectCamera: (id, releaseSystemHold) => call("connect_camera", { id, releaseSystemHold }),
  disconnectCamera: () => call("disconnect_camera"),
  cameraDetails: () => call("camera_details"),

  loadCatalog: (storageIds, onProgress) => {
    const channel = new Channel<CatalogProgress>();
    channel.onmessage = onProgress;
    return call("load_catalog", { storageIds, onProgress: channel });
  },
  itemMetadata: (handle) => call("item_metadata", { handle }),

  startTransfer: (request, onEvent) => {
    const channel = new Channel<TransferEvent>();
    channel.onmessage = onEvent;
    return call("start_transfer", { request, onEvent: channel });
  },
  cancelTransfer: (jobId) => call("cancel_transfer", { jobId }),
  deleteFiles: (handles) => call("delete_files", { handles }),
  cropAndSave: (request) => call("crop_and_save", { request }),
  openOriginal: (handle, reveal) => call("open_original", { handle, reveal }),
  revealPath: (path) => call("reveal_path", { path }),

  getSettings: () => call("get_settings"),
  saveSettings: (settings) => call("save_settings", { settings }),
  diagnostics: () => call("diagnostics"),

  pickFolder: async (defaultPath) => {
    const picked = await open({ directory: true, multiple: false, defaultPath });
    return typeof picked === "string" ? picked : null;
  },

  thumbnailUrl: (session, handle, v) => mediaUrl("thumb", session, handle, v),
  previewUrl: (session, handle, v) => mediaUrl("preview", session, handle, v),
  fullUrl: (session, handle, v) => mediaUrl("full", session, handle, v),
  mediaProblem: async (url) => {
    try {
      // A failure carries a plain sentence as its body and is never cached.
      const response = await fetch(url, { cache: "no-store" });
      if (response.ok) return null;
      return { status: response.status, message: (await response.text()).trim() };
    } catch {
      return null;
    }
  },

  onCamerasChanged: (cb) => listen("cameras-changed", (e) => cb(e.payload as never)),
  onCameraDisconnected: (cb) => listen("camera-disconnected", (e) => cb(e.payload as never)),

  appInfo: () => call("app_info"),
  checkForUpdate: async () => {
    let update: Update | null;
    try {
      update = await check({ timeout: CHECK_TIMEOUT_MS });
    } catch (err) {
      throw updateError("Couldn't check for updates.", err);
    }
    const previous = pendingUpdate;
    pendingUpdate = update;
    // Each check holds the update it found on the Rust side until it is closed.
    if (previous && previous !== update) previous.close().catch(() => undefined);
    if (!update) return null;
    return {
      version: update.version,
      currentVersion: update.currentVersion,
      notes: update.body?.trim() || null,
      date: update.date ?? null,
    };
  },
  installUpdate: async (onEvent) => {
    const update = pendingUpdate;
    if (!update) throw apiError("invalidInput", "Check for updates first.");
    try {
      await update.downloadAndInstall((e) => onEvent(downloadEvent(e)), { timeout: DOWNLOAD_TIMEOUT_MS });
    } catch (err) {
      throw updateError("Couldn't install the update.", err);
    }
  },
  relaunch: async () => {
    try {
      await relaunch();
    } catch (err) {
      throw updateError("Couldn't restart OpenPTP.", err);
    }
  },
  logUpdateProblem: (stage, problem) => call("log_update_problem", { stage, problem }),
};
