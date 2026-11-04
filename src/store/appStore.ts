import { createStore, type StoreApi } from "zustand/vanilla";

import type { AppInfo, Backend, UpdateStage } from "../lib/backend/types";
import { asApiError } from "../lib/errors";
import { formatNumber, plural } from "../lib/format";
import { baseName, dirName, shortenPath } from "../lib/paths";
import { revealLabel } from "../lib/platform";
import {
  DEMO_CAMERA_ID,
  type ApiError,
  type CameraDetails,
  type FileFailure,
  type PhotoItem,
  type Settings,
  type StorageSummary,
  type TransferEvent,
} from "../lib/types";
import { describeItems, expandHandles, mergeStorageItems, removeHandles, totalBytes } from "./logic/items";
import { navigate, buildRows } from "./logic/layout";
import {
  applyMark,
  browserStorage,
  fileMarkKey,
  forgetMarks,
  itemMarkKeys,
  loadMarks,
  markScope,
  pruneMarks,
  saveMarks,
  type KeyValueStorage,
} from "./logic/marks";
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
} from "./types";
import { mediaStorageIds, selectView, selectedVisible } from "./view";

/** Settings::default() before the real ones load (the destination is filled in by the backend). */
export const DEFAULT_SETTINGS: Settings = {
  destinationDir: "",
  folderLayout: "byDate",
  conflictPolicy: "skipIdentical",
  pairRawJpeg: true,
  confirmDelete: true,
  cropQuality: 92,
  cropSuffix: "_crop",
  showHiddenStorages: false,
  thumbnailSize: 168,
  sortOrder: "newestFirst",
  theme: "system",
  autoReleaseSystemHold: false,
  cacheLimitMb: 2048,
};

const EMPTY_CATALOG: CatalogState = {
  status: "idle",
  items: [],
  fileCount: 0,
  progress: null,
  error: null,
  loadedHidden: [],
  loadedOnce: false,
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

/** `camera-disconnected` reason when the camera left the USB bus (`REASON_UNPLUGGED` in Rust). */
export const REASON_UNPLUGGED = "unplugged";

/** The sentence a `camera-disconnected` reason stands for. Other reasons are sentences already. */
export function disconnectReason(reason: string | undefined): string | undefined {
  if (reason === REASON_UNPLUGGED) return "The camera was unplugged.";
  return reason?.trim() ? reason : undefined;
}

export interface StoreOptions {
  /** Where marks persist; defaults to localStorage. */
  storage?: KeyValueStorage | null;
  /** Debounce for the thumbnail size slider, in ms. */
  settingsDebounceMs?: number;
  /** How long the daily check for updates waits after launch, in ms. */
  updateCheckDelayMs?: number;
  now?: () => number;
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
  const now = options.now ?? (() => Date.now());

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
   * Handles deleted or moved since the latest catalogue load started. The camera may have
   * listed them before they went, so they are kept out of what that load brings back.
   */
  let removedDuringLoad = new Set<number>();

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

    const persistMarks = (marks: AppState["marks"]) => saveMarks(storage, marks);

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
     * Drop handles that left the camera from the grid, the selection and the marks. When the
     * focused photo went, the focus (and a single selection) moves to the photo that took its
     * place, so culling can carry on from the keyboard.
     */
    const applyRemoval = (handles: readonly number[]) => {
      if (handles.length === 0) return { removed: [] as PhotoItem[] };
      for (const handle of handles) removedDuringLoad.add(handle);
      const state = get();
      const result = removeHandles(state.catalog.items, handles);
      if (!result.changed) return { removed: result.removed };
      const beforeView = selectView(state);
      const focusIndex = state.selection.focusId ? beforeView.indexById.get(state.selection.focusId) : undefined;
      const singleSelection = state.selection.selected.size === 1 && state.selection.focusId !== null && state.selection.selected.has(state.selection.focusId);
      const camera = state.camera;
      let marks = state.marks;
      if (camera) {
        // The marks of the files that went; the files left of a shot keep theirs.
        const scope = markScope(camera.summary);
        const gone = new Set(handles);
        const keys = state.catalog.items.flatMap((i) => i.files.filter((f) => gone.has(f.handle)).map((f) => fileMarkKey(scope, f)));
        marks = forgetMarks(marks, keys);
      }
      set({
        catalog: { ...state.catalog, items: result.items, fileCount: result.items.reduce((n, i) => n + i.files.length, 0) },
        marks,
      });
      if (marks !== state.marks) persistMarks(marks);
      syncSelection(result.renamed);
      const after = get();
      const afterView = selectView(after);
      if (focusIndex !== undefined && after.selection.focusId === null && afterView.order.length > 0) {
        const nextId = afterView.order[Math.min(focusIndex, afterView.order.length - 1)];
        const selection: SelectionState =
          singleSelection && after.selection.selected.size === 0
            ? { selected: new Set([nextId]), anchorId: nextId, focusId: nextId }
            : { ...after.selection, focusId: nextId };
        // Don't pull DOM focus into the grid from under the viewer or a dialog.
        const quiet = after.viewer !== null || after.dialog !== null;
        set({ selection, focusRequest: quiet ? after.focusRequest : { id: nextId, seq: ++focusSeq } });
      }
      return { removed: result.removed };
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
      if (!autoConnect || s.camera || s.connectingId || isTransferRunning(s.transfer)) return;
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
            catalog: { ...EMPTY_CATALOG, status: "loading" },
            storageScope: defaultScope(existing.storages),
            selection: EMPTY_SELECTION,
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
        if (arrived.length) maybeAutoConnect(arrived);
      },

      async connect(id, opts = {}) {
        const s = get();
        if (s.connectingId || isTransferRunning(s.transfer)) return;
        const release = opts.release === true || s.settings.autoReleaseSystemHold;
        set({ connectingId: id, connectError: null });
        try {
          const details = await backend.connectCamera(id, release);
          const suppress = new Set(get().suppressAutoConnect);
          suppress.delete(id);
          set({
            camera: details,
            connectingId: null,
            connectError: null,
            suppressAutoConnect: suppress,
            catalog: { ...EMPTY_CATALOG, status: "loading" },
            storageScope: defaultScope(details.storages),
            kindFilter: "all",
            markFilter: "all",
            selection: EMPTY_SELECTION,
            viewer: null,
            pendingDelete: null,
            focusRequest: null,
          });
          await actions.loadCatalog();
        } catch (err) {
          set({ connectingId: null, connectError: { cameraId: id, error: asApiError(err), auto: opts.auto === true } });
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
        loadToken += 1;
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
        loadToken += 1;
        set({
          camera: null,
          catalog: EMPTY_CATALOG,
          selection: EMPTY_SELECTION,
          viewer: null,
          pendingDelete: null,
          focusRequest: null,
          deleting: false,
          dialog: s.dialog === "shortcuts" ? null : s.dialog,
        });
        actions.toast({ tone: "error", message: "Camera disconnected", description: reason });
      },

      async loadCatalog(opts = {}) {
        const s = get();
        if (!s.camera) return;
        const token = ++loadToken;
        const removedHere = new Set<number>();
        removedDuringLoad = removedHere;
        const session = s.camera.session;
        const hidden = opts.hiddenStorageId;
        set({ catalog: { ...s.catalog, status: "loading", error: null, progress: { scanned: 0, currentFolder: null } } });

        const scannedBy = new Map<number, number>();
        let lastSet = 0;
        const onProgress = (p: { storageId: number; scanned: number; currentFolder: string | null }) => {
          if (token !== loadToken) return;
          scannedBy.set(p.storageId, p.scanned);
          const t = now();
          if (t - lastSet < 80) return;
          lastSet = t;
          let scanned = 0;
          for (const n of scannedBy.values()) scanned += n;
          set({ catalog: { ...get().catalog, progress: { scanned, currentFolder: p.currentFolder } } });
        };

        try {
          const result = await guarded(() => backend.loadCatalog(hidden === undefined ? [] : [hidden], onProgress));
          const state = get();
          if (token !== loadToken || !state.camera || state.camera.session !== session) return;
          const storages = result.storages.length ? result.storages : state.camera.storages;
          const covered =
            hidden === undefined
              ? new Set([...mediaStorageIds(state.camera.storages), ...mediaStorageIds(storages)])
              : new Set([hidden]);
          // Photos deleted or moved while the camera was being read stay gone.
          const listed = removeHandles(result.items, removedHere).items;
          const items = mergeStorageItems(state.catalog.items, listed, covered);
          const camera: CameraDetails = { ...state.camera, storages };
          // Forget marks of files that are no longer on the storages just listed.
          const scope = markScope(camera.summary);
          const present = new Set(listed.flatMap((i) => itemMarkKeys(scope, i)));
          const marks = pruneMarks(state.marks, scope, covered, present);
          let storageScope = state.storageScope;
          if (typeof storageScope === "number" && !storages.some((st) => st.id === storageScope)) {
            storageScope = defaultScope(storages);
          }
          set({
            camera,
            storageScope,
            marks,
            catalog: {
              status: "ready",
              items,
              fileCount: items.reduce((n, i) => n + i.files.length, 0),
              progress: null,
              error: null,
              loadedHidden:
                hidden === undefined
                  ? state.catalog.loadedHidden
                  : [...new Set([...state.catalog.loadedHidden, hidden])],
              loadedOnce: true,
            },
          });
          if (marks !== state.marks) persistMarks(marks);
          syncSelection();
        } catch (err) {
          const e = asApiError(err);
          if (token !== loadToken || e.kind === "disconnected" || !get().camera) return;
          set({ catalog: { ...get().catalog, status: "error", error: e, progress: null } });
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

      setMarkFilter(filter) {
        if (get().markFilter === filter) return;
        set({ markFilter: filter });
        syncSelection();
      },

      setSortOrder(order) {
        if (get().settings.sortOrder === order) return;
        void actions.updateSettings({ sortOrder: order });
      },

      setThumbnailSize(px) {
        const size = Math.min(400, Math.max(96, Math.round(px)));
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

      setMark(itemIds, mark) {
        const state = get();
        if (!state.camera) return;
        const view = selectView(state);
        const keys = itemIds.flatMap((id) => view.keysById.get(id) ?? []);
        const marks = applyMark(state.marks, keys, mark);
        if (marks === state.marks) return;
        set({ marks });
        persistMarks(marks);
        syncSelection();
      },

      markCurrent(mark) {
        const ids = currentIds();
        if (ids.length) actions.setMark(ids, mark);
      },

      async startTransfer(mode, itemIds) {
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
          actions.toast({ message: "This camera can't delete files over USB, so photos can only be copied." });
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
          actions.toast({ message: "This camera can't delete files over USB." });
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
        set({ viewer: { itemId: id, index } });
      },

      closeViewer() {
        const v = get().viewer;
        if (!v) return;
        // Leave the grid on what the viewer was showing. A single selection follows the viewer
        // (as in Finder's Quick Look); a larger selection is kept and only the focus moves.
        const state = get();
        const view = selectView(state);
        if (!view.indexById.has(v.itemId)) {
          set({ viewer: null });
          return;
        }
        const selection =
          state.selection.selected.size <= 1
            ? moveTo(state.selection, v.itemId, false, view.order, view.indexById)
            : { ...state.selection, focusId: v.itemId };
        set({ viewer: null, selection, focusRequest: { id: v.itemId, seq: ++focusSeq } });
      },

      setViewerIndex(index) {
        const view = selectView(get());
        if (view.order.length === 0) {
          set({ viewer: null });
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
      camera: null,
      catalog: EMPTY_CATALOG,
      storageScope: "all",
      kindFilter: "all",
      markFilter: "all",
      selection: EMPTY_SELECTION,
      gridColumns: 1,
      gridPageRows: 5,
      focusRequest: null,
      marks: loadMarks(storage),
      transfer: null,
      deleting: false,
      pendingDelete: null,
      viewer: null,
      dialog: null,
      toasts: [],
      update: EMPTY_UPDATE,
      actions,
    };
  });
}
