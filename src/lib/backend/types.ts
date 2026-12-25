import type {
  CameraDetails,
  CameraDisconnectedEvent,
  CameraSummary,
  Catalog,
  CatalogProgress,
  CropRequest,
  CropResult,
  DeleteOutcome,
  Diagnostics,
  ItemMetadata,
  Settings,
  TransferEvent,
  TransferRequest,
} from "../types";

export type Unlisten = () => void;

/** What `open_original` did with a file (`OriginalOpened` in src-tauri/src/commands.rs). */
export interface OpenedOriginal {
  /** The original in OpenPTP's cache. */
  path: string;
  /** Shown in Finder or the file manager instead of opened, because it isn't a photo or video (or `reveal` asked for that). */
  revealed: boolean;
}

/** Why a media URL gave no picture, as the backend answered it (see src-tauri/src/protocol.rs). */
export interface MediaProblem {
  /** 404 means there is nothing to show for this file, and asking again won't change that. */
  status: number;
  /** A plain sentence for the user. */
  message: string;
}

/** Why this copy of OpenPTP doesn't update itself (`UpdatesOff` in src-tauri/src/updates.rs). */
export type UpdatesOff = "selfTest" | "development" | "flatpak" | "unpackaged";

/** The kind of release package OpenPTP runs from (`Package` in src-tauri/src/updates.rs). */
export type AppPackage = "app" | "appimage" | "deb" | "rpm";

/** What `app_info` answers (`AppInfo` in src-tauri/src/updates.rs). */
export interface AppInfo {
  version: string;
  /** Null for a build from source. */
  package: AppPackage | null;
  /** Null when this copy updates itself. */
  updatesOff: UpdatesOff | null;
}

/** A newer version that a check for updates found. */
export interface AvailableUpdate {
  version: string;
  /** The version running now. */
  currentVersion: string;
  /** The release notes, as plain text or Markdown, when the release has any. */
  notes: string | null;
  /** When it was published (RFC 3339), when the release says. */
  date: string | null;
}

/** How downloading an update is getting on. */
export type UpdateDownloadEvent =
  | { event: "started"; contentLength: number | null }
  | { event: "progress"; chunkLength: number }
  | { event: "finished" };

/** Where an update went wrong, for the log. */
export type UpdateStage = "check" | "install" | "restart";

/**
 * Everything the UI needs from the outside world. `tauriBackend` talks to the Rust app;
 * `mockBackend` is an in-browser fake used by `pnpm dev` in a normal browser, unit tests and
 * Playwright. Every rejected promise rejects with an `ApiError`.
 */
export interface Backend {
  readonly kind: "tauri" | "mock";

  listCameras(): Promise<CameraSummary[]>;
  /** id from CameraSummary, or DEMO_CAMERA_ID. */
  connectCamera(id: string, releaseSystemHold: boolean): Promise<CameraDetails>;
  disconnectCamera(): Promise<void>;
  cameraDetails(): Promise<CameraDetails | null>;

  /** storageIds [] = all media storages. */
  loadCatalog(storageIds: number[], onProgress: (p: CatalogProgress) => void): Promise<Catalog>;
  itemMetadata(handle: number): Promise<ItemMetadata>;

  /** Resolves with the job id as soon as the job starts; events end with "finished". */
  startTransfer(request: TransferRequest, onEvent: (e: TransferEvent) => void): Promise<string>;
  cancelTransfer(jobId: string): Promise<void>;
  deleteFiles(handles: number[]): Promise<DeleteOutcome>;
  cropAndSave(request: CropRequest): Promise<CropResult>;
  /**
   * Download the original into the cache, then open it with the default app, or show it in
   * Finder or the file manager when `reveal` is set or it isn't a photo, RAW file or video.
   */
  openOriginal(handle: number, reveal: boolean): Promise<OpenedOriginal>;
  revealPath(path: string): Promise<void>;

  getSettings(): Promise<Settings>;
  saveSettings(settings: Settings): Promise<Settings>;
  diagnostics(): Promise<Diagnostics>;

  /** Native folder picker; null when cancelled. */
  pickFolder(defaultPath?: string): Promise<string | null>;

  /**
   * `cacheBuster` should change when the file changes (e.g. `${size}-${filename}`). It is
   * opaque: the backend never parses or validates it, so callers may append to it (the viewer
   * adds "~retryN" to force a fresh request).
   */
  thumbnailUrl(session: number, handle: number, cacheBuster: string): string;
  previewUrl(session: number, handle: number, cacheBuster: string): string;
  /** Every pixel of the picture the preview shows, for 100% zoom. Can be tens of MB. */
  fullUrl(session: number, handle: number, cacheBuster: string): string;
  /**
   * Why a media URL gave no picture, asking the backend again. Null when it answers with a
   * picture this time, or can't say.
   */
  mediaProblem(url: string): Promise<MediaProblem | null>;

  onCamerasChanged(cb: (cameras: CameraSummary[]) => void): Promise<Unlisten>;
  onCameraDisconnected(cb: (e: CameraDisconnectedEvent) => void): Promise<Unlisten>;

  /** The version, and whether this copy updates itself. */
  appInfo(): Promise<AppInfo>;
  /**
   * Ask GitHub Releases for a newer version: null when this is the newest. Only for a copy that
   * updates itself (`AppInfo.updatesOff` is null).
   */
  checkForUpdate(): Promise<AvailableUpdate | null>;
  /**
   * Download the update the last check found, check its signature and install it over this
   * copy. OpenPTP carries on running the old version until `relaunch`.
   */
  installUpdate(onEvent: (e: UpdateDownloadEvent) => void): Promise<void>;
  /** Quit, closing the camera cleanly, and start the installed version. */
  relaunch(): Promise<void>;
  /** Write a problem with updating to OpenPTP's log: the daily check shows none of its own. */
  logUpdateProblem(stage: UpdateStage, problem: string): Promise<void>;
}
