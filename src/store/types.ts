import type { AppInfo, AvailableUpdate } from "../lib/backend/types";
import type {
  ApiError,
  CameraDetails,
  CameraSummary,
  ConflictPolicy,
  CropResult,
  Mark,
  PhotoItem,
  Settings,
  SortOrder,
  TransferMode,
  TransferOutcome,
} from "../lib/types";
import type { KindFilter, MarkFilter } from "./logic/items";
import type { NavDirection } from "./logic/layout";
import type { MarkMap } from "./logic/marks";
import type { ClickModifiers, SelectionState } from "./logic/selection";
import type { TransferNote } from "./logic/transfer";

export type { KindFilter, MarkFilter, NavDirection, SelectionState, ClickModifiers, MarkMap };

/** A storage id, or every media storage. */
export type StorageScope = number | "all";

export interface ConnectError {
  cameraId: string;
  error: ApiError;
  /** The failed attempt was an automatic connect at startup or on plug-in. */
  auto: boolean;
}

export type CatalogStatus = "idle" | "loading" | "ready" | "error";

export interface CatalogState {
  status: CatalogStatus;
  items: PhotoItem[];
  fileCount: number;
  /** Live reading progress; null when not loading. */
  progress: { scanned: number; currentFolder: string | null } | null;
  error: ApiError | null;
  /** Non-media storages loaded on request (shown only with showHiddenStorages). */
  loadedHidden: number[];
  /** At least one load finished, so the grid has something real to show. */
  loadedOnce: boolean;
}

export type TransferStatus = "starting" | "running" | "cancelling" | "finished" | "failed";

export interface TransferState {
  /** Increments per job started from this window. */
  token: number;
  jobId: string | null;
  mode: TransferMode;
  status: TransferStatus;
  itemCount: number;
  fileCount: number;
  bytesTotal: number;
  bytesDone: number;
  /** 0-based index of the file in flight. */
  fileIndex: number;
  currentFile: string | null;
  startedAt: number;
  /** Recent (time, bytesDone) samples for the speed readout. */
  samples: { t: number; bytes: number }[];
  /** Live per-status counts from fileDone events. */
  done: { copied: number; moved: number; skipped: number; copiedNotDeleted: number; failed: number };
  /** The conflict policy the job was started with. */
  conflict: ConflictPolicy;
  /** What fileDone events said beyond the counts: numbered names and notes, for the summary. */
  notes: TransferNote[];
  cancelRequested: boolean;
  outcome: TransferOutcome | null;
  /** The job couldn't start at all. */
  error: ApiError | null;
}

export interface PendingDelete {
  itemIds: string[];
}

export interface ViewerState {
  itemId: string;
  /** Last known index, used to stay in place when the shown item disappears. */
  index: number;
}

export type DialogName = "settings" | "diagnostics" | "shortcuts";

export type ToastTone = "info" | "success" | "error";

export interface ToastAction {
  label: string;
  run: () => void;
}

export interface Toast {
  id: number;
  message: string;
  description?: string;
  tone: ToastTone;
  action?: ToastAction;
  durationMs: number;
}

export type NewToast = Omit<Toast, "id" | "durationMs" | "tone"> & { tone?: ToastTone; durationMs?: number };

export interface FocusRequest {
  id: string;
  seq: number;
}

/** Checking for updates: "upToDate" and "failed" only follow a check from Settings. */
export type UpdateCheckStatus = "idle" | "checking" | "upToDate" | "failed";

/** Installing the update a check found. "installed" means it's in place but the restart failed. */
export type UpdateInstallStatus = "idle" | "downloading" | "installing" | "restarting" | "installed" | "failed";

export interface UpdateState {
  /** The version and whether this copy updates itself; null until the backend has said. */
  info: AppInfo | null;
  check: UpdateCheckStatus;
  /** Why the last check from Settings failed. The daily check keeps its problems to the log. */
  checkError: ApiError | null;
  /** The newer version the last check found. */
  available: AvailableUpdate | null;
  install: UpdateInstallStatus;
  /** Bytes of the update downloaded so far, and its size when the server gave it. */
  downloaded: number;
  total: number | null;
  /** Why installing or restarting failed. */
  installError: ApiError | null;
  /** The update prompt shows over the app (the daily check found a newer version, or it's installing). */
  prompt: boolean;
}

export interface AppState {
  settings: Settings;
  settingsLoaded: boolean;

  cameras: CameraSummary[];
  camerasLoaded: boolean;
  /** Present cameras that must not auto-connect (they were there at a manual disconnect). */
  suppressAutoConnect: ReadonlySet<string>;
  connectingId: string | null;
  connectError: ConnectError | null;
  camera: CameraDetails | null;

  catalog: CatalogState;
  storageScope: StorageScope;
  kindFilter: KindFilter;
  markFilter: MarkFilter;

  selection: SelectionState;
  /** Set by the grid so keyboard navigation knows the layout. */
  gridColumns: number;
  gridPageRows: number;
  /** Ask the grid to scroll to and focus a tile (keyboard navigation). */
  focusRequest: FocusRequest | null;

  marks: MarkMap;

  transfer: TransferState | null;
  deleting: boolean;
  pendingDelete: PendingDelete | null;

  viewer: ViewerState | null;
  dialog: DialogName | null;
  toasts: Toast[];

  update: UpdateState;

  actions: AppActions;
}

export interface AppActions {
  /** Load settings and cameras, adopt an existing connection or auto-connect. Runs once. */
  init(): Promise<void>;
  /** Subscribe to backend events; returns the unsubscribe function. */
  attachBackendEvents(): () => void;

  camerasChanged(cameras: CameraSummary[]): void;
  connect(id: string, opts?: { release?: boolean; auto?: boolean }): Promise<void>;
  connectDemo(): Promise<void>;
  /** Never connect on its own again (the self-test drives the backend and must keep the demo camera). */
  stopAutoConnect(): void;
  disconnect(): Promise<void>;
  /** The connected camera went away (event or a disconnected error). */
  cameraGone(reason?: string): void;

  loadCatalog(opts?: { hiddenStorageId?: number }): Promise<void>;
  refresh(): Promise<void>;
  setStorageScope(scope: StorageScope): void;
  setKindFilter(filter: KindFilter): void;
  setMarkFilter(filter: MarkFilter): void;
  setSortOrder(order: SortOrder): void;
  setThumbnailSize(px: number): void;

  clickItem(id: string, mods: ClickModifiers): void;
  toggleItem(id: string): void;
  selectAll(): void;
  clearSelection(): void;
  setGroupSelected(ids: string[], on: boolean): void;
  moveFocus(direction: NavDirection, extend: boolean): void;
  /** Move the keyboard focus to a tile without changing the selection. */
  focusItem(id: string): void;
  setGridMetrics(columns: number, pageRows: number): void;

  setMark(itemIds: string[], mark: Mark | null): void;
  /** P / X / U: the selection, or the focused item when nothing is selected. */
  markCurrent(mark: Mark | null): void;

  startTransfer(mode: TransferMode, itemIds: string[]): Promise<void>;
  cancelTransfer(): Promise<void>;
  dismissTransfer(): void;

  requestDelete(itemIds: string[]): void;
  /** Delete / Backspace: the selection, or the focused item. */
  deleteCurrent(): void;
  confirmDelete(dontAskAgain: boolean): Promise<void>;
  cancelDelete(): void;

  saveSettings(next: Settings): Promise<boolean>;
  updateSettings(partial: Partial<Settings>): Promise<boolean>;
  pickDestination(): Promise<void>;

  openViewer(itemId?: string): void;
  closeViewer(): void;
  setViewerIndex(index: number): void;
  cropSaved(itemId: string, result: CropResult): void;

  openDialog(name: DialogName): void;
  closeDialog(): void;
  toast(toast: NewToast): number;
  dismissToast(id: number): void;
  revealPath(path: string): Promise<void>;

  /**
   * Ask whether there's a newer version. A check from Settings (`manual`) reports "up to date"
   * and its problems; the daily check at launch only ever shows a newer version.
   */
  checkForUpdates(manual: boolean): Promise<void>;
  /** Download and install the newer version, then restart. Waits for no transfer: refused while one runs. */
  installUpdate(): Promise<void>;
  /** Restart into an update that is installed (after the automatic restart failed). */
  restartForUpdate(): Promise<void>;
  /** "Later": hide the update prompt. */
  dismissUpdate(): void;
}
