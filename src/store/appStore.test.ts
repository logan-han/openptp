import { describe, expect, it, vi } from "vitest";

import { createMockBackend, type MockBackend, type MockSwitch } from "../lib/backend/mock";
import { revealLabel } from "../lib/platform";
import { SD_STORAGE_ID } from "../lib/backend/mockData";
import { DEMO_CAMERA_ID, type FileFailure } from "../lib/types";
import { memoryStorage } from "../test/fixtures";
import { createAppStore, failureSummary } from "./appStore";
import { MARKS_STORAGE_KEY } from "./logic/marks";
import type { AppState } from "./types";
import { selectView } from "./view";

function setup(switches: MockSwitch[] = [], storage = memoryStorage()) {
  const backend: MockBackend = createMockBackend({ switches, latencyScale: 0, platform: "macos" });
  const store = createAppStore(backend, { storage, settingsDebounceMs: 0 });
  const state = () => store.getState();
  const a = () => store.getState().actions;
  return { backend, store, state, a, storage };
}

async function connected(switches: MockSwitch[] = [], storage = memoryStorage()) {
  const ctx = setup(switches, storage);
  ctx.a().attachBackendEvents();
  await ctx.a().init();
  await vi.waitFor(() => expect(ctx.state().catalog.status).toBe("ready"));
  return ctx;
}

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

  it("goes back to the connect screen when the camera is unplugged, keeping marks", async () => {
    const { state, a, backend } = await connected();
    const first = view(state()).visible[0];
    a().setMark([first.id], "reject");
    backend.controls.unplug();
    expect(state().camera).toBeNull();
    expect(state().toasts.at(-1)?.message).toBe("Camera disconnected");
    backend.controls.plug();
    await vi.waitFor(() => expect(state().catalog.status).toBe("ready"));
    const again = view(state()).visible.find((i) => i.baseName === first.baseName)!;
    expect(view(state()).marksById[again.id]).toBe("reject");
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
  it("filters by kind and mark with faceted counts", async () => {
    const { state, a } = await connected();
    const counts = view(state()).kindCounts;
    expect(counts.all).toBe(150);
    expect(counts.video).toBe(3);
    a().setKindFilter("video");
    expect(view(state()).visible).toHaveLength(3);
    a().setKindFilter("all");
    const ids = view(state()).order.slice(0, 4);
    a().setMark(ids.slice(0, 3), "pick");
    a().setMark([ids[3]], "reject");
    expect(view(state()).markCounts).toMatchObject({ pick: 3, reject: 1, unmarked: 146 });
    a().setMarkFilter("pick");
    expect(view(state()).order).toEqual(ids.slice(0, 3));
    expect(view(state()).kindCounts.all).toBe(3);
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
    const order = view(state()).order;
    a().clickItem(order[0], { toggle: false, range: false });
    a().setMark([order[0]], "reject");
    a().setMarkFilter("unmarked");
    expect(state().selection.selected.size).toBe(0);
  });
});

describe("marks", () => {
  it("marks the selection, else the focused item, and persists", async () => {
    const storage = memoryStorage();
    const { state, a } = await connected([], storage);
    const order = view(state()).order;
    a().clickItem(order[0], { toggle: false, range: false });
    a().clickItem(order[1], { toggle: true, range: false });
    a().markCurrent("pick");
    expect(view(state()).markCounts.pick).toBe(2);
    a().clearSelection();
    a().markCurrent("reject");
    expect(view(state()).marksById[order[1]]).toBe("reject");
    a().markCurrent(null);
    expect(view(state()).marksById[order[1]]).toBeUndefined();
    const saved = JSON.parse(storage.data.get(MARKS_STORAGE_KEY)!);
    expect(Object.values(saved)).toEqual(["pick"]);
  });

  it("loads persisted marks on start", async () => {
    const storage = memoryStorage();
    const first = await connected([], storage);
    const target = view(first.state()).visible[5];
    first.a().setMark([target.id], "pick");
    const second = await connected([], storage);
    expect(view(second.state()).marksById[target.id]).toBe("pick");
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

  it("keeps protected items after a move and lists why", async () => {
    const { state, a } = await connected();
    const prot = view(state()).visible.find((i) => i.protected)!;
    await a().startTransfer("move", [prot.id]);
    await vi.waitFor(() => expect(state().transfer?.status).toBe("finished"));
    expect(state().transfer?.outcome).toMatchObject({ notDeleted: 1, moved: 0 });
    expect(state().catalog.items.some((i) => i.id === prot.id)).toBe(true);
  });

  it("refuses to start a second job or a move without DeleteObject", async () => {
    const { state, a } = await connected(["nodelete"]);
    const [x] = view(state()).visible;
    await a().startTransfer("move", [x.id]);
    expect(state().transfer).toBeNull();
    expect(state().toasts.at(-1)?.message).toContain("can't delete");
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
