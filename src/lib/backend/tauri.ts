import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

import type { ApiError, CatalogProgress, TransferEvent } from "../types";
import type { Backend } from "./types";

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

function mediaUrl(kind: "thumb" | "preview", session: number, handle: number, v: string): string {
  return `${mediaBase}/${session}/${kind}/${handle}?v=${encodeURIComponent(v)}`;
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
};
