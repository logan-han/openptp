import type { AppInfo, AvailableUpdate } from "../lib/backend/types";
import type {
  ApiError,
  CameraDetails,
  CameraSummary,
  ConflictPolicy,
  CropResult,
  PhotoItem,
  Settings,
  SortOrder,
  TransferMode,
  TransferOutcome,
} from "../lib/types";
import type { KindFilter } from "./logic/items";
import type { NavDirection } from "./logic/layout";
import type { LoadProgress } from "./logic/progress";
import type { ClickModifiers, SelectionState } from "./logic/selection";
import type { TransferNote } from "./logic/transfer";

export type { KindFilter, LoadProgress, NavDirection, SelectionState, ClickModifiers };

/** A storage id, or every media storage. */
export type StorageScope = number | "all";

export interface ConnectError {
  cameraId: string;
  error: ApiError;
  /** The failed attempt was an automatic connect at startup or on plug-in. */
  auto: boolean;
}

/**
 * A camera that went away within moments of connecting, as some cameras do while they get
 * ready. OpenPTP connects to it again as soon as it is back, instead of reporting an error.
 */
export interface WaitingFor {
  cameraId: string;
  model: string;
  /** Recognises the camera when it comes back on another port. */
  serial: string | null;
  /** Release the system's hold again, as the connect that went away did. */
  release: boolean;
}

export type CatalogStatus = "idle" | "loading" | "ready" | "error";

export interface CatalogState {
  status: CatalogStatus;
  /** What the grid can show: the latest listing, plus the shots streaming in while a load runs. */
  items: PhotoItem[];
  fileCount: number;
  /** Live reading progress; null when not loading. */
  progress: LoadProgress | null;
  error: ApiError | null;
  /** Non-media storages loaded on request (shown only with showHiddenStorages). */
  loadedHidden: number[];
  /** At least one load finished, so the grid has something real to show. */
  loadedOnce: boolean;
  /** Handles of the files OpenPTP has copied to this computer, now or before. */
  copied: ReadonlySet<number>;
  /**
   * Those copied while the viewer is open. The New filter keeps showing them until it closes, so
   * the photo being looked at (or cropped) never leaves just because its copy finished.
   */
  stillNew: ReadonlySet<number>;
}

export type TransferStatus = "starting" | "running" | "cancelling" | "finished" | "failed";

export interface TransferState {
  /** Increments per job started from this window. */
  token: number;
  jobId: string | null;
  mode: TransferMode;
  status: TransferStatus;
  itemIds: string[];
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
  /** Handles the computer has complete copies of so far. */
  onComputer: number[];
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
  /** A camera that went away just after connecting, which OpenPTP connects to again when it's back. */
  waitingFor: WaitingFor | null;
  camera: CameraDetails | null;

  catalog: CatalogState;
  storageScope: StorageScope;
  kindFilter: KindFilter;
  /** Show only photos that haven't been copied to this computer. */
  newOnly: boolean;

  selection: SelectionState;
  /** Set by the grid so keyboard navigation knows the layout. */
  gridColumns: number;
  gridPageRows: number;
  /** Ask the grid to scroll to and focus a tile (keyboard navigation). */
  focusRequest: FocusRequest | null;

  transfer: TransferState | null;
  deleting: boolean;
  pendingDelete: PendingDelete | null;

  viewer: ViewerState | null;
  dialog: DialogName | null;
  toasts: Toast[];
  /**
   * The note that the camera only allows copying over USB is showing: once per camera when it
   * connects, and again from the "Copy only" badge or the Delete key.
   */
  copyOnlyNote: boolean;

  update: UpdateState;

  actions: AppActions;
}

export interface AppActions {
  /** Load settings and cameras, adopt an existing connection or auto-connect. Runs once. */
  init(): Promise<void>;
  /** Subscribe to backend events; returns the unsubscribe function. */
  attachBackendEvents(): () => void;

  camerasChanged(cameras: CameraSummary[]): void;
  /** `reconnect`: connecting again to the camera OpenPTP was waiting for. */
  connect(id: string, opts?: { release?: boolean; auto?: boolean; reconnect?: boolean }): Promise<void>;
  connectDemo(): Promise<void>;
  /** Never connect on its own again (the self-test drives the backend and must keep the demo camera). */
  stopAutoConnect(): void;
  disconnect(): Promise<void>;
  /** The connected camera went away (event or a disconnected error). */
  cameraGone(reason?: string): void;
  /** Stop waiting for a camera that went away just after connecting. */
  stopWaiting(): void;

  loadCatalog(opts?: { hiddenStorageId?: number }): Promise<void>;
  refresh(): Promise<void>;
  setStorageScope(scope: StorageScope): void;
  setKindFilter(filter: KindFilter): void;
  setNewOnly(on: boolean): void;
  /** Show everything in the storage again. */
  clearFilters(): void;
  setSortOrder(order: SortOrder): void;
  setThumbnailSize(px: number): void;

  clickItem(id: string, mods: ClickModifiers): void;
  /** Select a photo, or deselect it when it is selected (the tile's tick, S in the viewer). */
  toggleItem(id: string): void;
  selectAll(): void;
  clearSelection(): void;
  setGroupSelected(ids: string[], on: boolean): void;
  moveFocus(direction: NavDirection, extend: boolean): void;
  /** Move the keyboard focus to a tile without changing the selection. */
  focusItem(id: string): void;
  setGridMetrics(columns: number, pageRows: number): void;

  /** `ignoreFreeSpace`: start even when the disk doesn't seem to have room for everything. */
  startTransfer(mode: TransferMode, itemIds: string[], opts?: { ignoreFreeSpace?: boolean }): Promise<void>;
  /** Start the transfer that was held back because the disk doesn't seem to have room for it. */
  transferAnyway(): Promise<void>;
  cancelTransfer(): Promise<void>;
  dismissTransfer(): void;

  /** Ask before deleting, or delete. On a camera that only allows copying, show the copy-only note instead. */
  requestDelete(itemIds: string[]): void;
  /** Delete / Backspace: the selection, or the focused item. */
  deleteCurrent(): void;
  confirmDelete(dontAskAgain: boolean): Promise<void>;
  cancelDelete(): void;

  saveSettings(next: Settings): Promise<boolean>;
  updateSettings(partial: Partial<Settings>): Promise<boolean>;
  pickDestination(): Promise<void>;

  /** Open the viewer. A selection that only follows the focus is put aside while it is open. */
  openViewer(itemId?: string): void;
  /** Close the viewer, leaving the grid on the photo it showed and the selection made there. */
  closeViewer(): void;
  setViewerIndex(index: number): void;
  cropSaved(itemId: string, result: CropResult): void;

  openDialog(name: DialogName): void;
  closeDialog(): void;
  /** Show the note that the camera only allows copying (only for such a camera). */
  showCopyOnlyNote(): void;
  /** Close the copy-only note and don't show it by itself for this camera again. */
  dismissCopyOnlyNote(): void;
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
