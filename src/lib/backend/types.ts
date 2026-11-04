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
  ReleaseReport,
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
  releaseSystemHold(): Promise<ReleaseReport>;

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

  onCamerasChanged(cb: (cameras: CameraSummary[]) => void): Promise<Unlisten>;
  onCameraDisconnected(cb: (e: CameraDisconnectedEvent) => void): Promise<Unlisten>;
}
