import { describe, expect, it, vi } from "vitest";

import { DEMO_CAMERA_ID, type ApiError, type CatalogProgress, type TransferEvent, type TransferOutcome } from "../types";
import { createMockBackend, parseMockSwitches, type MockSwitch } from "./mock";
import { FOCAL_LENGTHS_35MM, INTERNAL_STORAGE_ID, LICENSE_STORAGE_ID, SD_STORAGE_ID, buildDataset, buildItems } from "./mockData";

const make = (...switches: MockSwitch[]) => createMockBackend({ switches, latencyScale: 0, platform: "macos" });

async function rejection(p: Promise<unknown>): Promise<ApiError> {
  try {
    await p;
  } catch (err) {
    return err as ApiError;
  }
  throw new Error("expected the call to reject");
}

async function runTransfer(backend: ReturnType<typeof make>, req: Parameters<ReturnType<typeof make>["startTransfer"]>[0]) {
  const events: TransferEvent[] = [];
  const finished = new Promise<TransferOutcome>((resolve) => {
    void backend.startTransfer(req, (e) => {
      events.push(e);
      if (e.type === "finished") resolve(e.outcome);
    });
  });
  return { outcome: await finished, events };
}

describe("query switches", () => {
  it("parses comma lists and repeats, ignoring unknown names", () => {
    expect([...parseMockSwitches("?mock=nodelete,slow&mock=empty&mock=bogus")].sort()).toEqual(["empty", "nodelete", "slow"]);
    expect(parseMockSwitches("").size).toBe(0);
  });
});

describe("dataset", () => {
  const ds = buildDataset("standard");
  const internal = ds.storages.find((s) => s.summary.id === INTERNAL_STORAGE_ID)!;
  const sd = ds.storages.find((s) => s.summary.id === SD_STORAGE_ID)!;
  const items = buildItems([...internal.files, ...sd.files], true);

  it("has two media storages and a hidden store that holds no photos", () => {
    expect(ds.storages.map((s) => [s.summary.label, s.summary.isMedia])).toEqual([
      ["Internal memory", true],
      ["SD card", true],
      ["Software License", false],
    ]);
    expect(internal.summary.capacityBytes).toBe(53_000_000_000);
    expect(new Set(internal.files.map((f) => f.folder))).toEqual(new Set(["DCIM/100MEDIA", "DCIM/101MEDIA"]));
  });

  it("has about 150 items with the documented mix", () => {
    expect(items.length).toBe(150);
    expect(items.filter((i) => i.kind === "video")).toHaveLength(3);
    expect(items.filter((i) => i.hasRaw && i.hasJpeg).length).toBeGreaterThan(30);
    expect(items.filter((i) => i.hasRaw && !i.hasJpeg).length).toBeGreaterThan(3);
    expect([...internal.files, ...sd.files].filter((f) => f.protected)).toHaveLength(2);
    expect(items.some((i) => (i.files[0].height ?? 0) > (i.files[0].width ?? 0))).toBe(true);
    expect(new Set(internal.files.map((f) => f.capturedAt!.slice(0, 10))).size).toBe(4);
    expect(items.every((i) => /^IMG_\d{4}$/.test(i.baseName))).toBe(true);
  });

  it("spreads the shots over the zoom's focal lengths", () => {
    const used = [...ds.shots.values()].map((shot) => shot.focalLength35mm);
    expect(new Set(used)).toEqual(new Set(FOCAL_LENGTHS_35MM));
    expect([...FOCAL_LENGTHS_35MM].sort((a, b) => a - b)).toEqual([24, 28, 35, 50, 85]);
  });

  it("is deterministic", () => {
    const again = buildDataset("standard");
    expect(again.storages[0].files).toEqual(ds.storages[0].files);
  });

  it("pairs RAW and JPEG only when asked", () => {
    const unpaired = buildItems([...internal.files, ...sd.files], false);
    expect(unpaired.length).toBe(internal.files.length + sd.files.length);
    expect(unpaired.every((i) => i.files.length === 1)).toBe(true);
    const pair = items.find((i) => i.files.length === 2)!;
    expect(pair.files[0].format).toBe("jpeg");
    expect(pair.primary).toBe(pair.files[0].handle);
    expect(pair.id).toBe(`${pair.storageId}:${pair.primary}`);
  });

  it("sorts newest first", () => {
    const dates = items.map((i) => i.capturedAt!);
    expect([...dates].sort().reverse()).toEqual(dates);
  });

  it("grows to about 3,000 items for the big switch", () => {
    const big = buildDataset("big");
    const files = big.storages.filter((s) => s.summary.isMedia).flatMap((s) => s.files);
    expect(buildItems(files, true).length).toBe(3000);
  });
});

describe("mock backend", () => {
  it("lists its fictional camera and connects", async () => {
    const backend = make();
    const cameras = await backend.listCameras();
    expect(cameras.map((c) => [c.manufacturer, c.model])).toEqual([["Example Imaging", "Example Camera X1"]]);
    const details = await backend.connectCamera(cameras[0].id, false);
    expect(details).toMatchObject({ firmware: "1.11", batteryPercent: 76, session: 1 });
    expect(details.summary.usbSpeed).toBe("USB 2.0 (480 Mbit/s)");
    expect(details.capabilities.canDelete).toBe(true);
    expect((await backend.connectCamera(cameras[0].id, false)).session).toBe(2);
  });

  it("rejects the first connect without release when the system holds the camera", async () => {
    const backend = make("exclusive");
    const [cam] = await backend.listCameras();
    const err = await rejection(backend.connectCamera(cam.id, false));
    expect(err.kind).toBe("exclusiveAccess");
    expect(err.detail).toContain("ptpcamerad");
    await expect(backend.connectCamera(cam.id, true)).resolves.toMatchObject({ session: 1 });
  });

  it("reports permission problems on Linux with the commands for the camera's maker as the detail", async () => {
    const backend = createMockBackend({ switches: ["permission"], latencyScale: 0, platform: "linux" });
    const [cam] = await backend.listCameras();
    const err = await rejection(backend.connectCamera(cam.id, false));
    expect(err.kind).toBe("permissionDenied");
    expect(err.message).toContain("udev rule");
    expect(err.message).toContain("unplug the camera and plug it back in");
    // As release::linux_permission_help gives it: one line, so pasting it never feeds the
    // second command to sudo's password prompt.
    expect(err.detail).toBe(
      `echo 'SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="1209", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/60-openptp-camera-1209.rules > /dev/null && sudo udevadm control --reload-rules`,
    );
  });

  it("reports permission problems elsewhere with a technical detail only", async () => {
    const err = await rejection(make("permission").connectCamera("usb-14200000", false));
    expect(err.kind).toBe("permissionDenied");
    expect(err.detail).not.toMatch(/sudo|udevadm/);
  });

  it("tags photos with the camera's make and model and the focal length they were taken at", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const photos = items.filter((i) => i.kind === "photo");
    const metas = await Promise.all(photos.map((i) => backend.itemMetadata(i.primary)));
    for (const meta of metas) {
      expect(meta.exif).toMatchObject({ make: "Example Imaging", model: "Example Camera X1", lens: "Example Zoom 16-60mm F2.8" });
      expect(FOCAL_LENGTHS_35MM).toContain(meta.exif?.focalLength35mm);
      // A 1.5x crop body: 28 mm equivalent is 18.7 mm.
      expect(meta.exif?.focalLengthMm).toBeCloseTo((meta.exif?.focalLength35mm ?? 0) / 1.5, 1);
    }
    expect(new Set(metas.map((m) => m.exif?.focalLength35mm))).toEqual(new Set(FOCAL_LENGTHS_35MM));
    const video = items.find((i) => i.kind === "video")!;
    expect((await backend.itemMetadata(video.primary)).exif).toBeNull();
  });

  it("can have no camera, and still offers the demo", async () => {
    const backend = make("nocamera");
    expect(await backend.listCameras()).toEqual([]);
    const demo = await backend.connectCamera(DEMO_CAMERA_ID, false);
    expect(demo.summary.isDemo).toBe(true);
    const catalog = await backend.loadCatalog([], () => undefined);
    expect(catalog.items.length).toBeGreaterThan(10);
    // Tagged like the Rust demo camera's photos.
    const photo = catalog.items.find((i) => i.kind === "photo")!;
    expect((await backend.itemMetadata(photo.primary)).exif).toMatchObject({ make: "OpenPTP", model: "Demo Camera", lens: null });
  });

  it("streams catalogue progress and honours the pairing setting", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const progress: number[] = [];
    const paired = await backend.loadCatalog([], (p) => progress.push(p.scanned));
    expect(progress.length).toBeGreaterThan(5);
    expect(paired.items).toHaveLength(150);
    expect(paired.fileCount).toBeGreaterThan(150);
    await backend.saveSettings({ ...(await backend.getSettings()), pairRawJpeg: false });
    const unpaired = await backend.loadCatalog([], () => undefined);
    expect(unpaired.items).toHaveLength(unpaired.fileCount);
    const sdOnly = await backend.loadCatalog([SD_STORAGE_ID], () => undefined);
    expect(sdOnly.items.every((i) => i.storageId === SD_STORAGE_ID)).toBe(true);
    const licence = await backend.loadCatalog([LICENSE_STORAGE_ID], () => undefined);
    expect(licence.items.every((i) => i.kind === "other")).toBe(true);
  });

  it("streams the shots newest first, a pair once both files are read, with each storage's object count", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const progress: CatalogProgress[] = [];
    const catalog = await backend.loadCatalog([], (p) => progress.push(p));
    const streamed = progress.flatMap((p) => p.newItems);
    // Every shot once, as the answer has it, and newest first.
    expect(streamed.map((i) => i.id).sort()).toEqual(catalog.items.map((i) => i.id).sort());
    const dates = streamed.map((i) => i.capturedAt!);
    expect([...dates].sort().reverse()).toEqual(dates);
    // Pairs come whole.
    expect(streamed.filter((i) => i.hasRaw && i.hasJpeg).every((i) => i.files.length === 2)).toBe(true);
    expect(progress.every((p) => !p.fromCache)).toBe(true);
    for (const id of [INTERNAL_STORAGE_ID, SD_STORAGE_ID]) {
      const mine = progress.filter((p) => p.storageId === id);
      // The object count comes with the first message, once the storage has been listed.
      expect(mine[0]).toMatchObject({ scanned: 0, total: mine.at(-1)!.total });
      const total = mine.at(-1)!.total!;
      expect(total).toBeGreaterThan(mine.flatMap((p) => p.newItems).length);
      expect(mine.at(-1)!.scanned).toBe(total);
      // Never more read than listed, and never fewer than before.
      const scanned = mine.map((p) => p.scanned);
      expect([...scanned].sort((a, b) => a - b)).toEqual(scanned);
    }
  });

  it("leaves out of the stream what was deleted while the camera was being read", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const oldest = items.filter((i) => !i.protected).at(-1)!;
    let deleted = false;
    const streamed: string[] = [];
    await backend.loadCatalog([], (p) => {
      streamed.push(...p.newItems.map((i) => i.id));
      if (!deleted && p.newItems.length > 0) {
        deleted = true;
        void backend.deleteFiles(oldest.files.map((f) => f.handle));
      }
    });
    expect(streamed).not.toContain(oldest.id);
  });

  it("takes a storage that lists exactly what it did last time from the saved listing, and reads the rest afresh", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const first: CatalogProgress[] = [];
    await backend.loadCatalog([], (p) => first.push(p));
    expect(first.some((p) => p.fromCache)).toBe(false);
    // Unplugged, the card is formatted and shot again in the camera, then the camera comes back.
    backend.controls.unplug();
    backend.controls.reuseCard();
    backend.controls.plug();
    await backend.connectCamera(cam.id, false);
    const progress: CatalogProgress[] = [];
    const catalog = await backend.loadCatalog([], (p) => progress.push(p));
    // Internal memory hasn't changed: everything read, then all of its shots in one message.
    const internal = progress.filter((p) => p.storageId === INTERNAL_STORAGE_ID);
    expect(internal).toHaveLength(2);
    expect(internal[0]).toMatchObject({ scanned: internal[0].total, newItems: [], fromCache: false });
    expect(internal[1]).toMatchObject({ scanned: internal[0].total, fromCache: true });
    expect(internal[1].newItems).toHaveLength(catalog.items.filter((i) => i.storageId === INTERNAL_STORAGE_ID).length);
    // The card's photos changed, so it is read again, shot by shot.
    const card = progress.filter((p) => p.storageId === SD_STORAGE_ID);
    expect(card.some((p) => p.fromCache)).toBe(false);
    expect(card.flatMap((p) => p.newItems)).toHaveLength(30);
    expect(catalog.items).toHaveLength(150);
    // A refresh on the same connection reads the camera again, changed or not.
    const again: CatalogProgress[] = [];
    await backend.loadCatalog([], (p) => again.push(p));
    expect(again.some((p) => p.fromCache)).toBe(false);
    expect(again.flatMap((p) => p.newItems)).toHaveLength(150);
    // A delete changes what the storage lists: the next connection reads it afresh, and takes
    // the other from its saved listing.
    const gone = catalog.items.find((i) => i.storageId === SD_STORAGE_ID && !i.protected)!;
    await backend.deleteFiles(gone.files.map((f) => f.handle));
    backend.controls.unplug();
    backend.controls.plug();
    await backend.connectCamera(cam.id, false);
    const afterDelete: CatalogProgress[] = [];
    await backend.loadCatalog([], (p) => afterDelete.push(p));
    expect(afterDelete.filter((p) => p.fromCache).map((p) => p.storageId)).toEqual([INTERNAL_STORAGE_ID]);
    expect(afterDelete.filter((p) => p.storageId === SD_STORAGE_ID).flatMap((p) => p.newItems)).toHaveLength(29);
  });

  it("takes the first look from the listings saved on an earlier run with the cached switch", async () => {
    const backend = make("cached");
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const progress: CatalogProgress[] = [];
    const catalog = await backend.loadCatalog([], (p) => progress.push(p));
    const saved = progress.filter((p) => p.fromCache);
    expect(saved.map((p) => p.storageId)).toEqual([INTERNAL_STORAGE_ID, SD_STORAGE_ID]);
    expect(saved.flatMap((p) => p.newItems.map((i) => i.id)).sort()).toEqual(catalog.items.map((i) => i.id).sort());
    expect(progress.filter((p) => !p.fromCache).flatMap((p) => p.newItems)).toHaveLength(0);
    expect(catalog.items).toHaveLength(150);
  });

  it("drops off just after its first connect and comes back with the dropoff switch", async () => {
    const backend = make("dropoff");
    const events: string[] = [];
    await backend.onCamerasChanged((cameras) => events.push(`cameras ${cameras.length}`));
    await backend.onCameraDisconnected((e) => events.push(`gone: ${e.reason}`));
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    await vi.waitFor(() => expect(events).toEqual(["gone: The camera was disconnected.", "cameras 0", "cameras 1"]));
    expect(backend.controls.isConnected()).toBe(false);
    // Once only.
    await backend.connectCamera(cam.id, false);
    await new Promise((r) => setTimeout(r, 20));
    expect(backend.controls.isConnected()).toBe(true);
  });

  it("is empty with the empty switch", async () => {
    const backend = make("empty");
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const catalog = await backend.loadCatalog([], () => undefined);
    expect(catalog.items).toEqual([]);
    expect(catalog.storages.filter((s) => s.isMedia)).toHaveLength(2);
  });

  it("moves files with progress, keeping protected ones on the camera", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const prot = items.find((i) => i.protected)!;
    const normal = items.find((i) => !i.protected && i.files.length === 2)!;
    const handles = [...normal.files, ...prot.files].map((f) => f.handle);
    const { outcome, events } = await runTransfer(backend, {
      handles,
      mode: "move",
      destinationDir: "/Users/sam/Pictures/OpenPTP",
      layout: "byDate",
      conflict: "skipIdentical",
      ignoreFreeSpace: false,
    });
    expect(events[0].type).toBe("started");
    expect(events.filter((e) => e.type === "progress").length).toBeGreaterThan(3);
    expect(outcome).toMatchObject({ moved: 2, notDeleted: 1, failed: 0, cancelled: false });
    expect(outcome.removedHandles.sort()).toEqual(normal.files.map((f) => f.handle).sort());
    expect(outcome.failures).toHaveLength(1);
    expect(outcome.failures[0]).toMatchObject({
      handle: prot.primary,
      kind: "writeProtected",
      message: "Copied, but the camera didn't delete it: This file is protected on the camera.",
    });
    expect(outcome.savedPaths[0]).toBe(`/Users/sam/Pictures/OpenPTP/${normal.capturedAt!.slice(0, 10)}/${normal.files[0].filename}`);
    expect(backend.controls.fileNames()).not.toContain(normal.files[0].filename);
    expect(backend.controls.fileNames()).toContain(prot.files[0].filename);
  });

  it("skips identical files on a second copy and renames under Rename", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const one = items.find((i) => i.files.length === 1 && i.kind === "photo")!;
    const req = {
      handles: [one.primary],
      mode: "copy" as const,
      destinationDir: "/Users/sam/Pictures/OpenPTP",
      layout: "flat" as const,
      conflict: "skipIdentical" as const,
      ignoreFreeSpace: false,
    };
    expect((await runTransfer(backend, req)).outcome.copied).toBe(1);
    expect((await runTransfer(backend, req)).outcome.skipped).toBe(1);
    const renamed = (await runTransfer(backend, { ...req, conflict: "rename" })).outcome;
    expect(renamed.copied).toBe(1);
    expect(renamed.savedPaths[0]).toMatch(/-1\.JPG$/);
  });

  it("cancels a running transfer", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const handles = items.slice(0, 10).flatMap((i) => i.files.map((f) => f.handle));
    let jobId = "";
    const outcome = await new Promise<TransferOutcome>((resolve) => {
      void backend
        .startTransfer(
          { handles, mode: "copy", destinationDir: "/tmp/x", layout: "flat", conflict: "rename", ignoreFreeSpace: false },
          (e) => {
            if (e.type === "progress" && e.fileIndex === 1) void backend.cancelTransfer(jobId);
            if (e.type === "finished") resolve(e.outcome);
          },
        )
        .then((id) => {
          jobId = id;
        });
    });
    expect(outcome.cancelled).toBe(true);
    expect(outcome.copied).toBeLessThan(handles.length);
  });

  it("refuses to delete protected files with writeProtected, and everything without DeleteObject", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const prot = items.find((i) => i.protected)!;
    const normal = items.find((i) => !i.protected)!;
    const outcome = await backend.deleteFiles([...prot.files, ...normal.files].map((f) => f.handle));
    expect(outcome.deleted).toEqual(normal.files.map((f) => f.handle));
    expect(outcome.failed).toEqual([
      {
        handle: prot.primary,
        filename: prot.files[0].filename,
        kind: "writeProtected",
        message: "This file is protected on the camera.",
        detail: "DeleteObject (0x100B) answered ObjectWriteProtected (0x200D)",
      },
    ]);

    const noDelete = make("nodelete");
    const [c2] = await noDelete.listCameras();
    const details = await noDelete.connectCamera(c2.id, false);
    expect(details.capabilities.canDelete).toBe(false);
    expect(details.capabilities.supportedOperations).not.toContain("0x100B");
    expect((await rejection(noDelete.deleteFiles([1]))).kind).toBe("unsupported");
  });

  it("is a camera that only allows copying with the nodelete switch, as its DeviceInfo and log say", async () => {
    const backend = make("nodelete");
    const [cam] = await backend.listCameras();
    const details = await backend.connectCamera(cam.id, false);
    expect(details.capabilities).toMatchObject({ canDelete: false, canPartialRead: true, canThumbnail: true });
    const diagnostics = await backend.diagnostics();
    expect(diagnostics.camera?.capabilities.canDelete).toBe(false);
    // As the real log words it (PtpCamera::open).
    expect(diagnostics.recentLog.join("\n")).toContain(
      `camera connected id=${cam.id} model=Example Camera X1 firmware=1.11 can_delete=false can_partial_read=true`,
    );
    expect(diagnostics.recentLog.join("\n")).toContain(`DeviceInfo: ${details.capabilities.supportedOperations.length} operations`);
    // The demo camera still deletes.
    await backend.disconnectCamera();
    expect((await backend.connectCamera(DEMO_CAMERA_ID, false)).capabilities.canDelete).toBe(true);

    const fresh = make();
    const [normal] = await fresh.listCameras();
    await fresh.connectCamera(normal.id, false);
    expect((await fresh.diagnostics()).recentLog.join("\n")).toContain("can_delete=true");
  });

  it("copies from a camera that only allows copying, leaving everything on it", async () => {
    const backend = make("nodelete");
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const before = backend.controls.fileNames().length;
    const handles = items.filter((i) => !i.protected).slice(0, 3).flatMap((i) => i.files.map((f) => f.handle));
    const { outcome } = await runTransfer(backend, { handles, mode: "copy", destinationDir: "/tmp/x", layout: "flat", conflict: "rename", ignoreFreeSpace: false });
    expect(outcome).toMatchObject({ copied: handles.length, moved: 0, notDeleted: 0, failed: 0, removedHandles: [] });
    expect(backend.controls.fileNames()).toHaveLength(before);
    expect(backend.controls.savedPaths()).toHaveLength(handles.length);
  });

  it("serves distinct SVG scenes, taller for portraits, cached per handle, broken when there's no thumbnail", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const landscape = items.find((i) => i.kind === "photo" && (i.files[0].width ?? 0) > (i.files[0].height ?? 0))!;
    const portrait = items.find((i) => i.kind === "photo" && (i.files[0].height ?? 0) > (i.files[0].width ?? 0))!;
    const url = backend.thumbnailUrl(1, landscape.primary, "v");
    expect(url.startsWith("data:image/svg+xml")).toBe(true);
    expect(backend.thumbnailUrl(1, landscape.primary, "v")).toBe(url);
    expect(decodeURIComponent(url)).toContain(landscape.baseName);
    expect(decodeURIComponent(backend.thumbnailUrl(1, portrait.primary, "v"))).toContain('width="213" height="320"');
    expect(decodeURIComponent(backend.previewUrl(1, landscape.primary, "v"))).toContain('width="3200" height="2133"');
    expect(decodeURIComponent(backend.fullUrl(1, landscape.primary, "v"))).toContain('width="6000" height="4000"');
    expect(backend.thumbnailUrl(1, landscape.primary, "v")).not.toBe(backend.thumbnailUrl(1, portrait.primary, "v"));
    const noThumb = items.find((i) => !i.files[0].hasThumbnail)!;
    expect(backend.thumbnailUrl(1, noThumb.primary, "v").startsWith("data:image/png")).toBe(true);
  });

  it("emits hotplug and disconnect events", async () => {
    const backend = make("nocamera");
    const changes: number[] = [];
    const gone: string[] = [];
    const un1 = await backend.onCamerasChanged((c) => changes.push(c.length));
    const un2 = await backend.onCameraDisconnected((e) => gone.push(e.reason));
    backend.controls.plug();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    backend.controls.unplug();
    expect(changes).toEqual([1, 0]);
    // The token the real backend sends, which the store turns into a sentence.
    expect(gone).toEqual(["unplugged"]);
    expect((await rejection(backend.loadCatalog([], () => undefined))).kind).toBe("notConnected");
    un1();
    un2();
    backend.controls.plug();
    expect(changes).toEqual([1, 0]);
  });

  it("validates settings like the Rust side", async () => {
    const backend = make();
    const s = await backend.getSettings();
    expect(s.destinationDir).toBe("/Users/sam/Pictures/OpenPTP");
    const saved = await backend.saveSettings({ ...s, cropQuality: 200, thumbnailSize: 20, cacheLimitMb: 5, cropSuffix: " " });
    expect(saved).toMatchObject({ cropQuality: 100, thumbnailSize: 96, cacheLimitMb: 256, cropSuffix: "_crop" });
  });

  it("rejects numbers the Rust types can't hold, as Tauri does", async () => {
    const backend = make();
    const s = await backend.getSettings();
    for (const [change, message] of [
      [{ cacheLimitMb: 1000.5 }, "invalid type: floating point `1000.5`, expected u64"],
      [{ cacheLimitMb: 1e21 }, "invalid type: floating point `1e+21`, expected u64"],
      [{ cacheLimitMb: Number.NaN }, "invalid type: null, expected u64"],
      [{ cropQuality: 300 }, "invalid value: integer `300`, expected u8"],
      [{ thumbnailSize: 168.5 }, "invalid type: floating point `168.5`, expected u32"],
    ] as const) {
      const err = await rejection(backend.saveSettings({ ...s, ...change }));
      expect(err).toEqual({ kind: "internal", message: `invalid args \`settings\` for command \`save_settings\`: ${message}`, detail: null });
    }
    expect(await backend.getSettings()).toEqual(s);
  });

  it("crops into the destination and deletes originals on request", async () => {
    const backend = make();
    const [cam] = await backend.listCameras();
    await backend.connectCamera(cam.id, false);
    const { items } = await backend.loadCatalog([], () => undefined);
    const target = items.find((i) => i.files.length === 2 && !i.protected)!;
    const result = await backend.cropAndSave({
      handle: target.primary,
      rect: { x: 0.1, y: 0.1, width: 0.5, height: 0.5 },
      rotateQuarterTurns: 1,
      flipHorizontal: false,
      quality: 90,
      destinationDir: "/Users/sam/Pictures/OpenPTP",
      fileName: null,
      deleteHandles: target.files.map((f) => f.handle),
    });
    expect(result.path).toBe(`/Users/sam/Pictures/OpenPTP/${target.baseName}_crop.jpg`);
    expect([result.width, result.height]).toEqual([
      Math.round((target.files[0].height ?? 0) * 0.5),
      Math.round((target.files[0].width ?? 0) * 0.5),
    ]);
    expect(result.deleted.sort()).toEqual(target.files.map((f) => f.handle).sort());
  });
});
