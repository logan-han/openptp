import { describe, expect, it, vi } from "vitest";

import { createMockBackend, type MockBackend, type MockSwitch } from "../lib/backend/mock";
import type { Backend } from "../lib/backend/types";
import { revealLabel } from "../lib/platform";
import { INTERNAL_STORAGE_ID, SD_STORAGE_ID } from "../lib/backend/mockData";
import { DEMO_CAMERA_ID, type Catalog, type CatalogProgress, type FileFailure } from "../lib/types";
import { memoryStorage } from "../test/fixtures";
import { EARLY_DROP_MS, createAppStore, disconnectReason, failureSummary, type StoreOptions } from "./appStore";
import { COPY_ONLY_DISMISSED_KEY } from "./logic/copyOnly";
import { isCopied } from "./logic/items";
import { summariseTransfer } from "./logic/transfer";
import type { AppState } from "./types";
import { selectView } from "./view";

function setup(switches: MockSwitch[] = [], storage = memoryStorage(), options: StoreOptions = {}) {
  const backend: MockBackend = createMockBackend({ switches, latencyScale: 0, platform: "macos" });
  return withBackend(backend, storage, options);
}

/** A store on `backend`, with a clock that `later` moves on. */
function withBackend<B extends Backend>(backend: B, storage = memoryStorage(), options: StoreOptions = {}) {
  const clock = { offset: 0 };
  const store = createAppStore(backend, { storage, settingsDebounceMs: 0, now: () => Date.now() + clock.offset, ...options });
  const state = () => store.getState();
  const a = () => store.getState().actions;
  const later = (ms: number) => {
    clock.offset += ms;
  };
  return { backend, store, state, a, storage, later };
}

async function connected(switches: MockSwitch[] = [], storage = memoryStorage(), options: StoreOptions = {}) {
  const ctx = setup(switches, storage, options);
  ctx.a().attachBackendEvents();
  await ctx.a().init();
  await vi.waitFor(() => expect(ctx.state().catalog.status).toBe("ready"));
  return ctx;
}

/**
 * The mock backend, with each catalogue load held until the test lets it finish: its progress
 * goes through, its answer waits for `finish()`.
 */
function heldBackend(switches: MockSwitch[] = []) {
  const base = createMockBackend({ switches, latencyScale: 0, platform: "macos" });
  const waiting: (() => void)[] = [];
  let hold = false;
  const loads: { progress: CatalogProgress[]; answered: boolean }[] = [];
  const backend: Backend & { controls: MockBackend["controls"] } = {
    ...base,
    async loadCatalog(ids, onProgress): Promise<Catalog> {
      const load = { progress: [] as CatalogProgress[], answered: false };
      loads.push(load);
      const listing = await base.loadCatalog(ids, (p) => {
        load.progress.push(p);
        onProgress(p);
      });
      if (hold) await new Promise<void>((resolve) => waiting.push(resolve));
      load.answered = true;
      return listing;
    },
  };
  return {
    backend,
    loads,
    /** Hold the answers of the loads from now on. */
    holdAnswers() {
      hold = true;
    },
    /** Let the oldest answer held back through. */
    answerNext() {
      waiting.shift()?.();
    },
    /** Let every answer through, from now on too. */
    finish() {
      hold = false;
      for (const release of waiting.splice(0)) release();
    },
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

const view = (s: AppState) => selectView(s);

describe("connecting", () => {
  it("auto-connects to the only camera at startup and loads the catalogue", async () => {
    const { state } = await connected();
    expect(state().camera?.summary.model).toBe("Example Camera X1");
    expect(state().catalog.items).toHaveLength(150);
    expect(state().storageScope).toBe("all");
    expect(view(state()).visible).toHaveLength(150);
  });

  it("shows the exclusive access error, then connects after releasing", async () => {
    const { state, a } = setup(["exclusive"]);
    await a().init();
    await vi.waitFor(() => expect(state().connectError?.error.kind).toBe("exclusiveAccess"));
    expect(state().connectError?.auto).toBe(true);
    await a().connect(state().connectError!.cameraId, { release: true });
    expect(state().camera).not.toBeNull();
    expect(state().connectError).toBeNull();
  });

  it("releases automatically when the setting is on", async () => {
    const { state, a, backend } = setup(["exclusive"]);
    await backend.saveSettings({ ...(await backend.getSettings()), autoReleaseSystemHold: true });
    await a().init();
    await vi.waitFor(() => expect(state().camera).not.toBeNull());
  });

  it("waits for a camera, then auto-connects when one is plugged in", async () => {
    const { state, a, backend } = setup(["nocamera"]);
    a().attachBackendEvents();
    await a().init();
    expect(state().camera).toBeNull();
    expect(state().camerasLoaded).toBe(true);
    backend.controls.plug();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
  });

  it("does not auto-connect again after a manual disconnect, until the camera is re-plugged", async () => {
    const { state, a, backend } = await connected();
    await a().disconnect();
    expect(state().camera).toBeNull();
    // A second camera makes two to choose from; once it's gone, the first was still left on purpose.
    backend.controls.plug("other");
    await new Promise((r) => setTimeout(r, 10));
    expect(state().connectingId).toBeNull();
    backend.controls.unplug("other");
    await new Promise((r) => setTimeout(r, 10));
    expect(state().connectingId).toBeNull();
    expect(state().camera).toBeNull();
    backend.controls.unplug("main");
    backend.controls.plug("main");
    await vi.waitFor(() => expect(state().camera).not.toBeNull());
  });

  it("auto-connects to whichever camera is the only one", async () => {
    const { state, a, backend } = setup(["nocamera"]);
    a().attachBackendEvents();
    await a().init();
    backend.controls.plug("other");
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().camera?.summary.model).toBe("Camera (1d6b:0104)");
  });

  it("leaves the choice to the person when more than one camera is plugged in", async () => {
    const { state, a, backend } = setup();
    backend.controls.plug("other");
    a().attachBackendEvents();
    await a().init();
    await new Promise((r) => setTimeout(r, 10));
    expect(state().cameras).toHaveLength(2);
    expect(state().connectingId).toBeNull();
    expect(state().camera).toBeNull();
  });

  it("goes back to the connect screen when the camera is unplugged, and connects again when it's back", async () => {
    const { state, backend, later } = await connected();
    const first = view(state()).visible[0];
    later(EARLY_DROP_MS + 1);
    backend.controls.unplug();
    expect(state().camera).toBeNull();
    expect(state().waitingFor).toBeNull();
    expect(state().toasts.at(-1)?.message).toBe("Camera disconnected");
    backend.controls.plug();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(view(state()).visible.some((i) => i.baseName === first.baseName)).toBe(true);
  });

  it("says in words that the camera was unplugged", async () => {
    const { state, backend, later } = await connected();
    later(EARLY_DROP_MS + 1);
    // The backend's event carries the "unplugged" token, as the Rust side sends it.
    backend.controls.unplug();
    expect(state().toasts.at(-1)).toMatchObject({ message: "Camera disconnected", description: "The camera was unplugged." });
    expect(disconnectReason("unplugged")).toBe("The camera was unplugged.");
    expect(disconnectReason("The camera stopped responding.")).toBe("The camera stopped responding.");
    expect(disconnectReason("  ")).toBeUndefined();
  });

  it("never connects on its own once the self-test has said so, at startup or on plug-in", async () => {
    const atStartup = setup();
    atStartup.a().stopAutoConnect();
    await atStartup.a().init();
    await new Promise((r) => setTimeout(r, 10));
    expect(atStartup.state().connectingId).toBeNull();
    expect(atStartup.state().camera).toBeNull();

    const later = setup(["nocamera"]);
    later.a().attachBackendEvents();
    later.a().stopAutoConnect();
    await later.a().init();
    later.backend.controls.plug();
    await new Promise((r) => setTimeout(r, 10));
    expect(later.state().connectingId).toBeNull();
    expect(later.state().camera).toBeNull();
    expect(later.backend.controls.isConnected()).toBe(false);
  });

  it("connects to the demo camera", async () => {
    const { state, a } = setup(["nocamera"]);
    await a().init();
    await a().connectDemo();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().camera?.summary.id).toBe(DEMO_CAMERA_ID);
  });
});

describe("filters and sorting", () => {
  it("filters by kind with counts", async () => {
    const { state, a } = await connected();
    const counts = view(state()).kindCounts;
    expect(counts.all).toBe(150);
    expect(counts.video).toBe(3);
    a().setKindFilter("video");
    expect(view(state()).visible).toHaveLength(3);
    expect(view(state()).kindCounts.all).toBe(150);
    a().setKindFilter("all");
    expect(view(state()).visible).toHaveLength(150);
  });

  it("scopes to one storage", async () => {
    const { state, a } = await connected();
    a().setStorageScope(SD_STORAGE_ID);
    expect(view(state()).visible.every((i) => i.storageId === SD_STORAGE_ID)).toBe(true);
    expect(view(state()).visible).toHaveLength(30);
  });

  it("sorts and persists the order", async () => {
    const { state, a, backend } = await connected();
    a().setSortOrder("oldestFirst");
    const v = view(state());
    expect(v.visible[0].capturedAt! < v.visible[v.visible.length - 1].capturedAt!).toBe(true);
    await vi.waitFor(async () => expect((await backend.getSettings()).sortOrder).toBe("oldestFirst"));
    a().setSortOrder("name");
    expect(view(state()).groups[0].title).toBe("Internal memory · DCIM/100MEDIA");
  });

  it("reloads the catalogue when pairing changes", async () => {
    const { state, a } = await connected();
    const before = state().catalog.items.length;
    await a().updateSettings({ pairRawJpeg: false });
    await vi.waitFor(() => expect(state().catalog.items.length).toBeGreaterThan(before));
    expect(state().catalog.items.every((i) => i.files.length === 1)).toBe(true);
  });

  it("loads a hidden storage on request", async () => {
    const { state, a } = await connected();
    const hidden = state().camera!.storages.find((s) => !s.isMedia)!;
    a().setStorageScope(hidden.id);
    await vi.waitFor(() => expect(state().catalog.loadedHidden).toContain(hidden.id));
    expect(view(state()).visible.every((i) => i.storageId === hidden.id)).toBe(true);
    a().setStorageScope("all");
    expect(view(state()).visible).toHaveLength(150);
  });
});

describe("selection", () => {
  it("handles click, toggle and range in the current order", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().clickItem(order[2], { toggle: false, range: false });
    a().clickItem(order[6], { toggle: false, range: true });
    expect([...state().selection.selected]).toEqual(order.slice(2, 7));
    a().clickItem(order[10], { toggle: true, range: false });
    expect(state().selection.selected.size).toBe(6);
    a().selectAll();
    expect(state().selection.selected.size).toBe(150);
    a().clearSelection();
    expect(state().selection.selected.size).toBe(0);
  });

  it("moves with the keyboard using the grid's columns", async () => {
    const { state, a } = await connected();
    a().setGridMetrics(5, 3);
    a().moveFocus("right", false);
    const order = view(state()).order;
    expect(state().selection.focusId).toBe(order[0]);
    a().moveFocus("right", false);
    a().moveFocus("down", true);
    const focus = view(state()).indexById.get(state().selection.focusId!)!;
    expect(focus).toBeGreaterThan(1);
    expect(state().selection.selected.size).toBe(focus);
    expect(state().focusRequest?.id).toBe(state().selection.focusId);
  });

  it("drops filtered-out items from the selection", async () => {
    const { state, a } = await connected();
    const photo = view(state()).visible.find((i) => i.kind === "photo")!;
    a().clickItem(photo.id, { toggle: false, range: false });
    a().setKindFilter("video");
    expect(state().selection.selected.size).toBe(0);
  });

  it("forgets the pick and reject marks earlier versions saved", async () => {
    const storage = memoryStorage({
      "openptp.marks.v1": JSON.stringify({ "sn:0128763|65537|DCIM/100MEDIA|IMG_0071": "reject" }),
      "openptp.marks.v2": JSON.stringify({ '["sn:0128763",65537,"DCIM/100MEDIA","IMG_0071.JPG",null,1]': "reject" }),
    });
    const { state } = await connected([], storage);
    expect(storage.data.has("openptp.marks.v1")).toBe(false);
    expect(storage.data.has("openptp.marks.v2")).toBe(false);
    expect(state().selection.selected.size).toBe(0);
  });
});

describe("selecting in the viewer", () => {
  it("starts without the photo that was only clicked to open it", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().clickItem(order[2], { toggle: false, range: false });
    a().openViewer();
    expect(state().viewer?.itemId).toBe(order[2]);
    expect(state().selection.selected.size).toBe(0);
  });

  it("keeps what was selected there when it closes, with the focus on the photo shown", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().clickItem(order[0], { toggle: false, range: false });
    a().openViewer();
    a().setViewerIndex(3);
    a().toggleItem(order[3]);
    a().setViewerIndex(5);
    a().toggleItem(order[5]);
    a().setViewerIndex(6);
    a().closeViewer();
    expect([...state().selection.selected].sort()).toEqual([order[3], order[5]].sort());
    expect(state().selection.focusId).toBe(order[6]);
    expect(state().focusRequest?.id).toBe(order[6]);
    // Delete acts on what was picked out, not on the photo the viewer ended on.
    a().deleteCurrent();
    expect(state().pendingDelete?.itemIds.sort()).toEqual([order[3], order[5]].sort());
  });

  it("selects the photo shown when nothing was selected there, as Quick Look does", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().clickItem(order[0], { toggle: false, range: false });
    a().openViewer();
    a().setViewerIndex(4);
    a().toggleItem(order[4]);
    a().toggleItem(order[4]);
    a().closeViewer();
    expect([...state().selection.selected]).toEqual([order[4]]);
    expect(state().selection.followsFocus).toBe(true);
  });

  it("keeps a selection made on purpose before it opened", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().toggleItem(order[1]);
    a().openViewer(order[1]);
    expect([...state().selection.selected]).toEqual([order[1]]);
    a().setViewerIndex(2);
    a().toggleItem(order[2]);
    a().closeViewer();
    expect([...state().selection.selected].sort()).toEqual([order[1], order[2]].sort());
  });
});

describe("streaming the catalogue", () => {
  it("shows shots as they arrive, newest first, then takes the camera's listing", async () => {
    const held = heldBackend();
    held.holdAnswers();
    const { state, a } = withBackend(held.backend);
    a().attachBackendEvents();
    void a().init();
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(150));
    expect(state().catalog.status).toBe("loading");
    expect(state().catalog.loadedOnce).toBe(false);
    expect(state().catalog.progress).toMatchObject({ total: expect.any(Number) });
    // The messages carried the shots newest first.
    const streamed = held.loads[0].progress.flatMap((p) => p.newItems);
    const dates = streamed.map((i) => i.capturedAt!);
    expect([...dates].sort().reverse()).toEqual(dates);
    held.finish();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.items).toHaveLength(150);
    expect(state().catalog.progress).toBeNull();
    expect(state().catalog.loadedOnce).toBe(true);
  });

  it("lets photos be deleted while the camera is read, and the listing doesn't bring them back", async () => {
    const held = heldBackend();
    held.holdAnswers();
    const { state, a } = withBackend(held.backend);
    a().attachBackendEvents();
    void a().init();
    await vi.waitFor(() => expect(view(state()).visible.length).toBeGreaterThan(10));
    await a().updateSettings({ confirmDelete: false });
    const target = view(state()).visible.find((i) => !i.protected)!;
    a().requestDelete([target.id]);
    await vi.waitFor(() => expect(state().deleting).toBe(false));
    expect(state().toasts.at(-1)?.message).toMatch(/^Deleted /);
    held.finish();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.items.some((i) => i.files.some((f) => target.files.some((t) => t.handle === f.handle)))).toBe(false);
    expect(state().catalog.items).toHaveLength(149);
  });

  it("shows a camera that hasn't changed since its listings were saved at once, ready to work on", async () => {
    const held = heldBackend(["cached"]);
    held.holdAnswers();
    const { state, a } = withBackend(held.backend);
    a().attachBackendEvents();
    void a().init();
    // Every photo comes at once from the saved listings, before the answer.
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(150));
    expect(state().catalog.status).toBe("loading");
    const withItems = held.loads[0].progress.filter((p) => p.newItems.length > 0);
    expect(withItems.map((p) => p.fromCache)).toEqual([true, true]);
    // They are as good as photos just read: they can be worked on straight away.
    await a().updateSettings({ confirmDelete: false });
    const target = view(state()).visible.find((i) => !i.protected)!;
    a().requestDelete([target.id]);
    await vi.waitFor(() => expect(state().deleting).toBe(false));
    expect(state().toasts.at(-1)?.message).toMatch(/^Deleted /);
    held.finish();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.items).toHaveLength(149);
    expect(state().catalog.items.some((i) => i.id === target.id)).toBe(false);
  });

  it("takes an unchanged camera from its saved listings after a reconnect", async () => {
    const held = heldBackend();
    const { state, a, later } = withBackend(held.backend);
    a().attachBackendEvents();
    await a().init();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    later(EARLY_DROP_MS + 1);
    held.backend.controls.unplug();
    held.backend.controls.plug();
    await vi.waitFor(() => expect(held.loads).toHaveLength(2));
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    const [first, second] = held.loads;
    expect(first.progress.some((p) => p.fromCache)).toBe(false);
    expect(second.progress.filter((p) => p.fromCache).flatMap((p) => p.newItems)).toHaveLength(150);
    expect(second.progress.filter((p) => !p.fromCache).flatMap((p) => p.newItems)).toHaveLength(0);
    expect(state().catalog.items).toHaveLength(150);
  });

  it("reads a hidden storage asked for while the camera is still being read, losing neither", async () => {
    const held = heldBackend();
    held.holdAnswers();
    const { state, a } = withBackend(held.backend);
    a().attachBackendEvents();
    void a().init();
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(150));
    const hidden = state().camera!.storages.find((s) => !s.isMedia)!;
    a().setStorageScope(hidden.id);
    await vi.waitFor(() => expect(state().catalog.items.some((i) => i.storageId === hidden.id)).toBe(true));
    // The media storages' answer comes first, while the hidden one is still being read.
    held.answerNext();
    await settle();
    expect(state().catalog.status).toBe("loading");
    expect(state().catalog.items.some((i) => i.storageId === hidden.id)).toBe(true);
    expect(state().catalog.items.filter((i) => i.storageId !== hidden.id)).toHaveLength(150);
    held.answerNext();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.items.filter((i) => i.storageId !== hidden.id)).toHaveLength(150);
    expect(state().catalog.loadedHidden).toEqual([hidden.id]);
    expect(view(state()).visible.length).toBeGreaterThan(0);
    expect(view(state()).visible.every((i) => i.storageId === hidden.id)).toBe(true);
  });

  it("lets a newer load take over the storages it reads, so an older answer can't undo it", async () => {
    const held = heldBackend();
    held.holdAnswers();
    const { state, a } = withBackend(held.backend);
    a().attachBackendEvents();
    void a().init();
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(150));
    // Pairing off: the camera is read again, and its RAW and JPEG files stream in one by one.
    await a().updateSettings({ pairRawJpeg: false });
    await vi.waitFor(() => expect(held.loads).toHaveLength(2));
    const unpaired = () => state().catalog.items.every((i) => i.files.length === 1);
    await vi.waitFor(() => expect(unpaired()).toBe(true));
    held.answerNext();
    await settle();
    expect(held.loads[0].answered).toBe(true);
    expect(unpaired()).toBe(true);
    expect(state().catalog.status).toBe("loading");
    held.answerNext();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(unpaired()).toBe(true);
    expect(state().catalog.items.length).toBe(state().catalog.fileCount);
  });

  it("works with a backend that sends no shots with its progress", async () => {
    const base = createMockBackend({ switches: [], latencyScale: 0, platform: "macos" });
    const backend: Backend = {
      ...base,
      loadCatalog: (ids, onProgress) =>
        base.loadCatalog(ids, (p) => onProgress({ storageId: p.storageId, scanned: p.scanned, foldersScanned: p.foldersScanned, currentFolder: p.currentFolder } as CatalogProgress)),
    };
    const { state, a } = withBackend(backend);
    await a().init();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.items).toHaveLength(150);
  });
});

describe("a camera that goes away straight after connecting", () => {
  it("is waited for instead of reported, and connected again when it's back", async () => {
    const { state, backend } = await connected();
    backend.controls.unplug();
    expect(state().camera).toBeNull();
    expect(state().waitingFor).toMatchObject({ cameraId: "usb-14200000", model: "Example Camera X1", serial: "0128763" });
    expect(state().toasts.some((t) => t.message === "Camera disconnected")).toBe(false);
    backend.controls.plug();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().waitingFor).toBeNull();
    expect(state().camera?.summary.id).toBe("usb-14200000");
  });

  it("is connected again even when another camera is plugged in by then", async () => {
    const { state, backend } = await connected();
    backend.controls.unplug();
    backend.controls.plug("other");
    await new Promise((r) => setTimeout(r, 10));
    expect(state().camera).toBeNull();
    backend.controls.plug("main");
    await vi.waitFor(() => expect(state().camera?.summary.id).toBe("usb-14200000"));
  });

  it("is reported the second time it goes straight after connecting", async () => {
    const { state, backend } = await connected();
    backend.controls.unplug();
    backend.controls.plug();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    backend.controls.unplug();
    expect(state().waitingFor).toBeNull();
    expect(state().toasts.at(-1)?.message).toBe("Camera disconnected");
  });

  it("gets one more try when it never left the bus", async () => {
    const { state, backend } = await connected([], memoryStorage(), { reconnectListedMs: 0 });
    backend.controls.dropConnection("The camera stopped responding.");
    expect(state().waitingFor).not.toBeNull();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().waitingFor).toBeNull();
    expect(state().camera).not.toBeNull();
  });

  it("can be given up on", async () => {
    const { state, a, backend } = await connected();
    backend.controls.unplug();
    expect(state().waitingFor).not.toBeNull();
    a().stopWaiting();
    expect(state().waitingFor).toBeNull();
  });
});

describe("transfers", () => {
  it("moves the selection, reports progress and drops moved items", async () => {
    const { state, a } = await connected();
    const v = view(state());
    const items = v.visible.filter((i) => !i.protected).slice(0, 2);
    await a().startTransfer(
      "move",
      items.map((i) => i.id),
    );
    expect(state().transfer?.fileCount).toBe(items.reduce((n, i) => n + i.files.length, 0));
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    const t = state().transfer!;
    expect(t.outcome?.moved).toBe(t.fileCount);
    expect(t.bytesDone).toBe(t.bytesTotal);
    expect(state().catalog.items.some((i) => items.some((m) => m.id === i.id))).toBe(false);
    a().dismissTransfer();
    expect(state().transfer).toBeNull();
  });

  it("says so when the disk lacks room, and copies what fits when told to go ahead", async () => {
    const { state, a } = await connected(["diskfull"]);
    const small = view(state()).visible.filter((i) => i.files.length === 1 && i.hasJpeg);
    const ids = small.slice(0, 12).map((i) => i.id);
    await a().startTransfer("copy", ids);
    expect(state().transfer).toMatchObject({ status: "failed", error: { kind: "diskFull" } });
    expect(state().transfer?.error?.message).toMatch(/^There isn't enough room on the disk: this needs [\d.]+ MB, and 60 MB is free\./);

    await a().transferAnyway();
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    const outcome = state().transfer!.outcome!;
    expect(outcome.copied).toBeGreaterThan(0);
    expect(outcome.failed).toBeGreaterThan(0);
    expect(outcome.copied + outcome.failed).toBe(12);
    expect(summariseTransfer(outcome, "~/Pictures/OpenPTP").details).toEqual([`${outcome.failed} files failed, because the disk is full`]);
    // Only a transfer held back for want of room starts this way.
    await a().transferAnyway();
    expect(state().transfer?.outcome).toBe(outcome);
  });

  it("keeps protected items after a move and lists why", async () => {
    const { state, a } = await connected();
    const prot = view(state()).visible.find((i) => i.protected)!;
    await a().startTransfer("move", [prot.id]);
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    expect(state().transfer?.outcome).toMatchObject({ notDeleted: 1, moved: 0 });
    expect(state().catalog.items.some((i) => i.id === prot.id)).toBe(true);
  });

  it("explains instead of moving on a camera that only allows copying", async () => {
    const { state, a } = await connected(["nodelete"]);
    a().dismissCopyOnlyNote();
    const [x] = view(state()).visible;
    await a().startTransfer("move", [x.id]);
    expect(state().transfer).toBeNull();
    expect(state().copyOnlyNote).toBe(true);
    expect(state().toasts).toEqual([]);
  });

  it("cancels", async () => {
    const { state, a } = await connected();
    const ids = view(state()).order.slice(0, 20);
    await a().startTransfer("copy", ids);
    await vi.waitFor(() => expect(state().transfer?.status).toBe("running"));
    await a().cancelTransfer();
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    expect(state().transfer?.outcome?.cancelled).toBe(true);
  });

  it("keeps the numbered names files were saved under, for the summary", async () => {
    const { state, a } = await connected();
    await a().updateSettings({ conflictPolicy: "rename", folderLayout: "flat" });
    const item = view(state()).visible.find((i) => i.files.length === 1 && !i.protected)!;
    const [file] = item.files;
    const copy = async () => {
      await a().startTransfer("copy", [item.id]);
      await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
      return state().transfer!;
    };
    const first = await copy();
    expect(first.conflict).toBe("rename");
    expect(first.notes).toEqual([]);
    a().dismissTransfer();

    const second = await copy();
    const saved = file.filename.replace(/(\.[^.]+)$/, "-1$1");
    expect(second.notes).toEqual([{ filename: file.filename, renamedTo: saved, message: null }]);
    const summary = summariseTransfer(second.outcome!, "~/Pictures/OpenPTP", second);
    expect(summary.details).toEqual([`1 file had the same name as another already in the folder, so it was saved as ${saved}`]);
  });
});

describe("copied photos", () => {
  const isMarked = (s: AppState, id: string) => isCopied(view(s).byId.get(id)!, s.catalog.copied);
  const copy = async (state: () => AppState, ids: string[]) => {
    await state().actions.startTransfer("copy", ids);
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    state().actions.dismissTransfer();
  };

  it("are marked once copied, and still are on the next connection", async () => {
    const { state, a } = await connected();
    const [first, second, third] = view(state()).order;
    expect(state().catalog.copied.size).toBe(0);
    await copy(state, [first, second]);
    expect([first, second, third].map((id) => isMarked(state(), id))).toEqual([true, true, false]);
    // A second copy skips them, and they stay marked.
    await copy(state, [first]);
    expect(isMarked(state(), first)).toBe(true);

    const id = state().camera!.summary.id;
    await a().disconnect();
    expect(state().catalog.copied.size).toBe(0);
    await a().connect(id);
    expect([first, second, third].map((i) => isMarked(state(), i))).toEqual([true, true, false]);
  });

  it("leave the New filter, which takes the focus along", async () => {
    const { state, a } = await connected(["copied"]);
    const all = view(state()).scoped.length;
    const fresh = view(state()).newCount;
    expect(fresh).toBeGreaterThan(0);
    expect(fresh).toBeLessThan(all);
    a().setNewOnly(true);
    expect(view(state()).visible).toHaveLength(fresh);
    expect(view(state()).kindCounts.all).toBe(fresh);

    const [first, second] = view(state()).order;
    a().clickItem(first, { toggle: false, range: false });
    await copy(state, [first]);
    expect(view(state()).indexById.has(first)).toBe(false);
    expect(state().selection).toMatchObject({ focusId: second, selected: new Set([second]) });
    // With a kind chosen as well, both apply.
    a().setKindFilter("raw");
    expect(view(state()).visible.every((i) => i.hasRaw && !i.hasJpeg && !isMarked(state(), i.id))).toBe(true);
    a().clearFilters();
    expect(view(state()).visible).toHaveLength(all);
  });

  it("stay in the viewer until it closes", async () => {
    const { state, a } = await connected(["copied"]);
    a().setNewOnly(true);
    const [first, second] = view(state()).order;
    a().openViewer(first);
    await copy(state, [first]);
    // Marked at once, but the photo on screen doesn't go because its copy finished.
    expect(isMarked(state(), first)).toBe(true);
    expect(view(state()).order[0]).toBe(first);
    a().closeViewer();
    expect(view(state()).order[0]).toBe(second);
    expect(state().selection.focusId).toBe(second);
    expect(state().catalog.stillNew.size).toBe(0);
  });

  it("start on a new connection with every photo showing", async () => {
    const { state, a } = await connected(["copied"]);
    a().setNewOnly(true);
    const id = state().camera!.summary.id;
    await a().disconnect();
    await a().connect(id);
    expect(state().newOnly).toBe(false);
  });

  it("are known as soon as they stream in", async () => {
    const { backend, holdAnswers, finish } = heldBackend(["copied"]);
    const { state, a } = withBackend(backend);
    holdAnswers();
    void a().init();
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(150));
    expect(state().catalog.status).toBe("loading");
    const streamed = state().catalog.copied;
    expect(streamed.size).toBeGreaterThan(0);
    finish();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().catalog.copied).toEqual(streamed);
  });
});

describe("deleting", () => {
  it("asks first, then deletes and removes the items", async () => {
    const { state, a } = await connected();
    const v = view(state());
    const victims = v.visible.filter((i) => !i.protected).slice(0, 3);
    a().requestDelete(victims.map((i) => i.id));
    expect(state().pendingDelete?.itemIds).toHaveLength(3);
    await a().confirmDelete(false);
    expect(state().pendingDelete).toBeNull();
    expect(state().catalog.items).toHaveLength(147);
    expect(state().toasts.at(-1)?.message).toBe("Deleted 3 photos from the camera");
  });

  it("can stop asking", async () => {
    const { state, a } = await connected();
    const [x, y] = view(state()).visible.filter((i) => !i.protected);
    a().requestDelete([x.id]);
    await a().confirmDelete(true);
    await vi.waitFor(() => expect(state().settings.confirmDelete).toBe(false));
    a().requestDelete([y.id]);
    expect(state().pendingDelete).toBeNull();
    await vi.waitFor(() => expect(state().catalog.items).toHaveLength(148));
  });

  it("keeps photos deleted while a refresh ran out of what it brings back", async () => {
    const base = createMockBackend({ switches: [], latencyScale: 0, platform: "macos" });
    let answer: () => void = () => {};
    let read: () => void = () => {};
    const listingRead = new Promise<void>((resolve) => (read = resolve));
    let holdNext = false;
    const backend: Backend = {
      ...base,
      // As a PTP walk does: the files are read first, the answer comes later.
      async loadCatalog(ids, onProgress) {
        const listing = await base.loadCatalog(ids, onProgress);
        if (holdNext) {
          holdNext = false;
          read();
          await new Promise<void>((resolve) => (answer = resolve));
        }
        return listing;
      },
    };
    const store = createAppStore(backend, { storage: memoryStorage(), settingsDebounceMs: 0 });
    const a = () => store.getState().actions;
    a().attachBackendEvents();
    await a().init();
    await vi.waitFor(() => expect(store.getState().catalog.status).toBe("ready"));
    await a().updateSettings({ confirmDelete: false });
    const target = selectView(store.getState()).visible.find((i) => !i.protected)!;

    holdNext = true;
    const refreshing = a().refresh();
    await listingRead;
    a().requestDelete([target.id]);
    await vi.waitFor(() => expect(store.getState().deleting).toBe(false));
    expect(store.getState().catalog.items.some((i) => i.id === target.id)).toBe(false);
    answer();
    await refreshing;
    expect(store.getState().catalog.status).toBe("ready");
    expect(store.getState().catalog.items.some((i) => i.files.some((f) => target.files.some((t) => t.handle === f.handle)))).toBe(false);
    expect(store.getState().catalog.fileCount).toBe(
      base.controls.fileNames(INTERNAL_STORAGE_ID).length + base.controls.fileNames(SD_STORAGE_ID).length,
    );
  });

  it("reports protected files in a toast and keeps them", async () => {
    const { state, a } = await connected();
    await a().updateSettings({ confirmDelete: false });
    const prot = view(state()).visible.find((i) => i.protected)!;
    a().requestDelete([prot.id]);
    await vi.waitFor(() => expect(state().deleting).toBe(false));
    await vi.waitFor(() => expect(state().toasts.at(-1)?.tone).toBe("error"));
    expect(state().toasts.at(-1)?.description).toBe(`${prot.files[0].filename} is protected on the camera.`);
    expect(state().catalog.items.some((i) => i.id === prot.id)).toBe(true);
  });
});

describe("a camera that only allows copying", () => {
  const dismissed = (storage: ReturnType<typeof memoryStorage>) => JSON.parse(storage.data.get(COPY_ONLY_DISMISSED_KEY) ?? "[]") as string[];

  it("explains itself when it connects, until the note is dismissed for that camera", async () => {
    const storage = memoryStorage();
    const first = await connected(["nodelete"], storage);
    expect(first.state().copyOnlyNote).toBe(true);
    first.a().dismissCopyOnlyNote();
    expect(first.state().copyOnlyNote).toBe(false);
    expect(dismissed(storage)).toEqual(["sn:0128763"]);

    // The badge brings it back on request, and dismissing it again changes nothing stored.
    first.a().showCopyOnlyNote();
    expect(first.state().copyOnlyNote).toBe(true);
    first.a().dismissCopyOnlyNote();
    expect(dismissed(storage)).toEqual(["sn:0128763"]);

    // A later launch remembers.
    const later = await connected(["nodelete"], storage);
    expect(later.state().camera?.capabilities.canDelete).toBe(false);
    expect(later.state().copyOnlyNote).toBe(false);
    // Another computer, or cleared storage, explains it again.
    expect((await connected(["nodelete"], memoryStorage())).state().copyOnlyNote).toBe(true);
  });

  it("explains itself after the window reloads with the camera still connected, unless dismissed", async () => {
    const storage = memoryStorage();
    const { backend } = await connected(["nodelete"], storage);
    const reloaded = withBackend(backend, storage);
    await reloaded.a().init();
    await vi.waitFor(() => expect(reloaded.state().catalog.status).toBe("ready"));
    expect(reloaded.state().copyOnlyNote).toBe(true);
    reloaded.a().dismissCopyOnlyNote();
    const again = withBackend(backend, storage);
    await again.a().init();
    await vi.waitFor(() => expect(again.state().catalog.status).toBe("ready"));
    expect(again.state().copyOnlyNote).toBe(false);
  });

  it("remembers each camera on its own, by serial or by model when it has none", async () => {
    const storage = memoryStorage();
    const { state, a, backend } = await connected(["nodelete"], storage);
    const main = state().camera!.summary.id;
    a().dismissCopyOnlyNote();
    await a().disconnect();
    backend.controls.plug("other");
    await vi.waitFor(() => expect(state().cameras).toHaveLength(2));
    const other = state().cameras.find((c) => c.id !== main)!;
    expect(other.serial).toBeNull();
    await a().connect(other.id);
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().copyOnlyNote).toBe(true);
    a().dismissCopyOnlyNote();
    expect(dismissed(storage)).toEqual(["sn:0128763", "model:Camera (1d6b:0104)"]);
    await a().disconnect();
    await a().connect(main);
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().copyOnlyNote).toBe(false);
  });

  it("keeps a dismissal until OpenPTP quits when storage refuses", async () => {
    const refusing = {
      getItem: (): string | null => {
        throw new Error("SecurityError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
    };
    const { state, a } = await connected(["nodelete"], refusing as unknown as ReturnType<typeof memoryStorage>);
    expect(state().copyOnlyNote).toBe(true);
    a().dismissCopyOnlyNote();
    const id = state().camera!.summary.id;
    await a().disconnect();
    await a().connect(id);
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    expect(state().copyOnlyNote).toBe(false);
  });

  it("never shows the note for a camera that can delete", async () => {
    const { state, a } = await connected();
    expect(state().copyOnlyNote).toBe(false);
    a().showCopyOnlyNote();
    a().requestDelete([view(state()).visible[0].id]);
    expect(state().copyOnlyNote).toBe(false);
    expect(state().pendingDelete).not.toBeNull();
  });

  it("brings the note back for Delete, without asking, deleting or complaining", async () => {
    const { state, a, backend } = await connected(["nodelete"]);
    a().dismissCopyOnlyNote();
    await a().updateSettings({ confirmDelete: false });
    const files = backend.controls.fileNames().length;
    const [x] = view(state()).visible;
    a().clickItem(x.id, { toggle: false, range: false });
    a().deleteCurrent();
    expect(state().copyOnlyNote).toBe(true);
    a().dismissCopyOnlyNote();
    a().requestDelete([x.id]);
    expect(state().copyOnlyNote).toBe(true);
    await settle();
    expect(state().pendingDelete).toBeNull();
    expect(state().deleting).toBe(false);
    expect(state().toasts).toEqual([]);
    expect(backend.controls.fileNames()).toHaveLength(files);
  });

  it("copies like any camera", async () => {
    const { state, a, backend } = await connected(["nodelete"]);
    const items = view(state()).visible.filter((i) => !i.protected).slice(0, 2);
    await a().startTransfer(
      "copy",
      items.map((i) => i.id),
    );
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    expect(state().transfer?.outcome).toMatchObject({ copied: state().transfer!.fileCount, failed: 0, notDeleted: 0 });
    expect(state().catalog.items.filter((i) => items.some((c) => c.id === i.id))).toHaveLength(2);
    expect(backend.controls.savedPaths()).toHaveLength(state().transfer!.fileCount);
  });

  it("closes the note when the camera goes", async () => {
    const { state, backend, later } = await connected(["nodelete"]);
    expect(state().copyOnlyNote).toBe(true);
    later(EARLY_DROP_MS + 1);
    backend.controls.unplug();
    expect(state().camera).toBeNull();
    expect(state().copyOnlyNote).toBe(false);
    // With no camera there's nothing to explain.
    state().actions.showCopyOnlyNote();
    expect(state().copyOnlyNote).toBe(false);
  });
});

describe("viewer", () => {
  it("stays in place when the shown item goes, and selects it on close", async () => {
    const { state, a } = await connected();
    const order = view(state()).order;
    a().openViewer(order[3]);
    expect(state().viewer).toEqual({ itemId: order[3], index: 3 });
    a().setViewerIndex(4);
    expect(state().viewer?.itemId).toBe(order[4]);
    a().closeViewer();
    expect([...state().selection.selected]).toEqual([order[4]]);
    expect(state().focusRequest?.id).toBe(order[4]);
  });

  it("toasts crops with a reveal action and drops deleted originals", async () => {
    const { state, a, backend } = await connected();
    const target = view(state()).visible.find((i) => !i.protected)!;
    a().cropSaved(target.id, {
      path: "/Users/sam/Pictures/OpenPTP/IMG_0101_crop.jpg",
      width: 100,
      height: 100,
      deleted: target.files.map((f) => f.handle),
      deleteFailures: [],
    });
    const toast = state().toasts.at(-1)!;
    expect(toast.message).toBe("Saved IMG_0101_crop.jpg to ~/Pictures/OpenPTP");
    expect(toast.action?.label).toBe(revealLabel);
    toast.action!.run();
    await vi.waitFor(() => expect(backend.controls.revealedPaths()).toEqual(["/Users/sam/Pictures/OpenPTP/IMG_0101_crop.jpg"]));
    expect(state().catalog.items.some((i) => i.id === target.id)).toBe(false);
  });
});

describe("failure summaries", () => {
  const failure = (handle: number, filename: string, kind: FileFailure["kind"], message: string): FileFailure => ({
    handle,
    filename,
    kind,
    message,
    detail: null,
  });

  it("names protected files by their kind", () => {
    const protectedFile = failure(1, "A.JPG", "writeProtected", "This file is protected on the camera.");
    expect(failureSummary([protectedFile])).toBe("A.JPG is protected on the camera.");
    expect(failureSummary([protectedFile, { ...protectedFile, handle: 2, filename: "B.JPG" }])).toBe(
      "A.JPG and 1 other file are protected on the camera.",
    );
  });

  it("leads with the first failure and counts the rest", () => {
    expect(failureSummary([failure(1, "A.JPG", "io", "Disk full."), failure(2, "B.JPG", "writeProtected", "Protected.")])).toBe(
      "A.JPG: Disk full. (and 1 more)",
    );
    expect(failureSummary([failure(9, "", "notFound", "OpenPTP couldn't find this file on the camera.")])).toBe(
      "OpenPTP couldn't find this file on the camera.",
    );
  });
});
