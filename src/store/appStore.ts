import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppInfo, Backend, UpdateStage } from "../lib/backend/types";
import { asApiError } from "../lib/errors";
import { formatNumber, plural } from "../lib/format";
import { baseName, dirName, shortenPath } from "../lib/paths";
import { revealLabel } from "../lib/platform";
import { DEFAULT_SETTINGS, THUMBNAIL_SIZE_MAX, THUMBNAIL_SIZE_MIN } from "../lib/settings";
import {
  DEMO_CAMERA_ID,
  type ApiError,
  type CameraDetails,
  type CameraSummary,
  type CatalogProgress,
  type FileFailure,
  type PhotoItem,
  type Settings,
  type StorageSummary,
  type TransferEvent,
} from "../lib/types";
import { copyOnlyCameraKey, copyOnlyNoteDismissed, rememberCopyOnlyNoteDismissed } from "./logic/copyOnly";
import { describeItems, expandHandles, mergeStorageItems, mergeStreamedItems, removeHandles, totalBytes } from "./logic/items";
import { navigate, buildRows } from "./logic/layout";
import { NO_PROGRESS, summariseProgress, type StorageProgress } from "./logic/progress";
import {
  EMPTY_SELECTION,
  applyClick,
  clearSelection,
  moveTo,
  pruneSelection,
  selectAll,
  setMany,
  toggleOne,
  type SelectionState,
} from "./logic/selection";
import { browserStorage, forgetRetiredKeys, type KeyValueStorage } from "./logic/storage";
import { noteFrom } from "./logic/transfer";
import { lastUpdateCheck, rememberUpdateCheck, updateCheckDue } from "./logic/updates";
import type {
  AppActions,
  AppState,
  CatalogState,
  NewToast,
  StorageScope,
  Toast,
  TransferState,
  UpdateState,
  WaitingFor,
} from "./types";
import { mediaStorageIds, selectView, selectedVisible } from "./view";

const EMPTY_CATALOG: CatalogState = {
  status: "idle",
  items: [],
  fileCount: 0,
  progress: null,
  error: null,
  loadedHidden: [],
  loadedOnce: false,
  copied: new Set(),
  stillNew: new Set(),
};

const EMPTY_UPDATE: UpdateState = {
  info: null,
  check: "idle",
  checkError: null,
  available: null,
  install: "idle",
  downloaded: 0,
  total: null,
  installError: null,
  prompt: false,
};

const MAX_TOASTS = 3;
const SPEED_WINDOW_MS = 3000;
/** How long after launch the daily check for updates waits, so it never competes with startup. */
const UPDATE_CHECK_DELAY_MS = 2000;
/** Why a transfer or a delete can't start while an update installs. */
export const UPDATING_MESSAGE = "OpenPTP is installing an update and restarts in a moment. Try again after that.";

/**
 * A camera that goes away this soon after connecting is waited for rather than reported:
 * some drop off the bus for a moment while they get ready (see the device notes).
 */
export const EARLY_DROP_MS = 3000;
/** How long a camera that went away early may stay listed before OpenPTP tries it again, in ms. */
const RECONNECT_LISTED_MS = 3000;
/** Shots streaming in reach the grid at most this often, in ms. */
const STREAM_FLUSH_MS = 80;

/** `camera-disconnected` reason when the camera left the USB bus (`REASON_UNPLUGGED` in Rust). */
export const REASON_UNPLUGGED = "unplugged";

/** The sentence a `camera-disconnected` reason stands for. Other reasons are sentences already. */
export function disconnectReason(reason: string | undefined): string | undefined {
  if (reason === REASON_UNPLUGGED) return "The camera was unplugged.";
  return reason?.trim() ? reason : undefined;
}

export interface StoreOptions {
  /** Where the daily check for updates is remembered; defaults to localStorage. */
  storage?: KeyValueStorage | null;
  /** Debounce for the thumbnail size slider, in ms. */
  settingsDebounceMs?: number;
  /** How long the daily check for updates waits after launch, in ms. */
  updateCheckDelayMs?: number;
  /** How long a camera that went away just after connecting may stay listed before OpenPTP tries it again, in ms. */
  reconnectListedMs?: number;
  now?: () => number;
}

/** The camera OpenPTP is waiting for, by its id or, after a move to another port, its serial. */
function isAwaited(camera: CameraSummary, waiting: WaitingFor): boolean {
  return camera.id === waiting.cameraId || (waiting.serial !== null && camera.serial === waiting.serial);
}

function countFiles(items: readonly PhotoItem[]): number {
  return items.reduce((n, i) => n + i.files.length, 0);
}

/**
 * The streaming fields of a progress message, which an older backend doesn't send. Items from
 * a saved listing (`fromCache`) are as good as items just read: the backend only uses one the
 * camera still matches exactly.
 */
function streamed(p: CatalogProgress): { total: number | null; newItems: PhotoItem[]; copied: number[] } {
  return { total: p.total ?? null, newItems: p.newItems ?? [], copied: p.copied ?? [] };
}

/** `known` and `handles`; the same set when there is nothing to add, so what depends on it stays put. */
function withHandles(known: ReadonlySet<number>, handles: readonly number[]): ReadonlySet<number> {
  return handles.some((h) => !known.has(h)) ? new Set([...known, ...handles]) : known;
}

export function isTransferRunning(t: TransferState | null): boolean {
  return t !== null && (t.status === "starting" || t.status === "running" || t.status === "cancelling");
}

/** An update is downloading, installing or restarting OpenPTP: no transfer or delete may start. */
export function isUpdating(u: UpdateState): boolean {
  return u.install === "downloading" || u.install === "installing" || u.install === "restarting";
}

/** What has to finish before an update may install or OpenPTP restart into one, or null when nothing does. */
export function updateBlocker(s: Pick<AppState, "transfer" | "deleting">): "transfer" | "delete" | null {
  if (isTransferRunning(s.transfer)) return "transfer";
  if (s.deleting) return "delete";
  return null;
}

export function defaultScope(storages: readonly StorageSummary[]): StorageScope {
  const media = storages.filter((s) => s.isMedia);
  return media.length === 1 ? media[0].id : "all";
}

/** Human summary of per-file failures for a toast: one sentence for protected files, else the first problem. */
export function failureSummary(failed: readonly FileFailure[]): string {
  if (failed.length === 0) return "";
  const [first] = failed;
  const more = failed.length - 1;
  if (failed.every((f) => f.kind === "writeProtected")) {
    const name = first.filename || "This file";
    return more === 0
      ? `${name} is protected on the camera.`
      : `${name} and ${plural(more, "other file")} are protected on the camera.`;
  }
  const lead = first.filename ? `${first.filename}: ${first.message}` : first.message;
  return more === 0 ? lead : `${lead} (and ${formatNumber(more)} more)`;
}

export function createAppStore(backend: Backend, options: StoreOptions = {}): StoreApi<AppState> {
  const storage = options.storage === undefined ? browserStorage() : options.storage;
  const debounceMs = options.settingsDebounceMs ?? 400;
  const updateDelayMs = options.updateCheckDelayMs ?? UPDATE_CHECK_DELAY_MS;
  const reconnectListedMs = options.reconnectListedMs ?? RECONNECT_LISTED_MS;
  const now = options.now ?? (() => Date.now());
  forgetRetiredKeys(storage);

  let initStarted = false;
  let loadToken = 0;
  let transferToken = 0;
  let settingsToken = 0;
  let camerasVersion = 0;
  let toastSeq = 0;
  let focusSeq = 0;
  let sizeTimer: ReturnType<typeof setTimeout> | null = null;
  /** False once the self-test has said it drives the backend itself. */
  let autoConnect = true;
  /**
   * Catalogue loads in flight, each with the handles deleted or moved since it started. The
   * camera may have listed them before they went, so they are kept out of what it brings back.
   */
  const loads = new Map<number, Set<number>>();
  /** The newest load that has reported on each storage: only it may change that storage's items. */
  const storageOwner = new Map<number, number>();
  /** The latest progress of each storage being read. */
  const storageProgress = new Map<number, StorageProgress>();
  /** The latest connect that worked, to tell a camera that went away straight after it. */
  let lastConnect: { id: string; at: number; release: boolean; reconnect: boolean } | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  /** Cameras whose copy-only note was dismissed since launch, for when storage can't keep it. */
  const copyOnlyDismissed = new Set<string>();

  /** A camera that only allows copying gets its note when it connects, until it's dismissed for that camera. */
  const copyOnlyNoteDue = (details: CameraDetails): boolean => {
    if (details.capabilities.canDelete) return false;
    const key = copyOnlyCameraKey(details.summary);
    return !copyOnlyDismissed.has(key) && !copyOnlyNoteDismissed(storage, key);
  };

  /** Forget every load in flight: what they still send is ignored. */
  const dropLoads = () => {
    loads.clear();
    storageOwner.clear();
    storageProgress.clear();
  };

  const stopReconnectTimer = () => {
    if (reconnectTimer) clearTimeout(reconnectTimer);
    reconnectTimer = null;
  };

  return createStore<AppState>()((set, get) => {
    /** Run a backend call; a disconnected error drops back to the connect screen. */
    const guarded = async <T>(call: () => Promise<T>): Promise<T> => {
      try {
        return await call();
      } catch (err) {
        const e = asApiError(err);
        if (e.kind === "disconnected") get().actions.cameraGone(e.message);
        throw e;
      }
    };

    /** Keep the selection inside what's visible (after filters, removals or reloads). */
    const syncSelection = (renamed?: ReadonlyMap<string, string>) => {
      const state = get();
      const view = selectView(state);
      const next = pruneSelection(state.selection, (id) => view.indexById.has(id), renamed);
      if (next !== state.selection) set({ selection: next });
    };

    const resolveItems = (ids: readonly string[]): PhotoItem[] => {
      const view = selectView(get());
      const out: PhotoItem[] = [];
      const seen = new Set<string>();
      for (const id of ids) {
        const item = view.byId.get(id);
        if (item && !seen.has(id)) {
          seen.add(id);
          out.push(item);
        }
      }
      return out;
    };

    /** The selection, or the focused item when nothing is selected. */
    const currentIds = (): string[] => {
      const state = get();
      const view = selectView(state);
      const selected = selectedVisible(state, view);
      if (selected.length > 0) return selected.map((i) => i.id);
      const focus = state.selection.focusId;
      return focus && view.indexById.has(focus) ? [focus] : [];
    };

    /**
     * Change which photos the grid shows with `change`, which returns the ids that became others,
     * if any. When the focused photo goes, the focus (and a single selection) moves to the photo
     * that took its place, so culling can carry on from the keyboard.
     */
    const keepPlace = (change: () => ReadonlyMap<string, string> | undefined) => {
      const state = get();
      const beforeView = selectView(state);
      const focusIndex = state.selection.focusId ? beforeView.indexById.get(state.selection.focusId) : undefined;
      const singleSelection = state.selection.selected.size === 1 && state.selection.focusId !== null && state.selection.selected.has(state.selection.focusId);
      syncSelection(change());
      const after = get();
      const afterView = selectView(after);
      if (focusIndex !== undefined && after.selection.focusId === null && afterView.order.length > 0) {
        const nextId = afterView.order[Math.min(focusIndex, afterView.order.length - 1)];
        const selection: SelectionState =
          singleSelection && after.selection.selected.size === 0
            ? { selected: new Set([nextId]), anchorId: nextId, focusId: nextId, followsFocus: true }
            : { ...after.selection, focusId: nextId };
        // Don't pull DOM focus into the grid from under the viewer or a dialog.
        const quiet = after.viewer !== null || after.dialog !== null;
        set({ selection, focusRequest: quiet ? after.focusRequest : { id: nextId, seq: ++focusSeq } });
      }
    };

    /** Drop handles that left the camera from the grid and the selection. */
    const applyRemoval = (handles: readonly number[]) => {
      if (handles.length === 0) return { removed: [] as PhotoItem[] };
      for (const removedHere of loads.values()) for (const handle of handles) removedHere.add(handle);
      const state = get();
      const result = removeHandles(state.catalog.items, handles);
      if (result.changed) {
        keepPlace(() => {
          set({ catalog: { ...state.catalog, items: result.items, fileCount: countFiles(result.items) } });
          return result.renamed;
        });
      }
      return { removed: result.removed };
    };

    /** Mark files the computer has copies of now. Behind the viewer, the New filter waits for it to close. */
    const markCopied = (handles: readonly number[]) => {
      keepPlace(() => {
        const { catalog, viewer } = get();
        set({
          catalog: {
            ...catalog,
            copied: withHandles(catalog.copied, handles),
            stillNew: viewer ? withHandles(catalog.stillNew, handles) : catalog.stillNew,
          },
        });
        return undefined;
      });
    };

    /** The viewer has closed: photos copied from it leave the New filter. */
    const settleCopied = () => {
      if (get().catalog.stillNew.size === 0) return;
      keepPlace(() => {
        set({ catalog: { ...get().catalog, stillNew: EMPTY_CATALOG.stillNew } });
        return undefined;
      });
    };

    /** Free space and battery change after transfers and deletes. */
    const refreshDetailsQuietly = async () => {
      if (!get().camera) return;
      try {
        const details = await guarded(() => backend.cameraDetails());
        if (details && get().camera?.session === details.session) {
          set({ camera: details });
        }
      } catch {
        // Not worth bothering the user about: the next refresh tries again.
      }
    };

    /** Connect on its own only when there is no choice to make: exactly one camera is plugged in. */
    const maybeAutoConnect = (arrived: readonly string[] | "startup") => {
      const s = get();
      // While OpenPTP waits for a camera that went away, only that one connects by itself.
      if (!autoConnect || s.camera || s.connectingId || s.waitingFor || isTransferRunning(s.transfer)) return;
      const present = s.cameras.filter((c) => !c.isDemo);
      if (present.length !== 1) return;
      const cam = present[0];
      if (s.suppressAutoConnect.has(cam.id)) return;
      if (arrived !== "startup" && !arrived.includes(cam.id)) return;
      void s.actions.connect(cam.id, { auto: true });
    };

    const handleTransferEvent = (token: number, e: TransferEvent) => {
      const t = get().transfer;
      if (!t || t.token !== token) return;
      switch (e.type) {
        case "started":
          set({
            transfer: {
              ...t,
              jobId: e.jobId,
              status: t.status === "cancelling" ? "cancelling" : "running",
              fileCount: e.fileCount,
              bytesTotal: e.bytesTotal,
              samples: [{ t: now(), bytes: 0 }],
            },
          });
          break;
        case "progress": {
          const at = now();
          const samples = [...t.samples, { t: at, bytes: e.bytesDone }].filter((s) => at - s.t <= SPEED_WINDOW_MS);
          set({
            transfer: {
              ...t,
              jobId: e.jobId,
              status: t.status === "starting" ? "running" : t.status,
              fileIndex: e.fileIndex,
              fileCount: e.fileCount,
              currentFile: e.currentFile,
              bytesDone: e.bytesDone,
              bytesTotal: e.bytesTotal,
              samples,
            },
          });
          break;
        }
        case "fileDone": {
          const note = noteFrom(e);
          set({
            transfer: {
              ...t,
              done: { ...t.done, [e.status]: t.done[e.status] + 1 },
              notes: note ? [...t.notes, note] : t.notes,
              onComputer: e.onComputer ? [...t.onComputer, e.handle] : t.onComputer,
            },
          });
          break;
        }
        case "finished": {
          set({
            transfer: {
              ...t,
              jobId: e.jobId,
              status: "finished",
              outcome: e.outcome,
              bytesDone: Math.max(t.bytesDone, e.outcome.bytesTransferred),
            },
          });
          applyRemoval(e.outcome.removedHandles);
          markCopied(t.onComputer);
          void refreshDetailsQuietly();
          break;
        }
      }
    };

    const saveWithToken = async (next: Settings, previous: Settings): Promise<boolean> => {
      const token = ++settingsToken;
      set({ settings: next });
      try {
        const stored = await backend.saveSettings(next);
        if (token === settingsToken) set({ settings: stored });
        if (stored.pairRawJpeg !== previous.pairRawJpeg && get().camera) void get().actions.loadCatalog();
        if (stored.showHiddenStorages !== previous.showHiddenStorages && !stored.showHiddenStorages) {
          const scope = get().storageScope;
          const st = get().camera?.storages.find((s) => s.id === scope);
          if (st && !st.isMedia) get().actions.setStorageScope(defaultScope(get().camera!.storages));
        }
        return true;
      } catch (err) {
        const e = asApiError(err);
        if (token === settingsToken) set({ settings: previous });
        get().actions.toast({ tone: "error", message: "Couldn't save your settings.", description: e.detail ?? e.message });
        return false;
      }
    };

    const setUpdate = (partial: Partial<UpdateState>) => set({ update: { ...get().update, ...partial } });

    /** Update problems go to the log; only the ones the user asked about also show. */
    const logUpdateProblem = (stage: UpdateStage, e: ApiError) => {
      const problem = e.detail ? `${e.message} ${e.detail}` : e.message;
      backend.logUpdateProblem(stage, problem).catch(() => undefined);
    };

    /** Learn the version and, once a day, check quietly for a newer one. */
    const startUpdates = async () => {
      let info: AppInfo;
      try {
        info = await backend.appInfo();
      } catch {
        // Without it there's no version to show and no updater to ask.
        return;
      }
      setUpdate({ info });
      if (info.updatesOff !== null || !updateCheckDue(lastUpdateCheck(storage), now())) return;
      if (updateDelayMs > 0) await new Promise((resolve) => setTimeout(resolve, updateDelayMs));
      const u = get().update;
      // A check from Settings got there first.
      if (u.check !== "idle" || u.available) return;
      await get().actions.checkForUpdates(false);
    };

    const relaunchForUpdate = async () => {
      setUpdate({ install: "restarting", installError: null, prompt: true });
      try {
        await backend.relaunch();
      } catch (err) {
        const e = asApiError(err);
        logUpdateProblem("restart", e);
        setUpdate({ install: "installed", installError: e, prompt: true });
      }
    };

    const actions: AppActions = {
      async init() {
        if (initStarted) return;
        initStarted = true;
        void startUpdates();
        const versionAtStart = camerasVersion;
        const [settingsResult, camerasResult, existingResult] = await Promise.allSettled([
          backend.getSettings(),
          backend.listCameras(),
          backend.cameraDetails(),
        ]);
        if (settingsResult.status === "fulfilled") {
          set({ settings: settingsResult.value, settingsLoaded: true });
        } else {
          const e = asApiError(settingsResult.reason);
          set({ settingsLoaded: true });
          actions.toast({ tone: "error", message: "Couldn't load your settings, so OpenPTP is using the defaults.", description: e.detail ?? e.message });
        }
        if (camerasResult.status === "fulfilled") {
          if (camerasVersion === versionAtStart) set({ cameras: camerasResult.value, camerasLoaded: true });
        } else {
          const e = asApiError(camerasResult.reason);
          set({ camerasLoaded: true });
          actions.toast({ tone: "error", message: "Couldn't look for cameras.", description: e.detail ?? e.message });
        }
        const existing = existingResult.status === "fulfilled" ? existingResult.value : null;
        if (existing && !get().camera && !get().connectingId) {
          // The app window reloaded while the backend kept the camera open.
          set({
            camera: existing,
            catalog: { ...EMPTY_CATALOG, status: "loading", progress: NO_PROGRESS },
            storageScope: defaultScope(existing.storages),
            selection: EMPTY_SELECTION,
            copyOnlyNote: copyOnlyNoteDue(existing),
          });
          await actions.loadCatalog();
          return;
        }
        maybeAutoConnect("startup");
      },

      attachBackendEvents() {
        let disposed = false;
        const unlisteners: (() => void)[] = [];
        const keep = (p: Promise<() => void>) =>
          p.then(
            (unlisten) => {
              if (disposed) unlisten();
              else unlisteners.push(unlisten);
            },
            () => undefined,
          );
        void keep(backend.onCamerasChanged((cameras) => get().actions.camerasChanged(cameras)));
        void keep(backend.onCameraDisconnected((e) => get().actions.cameraGone(disconnectReason(e.reason))));
        return () => {
          disposed = true;
          for (const u of unlisteners.splice(0)) u();
        };
      },

      camerasChanged(cameras) {
        camerasVersion += 1;
        const s = get();
        const before = new Set(s.cameras.map((c) => c.id));
        const present = new Set(cameras.map((c) => c.id));
        const arrived = cameras.filter((c) => !before.has(c.id)).map((c) => c.id);
        const suppress = new Set([...s.suppressAutoConnect].filter((id) => present.has(id)));
        const connectError =
          s.connectError && s.connectError.cameraId !== DEMO_CAMERA_ID && !present.has(s.connectError.cameraId)
            ? null
            : s.connectError;
        set({ cameras, camerasLoaded: true, suppressAutoConnect: suppress, connectError });
        // The camera that went away just after connecting is back: connect to it again, even
        // when it isn't the only one.
        const waiting = s.waitingFor;
        const back = waiting ? cameras.find((c) => !before.has(c.id) && isAwaited(c, waiting)) : undefined;
        if (waiting && back && autoConnect && !s.camera && !s.connectingId && !isTransferRunning(s.transfer)) {
          void actions.connect(back.id, { auto: true, release: waiting.release, reconnect: true });
          return;
        }
        if (arrived.length) maybeAutoConnect(arrived);
      },

      async connect(id, opts = {}) {
        const s = get();
        if (s.connectingId || isTransferRunning(s.transfer)) return;
        const release = opts.release === true || s.settings.autoReleaseSystemHold;
        const waitingBefore = s.waitingFor;
        stopReconnectTimer();
        set({ connectingId: id, connectError: null, waitingFor: null });
        try {
          const details = await backend.connectCamera(id, release);
          lastConnect = { id: details.summary.id, at: now(), release, reconnect: opts.reconnect === true };
          const suppress = new Set(get().suppressAutoConnect);
          suppress.delete(id);
          set({
            camera: details,
            connectingId: null,
            connectError: null,
            suppressAutoConnect: suppress,
            catalog: { ...EMPTY_CATALOG, status: "loading", progress: NO_PROGRESS },
            storageScope: defaultScope(details.storages),
            kindFilter: "all",
            newOnly: false,
            selection: EMPTY_SELECTION,
            viewer: null,
            pendingDelete: null,
            focusRequest: null,
            copyOnlyNote: copyOnlyNoteDue(details),
          });
          await actions.loadCatalog();
        } catch (err) {
          const e = asApiError(err);
          // Tried again too soon: the camera is still on its way back, so keep waiting for it.
          if (opts.reconnect && waitingBefore && (e.kind === "notFound" || e.kind === "disconnected")) {
            set({ connectingId: null, waitingFor: waitingBefore });
            return;
          }
          set({ connectingId: null, connectError: { cameraId: id, error: e, auto: opts.auto === true } });
        }
      },

      connectDemo() {
        return actions.connect(DEMO_CAMERA_ID, { release: false });
      },

      stopAutoConnect() {
        autoConnect = false;
      },

      async disconnect() {
        const s = get();
        if (!s.camera) return;
        if (isTransferRunning(s.transfer)) {
          actions.toast({ message: "Wait for the transfer to finish, or cancel it, before disconnecting." });
          return;
        }
        dropLoads();
        lastConnect = null;
        set({
          camera: null,
          catalog: EMPTY_CATALOG,
          selection: EMPTY_SELECTION,
          viewer: null,
          pendingDelete: null,
          focusRequest: null,
          connectError: null,
          suppressAutoConnect: new Set([...s.suppressAutoConnect, ...s.cameras.map((c) => c.id), s.camera.summary.id]),
          dialog: s.dialog === "shortcuts" ? null : s.dialog,
          copyOnlyNote: false,
        });
        try {
          await backend.disconnectCamera();
        } catch {
          // The camera may already be gone; either way it's disconnected now.
        }
      },

      cameraGone(reason) {
        const s = get();
        if (!s.camera) return;
        const summary = s.camera.summary;
        // Gone moments after connecting, as some cameras are while they get ready: wait for it
        // to come back rather than report an error. Not twice in a row, though: a camera that
        // keeps going away needs looking at.
        const connect = lastConnect;
        const waitingFor: WaitingFor | null =
          connect !== null && connect.id === summary.id && !summary.isDemo && !connect.reconnect && now() - connect.at <= EARLY_DROP_MS
            ? { cameraId: summary.id, model: summary.model, serial: summary.serial, release: connect.release }
            : null;
        dropLoads();
        lastConnect = null;
        set({
          camera: null,
          catalog: EMPTY_CATALOG,
          selection: EMPTY_SELECTION,
          viewer: null,
          pendingDelete: null,
          focusRequest: null,
          deleting: false,
          dialog: s.dialog === "shortcuts" ? null : s.dialog,
          waitingFor,
          copyOnlyNote: false,
        });
        if (!waitingFor) {
          actions.toast({ tone: "error", message: "Camera disconnected", description: reason });
          return;
        }
        // It usually leaves the bus and comes back, and camerasChanged connects then. One that
        // stays listed gets one more try once it has had a moment.
        stopReconnectTimer();
        reconnectTimer = setTimeout(() => {
          reconnectTimer = null;
          const state = get();
          const waiting = state.waitingFor;
          if (!waiting || state.camera || state.connectingId || !autoConnect) return;
          const listed = state.cameras.find((c) => isAwaited(c, waiting));
          if (listed) void actions.connect(listed.id, { auto: true, release: waiting.release, reconnect: true });
        }, reconnectListedMs);
      },

      stopWaiting() {
        stopReconnectTimer();
        if (get().waitingFor) set({ waitingFor: null });
      },

      async loadCatalog(opts = {}) {
        const s = get();
        if (!s.camera) return;
        const token = ++loadToken;
        const removedHere = new Set<number>();
        loads.set(token, removedHere);
        const session = s.camera.session;
        const hidden = opts.hiddenStorageId;
        set({ catalog: { ...s.catalog, status: "loading", error: null, progress: summariseProgress(storageProgress.values()) } });

        /**
         * Whether this load may change `storageId`'s items: no newer load has reported on it.
         * The first report claims the storage, so an older load still running stops there.
         */
        const owns = (storageId: number): boolean => {
          const owner = storageOwner.get(storageId);
          if (owner !== undefined && owner > token) return false;
          if (owner !== token) {
            storageOwner.set(storageId, token);
            storageProgress.delete(storageId);
          }
          return true;
        };

        // Shots stream in faster than the grid needs to redraw: gather them and show them at
        // most every STREAM_FLUSH_MS, the first ones straight away.
        const batches: PhotoItem[][] = [];
        const copiedBefore: number[] = [];
        let flushTimer: ReturnType<typeof setTimeout> | null = null;
        let lastFlush = Number.NEGATIVE_INFINITY;
        const flush = () => {
          if (flushTimer) clearTimeout(flushTimer);
          flushTimer = null;
          lastFlush = now();
          const state = get();
          if (!loads.has(token) || !state.camera || state.camera.session !== session) {
            batches.length = 0;
            copiedBefore.length = 0;
            return;
          }
          const copied = withHandles(state.catalog.copied, copiedBefore.splice(0));
          let items = state.catalog.items;
          for (const batch of batches.splice(0)) {
            // Photos deleted or moved since the camera listed them stay gone.
            const incoming = removeHandles(batch, removedHere).items;
            if (incoming.length === 0) continue;
            items = mergeStreamedItems(items, incoming);
          }
          const changed = items !== state.catalog.items;
          set({
            catalog: {
              ...state.catalog,
              items,
              copied,
              fileCount: changed ? countFiles(items) : state.catalog.fileCount,
              progress: summariseProgress(storageProgress.values()),
            },
          });
          if (changed) syncSelection();
        };

        const onProgress = (p: CatalogProgress) => {
          if (!loads.has(token) || !owns(p.storageId)) return;
          const { total, newItems, copied } = streamed(p);
          copiedBefore.push(...copied);
          storageProgress.set(p.storageId, { scanned: p.scanned, total, currentFolder: p.currentFolder });
          if (newItems.length > 0) batches.push(newItems);
          const wait = STREAM_FLUSH_MS - (now() - lastFlush);
          if (wait <= 0) flush();
          else flushTimer ??= setTimeout(flush, wait);
        };

        const finish = () => {
          if (flushTimer) clearTimeout(flushTimer);
          flushTimer = null;
          batches.length = 0;
          // The storages this load was reading are done; a newer load keeps its own.
          for (const [id, owner] of storageOwner) {
            if (owner !== token) continue;
            storageOwner.delete(id);
            storageProgress.delete(id);
          }
          return loads.delete(token);
        };

        try {
          const result = await guarded(() => backend.loadCatalog(hidden === undefined ? [] : [hidden], onProgress));
          const state = get();
          // Storages a newer load has started reporting on are its to fill.
          const newer = new Set([...storageOwner].filter(([, owner]) => owner > token).map(([id]) => id));
          if (!finish() || !state.camera || state.camera.session !== session) return;
          const storages = result.storages.length ? result.storages : state.camera.storages;
          const covered =
            hidden === undefined
              ? new Set([...mediaStorageIds(state.camera.storages), ...mediaStorageIds(storages)])
              : new Set([hidden]);
          for (const id of newer) covered.delete(id);
          // The listing has the last word on what the storages hold, except that photos deleted
          // or moved while the camera was being read stay gone.
          const listed = removeHandles(
            result.items.filter((i) => covered.has(i.storageId)),
            removedHere,
          ).items;
          const items = mergeStorageItems(state.catalog.items, listed, covered);
          const camera: CameraDetails = { ...state.camera, storages };
          let storageScope = state.storageScope;
          if (typeof storageScope === "number" && !storages.some((st) => st.id === storageScope)) {
            storageScope = defaultScope(storages);
          }
          const stillLoading = loads.size > 0;
          set({
            camera,
            storageScope,
            catalog: {
              status: stillLoading ? "loading" : "ready",
              items,
              fileCount: countFiles(items),
              progress: stillLoading ? summariseProgress(storageProgress.values()) : null,
              error: null,
              loadedHidden:
                hidden === undefined
                  ? state.catalog.loadedHidden
                  : [...new Set([...state.catalog.loadedHidden, hidden])],
              loadedOnce: true,
              copied: withHandles(state.catalog.copied, result.copied ?? []),
              stillNew: state.catalog.stillNew,
            },
          });
          syncSelection();
        } catch (err) {
          const e = asApiError(err);
          if (!finish() || e.kind === "disconnected" || !get().camera) return;
          const stillLoading = loads.size > 0;
          set({
            catalog: {
              ...get().catalog,
              status: stillLoading ? "loading" : "error",
              error: e,
              progress: stillLoading ? summariseProgress(storageProgress.values()) : null,
            },
          });
        }
      },

      async refresh() {
        const s = get();
        if (!s.camera || isTransferRunning(s.transfer) || s.deleting || s.catalog.status === "loading") return;
        try {
          const details = await guarded(() => backend.cameraDetails());
          if (!details) {
            actions.cameraGone("The camera is no longer connected.");
            return;
          }
          if (get().camera) set({ camera: details });
        } catch {
          return;
        }
        const scope = get().storageScope;
        const st = typeof scope === "number" ? get().camera?.storages.find((x) => x.id === scope) : undefined;
        await actions.loadCatalog(st && !st.isMedia ? { hiddenStorageId: st.id } : {});
      },

      setStorageScope(scope) {
        const s = get();
        if (s.storageScope === scope) return;
        set({ storageScope: scope });
        syncSelection();
        if (typeof scope === "number") {
          const st = s.camera?.storages.find((x) => x.id === scope);
          if (st && !st.isMedia && !s.catalog.loadedHidden.includes(scope)) {
            void actions.loadCatalog({ hiddenStorageId: scope });
          }
        }
      },

      setKindFilter(filter) {
        if (get().kindFilter === filter) return;
        set({ kindFilter: filter });
        syncSelection();
      },

      setNewOnly(on) {
        if (get().newOnly === on) return;
        set({ newOnly: on });
        syncSelection();
      },

      clearFilters() {
        set({ kindFilter: "all", newOnly: false });
        syncSelection();
      },

      setSortOrder(order) {
        if (get().settings.sortOrder === order) return;
        void actions.updateSettings({ sortOrder: order });
      },

      setThumbnailSize(px) {
        const size = Math.min(THUMBNAIL_SIZE_MAX, Math.max(THUMBNAIL_SIZE_MIN, Math.round(px)));
        const s = get();
        if (s.settings.thumbnailSize === size) return;
        set({ settings: { ...s.settings, thumbnailSize: size } });
        if (sizeTimer) clearTimeout(sizeTimer);
        // Save once the slider settles; a failed save keeps the size for this session.
        sizeTimer = setTimeout(() => {
          sizeTimer = null;
          void saveWithToken(get().settings, get().settings);
        }, debounceMs);
      },

      clickItem(id, mods) {
        const state = get();
        const view = selectView(state);
        const selection = applyClick(state.selection, id, mods, view.order, view.indexById);
        if (selection !== state.selection) set({ selection });
      },

      toggleItem(id) {
        const state = get();
        if (!selectView(state).indexById.has(id)) return;
        set({ selection: toggleOne(state.selection, id) });
      },

      selectAll() {
        const state = get();
        const view = selectView(state);
        set({ selection: selectAll(state.selection, view.order) });
      },

      clearSelection() {
        const state = get();
        const next = clearSelection(state.selection);
        if (next !== state.selection) set({ selection: next });
      },

      setGroupSelected(ids, on) {
        const state = get();
        const view = selectView(state);
        set({ selection: setMany(state.selection, ids.filter((id) => view.indexById.has(id)), on) });
      },

      moveFocus(direction, extend) {
        const state = get();
        const view = selectView(state);
        if (view.order.length === 0) return;
        const focus = state.selection.focusId;
        const current = focus !== null ? (view.indexById.get(focus) ?? -1) : -1;
        const rows = buildRows(view.groups, state.gridColumns);
        const target = navigate(rows, view.order.length, current, direction, state.gridPageRows);
        if (target < 0) return;
        const targetId = view.order[target];
        const selection: SelectionState = moveTo(state.selection, targetId, extend, view.order, view.indexById);
        set({ selection, focusRequest: { id: targetId, seq: ++focusSeq } });
      },

      focusItem(id) {
        const state = get();
        if (!selectView(state).indexById.has(id)) return;
        set({ selection: { ...state.selection, focusId: id }, focusRequest: { id, seq: ++focusSeq } });
      },

      setGridMetrics(columns, pageRows) {
        const s = get();
        if (s.gridColumns !== columns || s.gridPageRows !== pageRows) set({ gridColumns: columns, gridPageRows: pageRows });
      },

      async startTransfer(mode, itemIds, opts = {}) {
        const s = get();
        if (!s.camera) return;
        if (isTransferRunning(s.transfer)) {
          actions.toast({ message: "A transfer is already running. Wait for it to finish first." });
          return;
        }
        if (isUpdating(s.update)) {
          actions.toast({ message: UPDATING_MESSAGE });
          return;
        }
        if (s.deleting) return;
        if (mode === "move" && !s.camera.capabilities.canDelete) {
          // A camera that only allows copying isn't offered Move: explain that instead.
          actions.showCopyOnlyNote();
          return;
        }
        if (!s.settings.destinationDir) {
          actions.toast({ tone: "error", message: "Choose a destination folder in Settings first." });
          return;
        }
        const items = resolveItems(itemIds);
        const handles = expandHandles(items);
        if (handles.length === 0) return;
        const token = ++transferToken;
        const transfer: TransferState = {
          token,
          jobId: null,
          mode,
          status: "starting",
          itemIds: items.map((i) => i.id),
          itemCount: items.length,
          fileCount: handles.length,
          bytesTotal: totalBytes(items),
          bytesDone: 0,
          fileIndex: 0,
          currentFile: null,
          startedAt: now(),
          samples: [],
          done: { copied: 0, moved: 0, skipped: 0, copiedNotDeleted: 0, failed: 0 },
          conflict: s.settings.conflictPolicy,
          notes: [],
          onComputer: [],
          cancelRequested: false,
          outcome: null,
          error: null,
        };
        set({ transfer });
        try {
          const jobId = await guarded(() =>
            backend.startTransfer(
              {
                handles,
                mode,
                destinationDir: s.settings.destinationDir,
                layout: s.settings.folderLayout,
                conflict: s.settings.conflictPolicy,
                ignoreFreeSpace: opts.ignoreFreeSpace === true,
              },
              (e) => handleTransferEvent(token, e),
            ),
          );
          const t = get().transfer;
          if (!t || t.token !== token) return;
          if (t.jobId === null) set({ transfer: { ...t, jobId } });
          if (t.cancelRequested && t.status !== "finished") await backend.cancelTransfer(jobId);
        } catch (err) {
          const t = get().transfer;
          if (!t || t.token !== token) return;
          set({ transfer: { ...t, status: "failed", error: asApiError(err) } });
        }
      },

      async transferAnyway() {
        const t = get().transfer;
        if (t?.status !== "failed" || t.error?.kind !== "diskFull") return;
        await actions.startTransfer(t.mode, t.itemIds, { ignoreFreeSpace: true });
      },

      async cancelTransfer() {
        const t = get().transfer;
        if (!t || !isTransferRunning(t) || t.status === "cancelling") return;
        set({ transfer: { ...t, status: "cancelling", cancelRequested: true } });
        if (t.jobId) {
          try {
            await backend.cancelTransfer(t.jobId);
          } catch (err) {
            const e = asApiError(err);
            actions.toast({ tone: "error", message: "Couldn't cancel the transfer.", description: e.detail ?? e.message });
          }
        }
      },

      dismissTransfer() {
        const t = get().transfer;
        if (t && !isTransferRunning(t)) set({ transfer: null });
      },

      requestDelete(itemIds) {
        const s = get();
        if (!s.camera) return;
        if (!s.camera.capabilities.canDelete) {
          // Nothing to refuse: a camera that only allows copying never deletes over USB.
          actions.showCopyOnlyNote();
          return;
        }
        if (s.deleting || isTransferRunning(s.transfer)) return;
        if (isUpdating(s.update)) {
          actions.toast({ message: UPDATING_MESSAGE });
          return;
        }
        const items = resolveItems(itemIds);
        if (items.length === 0) return;
        if (s.settings.confirmDelete) {
          set({ pendingDelete: { itemIds: items.map((i) => i.id) } });
          return;
        }
        void performDelete(items.map((i) => i.id));
      },

      deleteCurrent() {
        const ids = currentIds();
        if (ids.length) actions.requestDelete(ids);
      },

      async confirmDelete(dontAskAgain) {
        const pending = get().pendingDelete;
        if (!pending) return;
        set({ pendingDelete: null });
        if (dontAskAgain) void actions.updateSettings({ confirmDelete: false });
        if (isUpdating(get().update)) {
          actions.toast({ message: UPDATING_MESSAGE });
          return;
        }
        await performDelete(pending.itemIds);
      },

      cancelDelete() {
        set({ pendingDelete: null });
      },

      async saveSettings(next) {
        return saveWithToken(next, get().settings);
      },

      async updateSettings(partial) {
        const current = get().settings;
        return saveWithToken({ ...current, ...partial }, current);
      },

      async pickDestination() {
        const s = get();
        try {
          const picked = await backend.pickFolder(s.settings.destinationDir || undefined);
          if (picked && picked !== get().settings.destinationDir) await actions.updateSettings({ destinationDir: picked });
        } catch (err) {
          const e = asApiError(err);
          actions.toast({ tone: "error", message: "Couldn't open the folder picker.", description: e.detail ?? e.message });
        }
      },

      openViewer(itemId) {
        const state = get();
        const view = selectView(state);
        const id =
          itemId ??
          (state.selection.focusId && view.indexById.has(state.selection.focusId) ? state.selection.focusId : null) ??
          selectedVisible(state, view)[0]?.id ??
          view.order[0];
        if (!id) return;
        const index = view.indexById.get(id);
        if (index === undefined) return;
        // A photo selected only because it was clicked (or reached with the arrow keys) to open
        // the viewer isn't one the person chose: the viewer starts with nothing selected, so
        // the photos selected there are exactly the ones picked out there.
        const sel = state.selection;
        const selection: SelectionState = sel.followsFocus ? { selected: new Set(), anchorId: sel.anchorId, focusId: sel.focusId } : sel;
        set({ viewer: { itemId: id, index }, selection });
      },

      closeViewer() {
        const v = get().viewer;
        if (!v) return;
        // Leave the grid on what the viewer was showing, with the selection made there. With
        // nothing selected, the photo shown becomes the selection, as in Finder's Quick Look.
        const state = get();
        const view = selectView(state);
        if (!view.indexById.has(v.itemId)) {
          set({ viewer: null });
          settleCopied();
          return;
        }
        const selection =
          state.selection.selected.size === 0
            ? moveTo(state.selection, v.itemId, false, view.order, view.indexById)
            : { ...state.selection, focusId: v.itemId };
        set({ viewer: null, selection, focusRequest: { id: v.itemId, seq: ++focusSeq } });
        settleCopied();
      },

      setViewerIndex(index) {
        const view = selectView(get());
        if (view.order.length === 0) {
          set({ viewer: null });
          settleCopied();
          return;
        }
        const i = Math.min(view.order.length - 1, Math.max(0, index));
        set({ viewer: { itemId: view.order[i], index: i } });
      },

      cropSaved(_itemId, result) {
        actions.toast({
          tone: "success",
          message: `Saved ${baseName(result.path)} to ${shortenPath(dirName(result.path))}`,
          action: { label: revealLabel, run: () => void actions.revealPath(result.path) },
          durationMs: 7000,
        });
        if (result.deleted.length) {
          applyRemoval(result.deleted);
          void refreshDetailsQuietly();
        }
        if (result.deleteFailures.length) {
          actions.toast({
            tone: "error",
            message: "The crop was saved, but the original couldn't be deleted.",
            description: failureSummary(result.deleteFailures),
          });
        }
      },

      openDialog(name) {
        set({ dialog: name });
      },

      closeDialog() {
        set({ dialog: null });
      },

      showCopyOnlyNote() {
        const s = get();
        if (!s.camera || s.camera.capabilities.canDelete || s.copyOnlyNote) return;
        set({ copyOnlyNote: true });
      },

      dismissCopyOnlyNote() {
        const s = get();
        if (!s.copyOnlyNote) return;
        set({ copyOnlyNote: false });
        if (!s.camera) return;
        const key = copyOnlyCameraKey(s.camera.summary);
        copyOnlyDismissed.add(key);
        rememberCopyOnlyNoteDismissed(storage, key);
      },

      toast(t: NewToast) {
        const id = ++toastSeq;
        const toast: Toast = {
          id,
          message: t.message,
          description: t.description,
          tone: t.tone ?? "info",
          action: t.action,
          durationMs: t.durationMs ?? (t.action ? 7000 : t.tone === "error" ? 6500 : 4000),
        };
        set({ toasts: [...get().toasts, toast].slice(-MAX_TOASTS) });
        return id;
      },

      dismissToast(id) {
        const toasts = get().toasts;
        if (toasts.some((t) => t.id === id)) set({ toasts: toasts.filter((t) => t.id !== id) });
      },

      async revealPath(path) {
        try {
          await backend.revealPath(path);
        } catch (err) {
          const e = asApiError(err);
          actions.toast({ tone: "error", message: "Couldn't open that folder.", description: e.detail ?? e.message });
        }
      },

      async checkForUpdates(manual) {
        const u = get().update;
        if (!u.info || u.info.updatesOff !== null) return;
        if (u.check === "checking" || isUpdating(u) || u.install === "installed") return;
        setUpdate({ check: "checking", checkError: null });
        rememberUpdateCheck(storage, now());
        try {
          const found = await backend.checkForUpdate();
          if (!found) {
            setUpdate({ check: manual ? "upToDate" : "idle", available: null, install: "idle", installError: null, prompt: false });
            return;
          }
          setUpdate({
            check: "idle",
            available: found,
            install: "idle",
            installError: null,
            downloaded: 0,
            total: null,
            // Settings shows what it found itself; the daily check brings up the prompt.
            prompt: manual ? get().update.prompt : true,
          });
        } catch (err) {
          const e = asApiError(err);
          logUpdateProblem("check", e);
          setUpdate(manual ? { check: "failed", checkError: e } : { check: "idle" });
        }
      },

      async installUpdate() {
        const u = get().update;
        if (!u.available || u.check === "checking" || isUpdating(u) || u.install === "installed") return;
        const busy = updateBlocker(get());
        if (busy) {
          actions.toast({ message: `Wait for the ${busy} to finish, then update.` });
          return;
        }
        setUpdate({ install: "downloading", downloaded: 0, total: null, installError: null, prompt: true });
        try {
          await backend.installUpdate((e) => {
            const cur = get().update;
            if (cur.install !== "downloading") return;
            if (e.event === "started") {
              setUpdate({ total: e.contentLength !== null && e.contentLength > 0 ? e.contentLength : null });
            } else if (e.event === "progress") {
              setUpdate({ downloaded: cur.downloaded + e.chunkLength });
            } else {
              setUpdate({ install: "installing" });
            }
          });
        } catch (err) {
          const e = asApiError(err);
          logUpdateProblem("install", e);
          setUpdate({ install: "failed", installError: e, prompt: true });
          return;
        }
        await relaunchForUpdate();
      },

      async restartForUpdate() {
        if (get().update.install !== "installed") return;
        const busy = updateBlocker(get());
        if (busy) {
          actions.toast({ message: `Wait for the ${busy} to finish, then restart.` });
          return;
        }
        await relaunchForUpdate();
      },

      dismissUpdate() {
        const u = get().update;
        if (u.prompt && !isUpdating(u)) setUpdate({ prompt: false });
      },
    };

    const performDelete = async (itemIds: string[]) => {
      const items = resolveItems(itemIds);
      const handles = expandHandles(items);
      if (handles.length === 0) return;
      set({ deleting: true });
      try {
        const outcome = await guarded(() => backend.deleteFiles(handles));
        const { removed } = applyRemoval(outcome.deleted);
        if (outcome.failed.length === 0) {
          actions.toast({ tone: "success", message: `Deleted ${describeItems(removed.length ? removed : items)} from the camera` });
        } else {
          const lead = removed.length
            ? `Deleted ${describeItems(removed)}, but ${plural(outcome.failed.length, "file")} couldn't be deleted.`
            : `Couldn't delete ${plural(outcome.failed.length, "file")}.`;
          actions.toast({ tone: "error", message: lead, description: failureSummary(outcome.failed) });
        }
      } catch (err) {
        const e = err as ApiError;
        if (e.kind !== "disconnected") {
          actions.toast({ tone: "error", message: e.message, description: e.detail ?? undefined });
        }
      } finally {
        set({ deleting: false });
        void refreshDetailsQuietly();
      }
    };

    return {
      settings: DEFAULT_SETTINGS,
      settingsLoaded: false,
      cameras: [],
      camerasLoaded: false,
      suppressAutoConnect: new Set(),
      connectingId: null,
      connectError: null,
      waitingFor: null,
      camera: null,
      catalog: EMPTY_CATALOG,
      storageScope: "all",
      kindFilter: "all",
      newOnly: false,
      selection: EMPTY_SELECTION,
      gridColumns: 1,
      gridPageRows: 5,
      focusRequest: null,
      transfer: null,
      deleting: false,
      pendingDelete: null,
      viewer: null,
      dialog: null,
      toasts: [],
      copyOnlyNote: false,
      update: EMPTY_UPDATE,
      actions,
    };
  });
}
