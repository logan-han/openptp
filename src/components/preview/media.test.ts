import { afterEach, describe, expect, it, vi } from "vitest";

import {
  cacheBuster,
  canOpenOriginal,
  checkCropFileName,
  clearPreloaded,
  defaultCropFileName,
  cropSourceSize,
  fullResolutionSize,
  isCroppable,
  isPreloaded,
  isPreviewable,
  isRawOnly,
  preloadImage,
  previewSrc,
  primaryFile,
  thumbnailSrc,
} from "./media";
import {
  SETTINGS,
  makeFile,
  makeItem,
  makeMetadata,
  makePairItem,
  makeRawOnlyItem,
  makeVideoItem,
} from "./testFixtures";

vi.mock("../../lib/api", async () => {
  const { createApiMock } = await import("./testFixtures");
  return { api: createApiMock() };
});

describe("media URLs", () => {
  it("busts caches with the primary file's size and name", () => {
    const item = makePairItem(1);
    expect(primaryFile(item)?.filename).toBe("IMG_1234.JPG");
    expect(cacheBuster(item)).toBe("12345678-IMG_1234.JPG");
    expect(thumbnailSrc(7, item)).toBe("openptp://localhost/7/thumb/102?v=12345678-IMG_1234.JPG");
    expect(previewSrc(7, item)).toBe("openptp://localhost/7/preview/102?v=12345678-IMG_1234.JPG");
  });

  it("changes the cache buster for a retry", () => {
    const item = makeItem(1);
    expect(previewSrc(7, item, 2)).toBe(`openptp://localhost/7/preview/102?v=${encodeURIComponent("12345678-IMG_1234.JPG~retry2")}`);
  });

  it("finds the primary file by handle", () => {
    const item = makePairItem(1);
    const swapped = { ...item, files: [item.files[1], item.files[0]] };
    expect(primaryFile(swapped)?.filename).toBe("IMG_1234.JPG");
    expect(primaryFile({ ...item, files: [] })).toBeNull();
    expect(cacheBuster({ ...item, files: [] })).toBe(`${item.totalSize}-IMG_1234`);
  });
});

describe("what an item can do", () => {
  it("previews and crops JPEG, DNG and PNG photos", () => {
    expect(isPreviewable(makeItem(1))).toBe(true);
    expect(isCroppable(makeItem(1))).toBe(true);
    expect(isPreviewable(makeRawOnlyItem(1))).toBe(true);
    expect(isCroppable(makeRawOnlyItem(1))).toBe(true);
    expect(isCroppable(makeItem(1, { format: "png", filename: "IMG_1234.PNG" }))).toBe(true);
    const heif = makeItem(1, { format: "heif", filename: "IMG_1234.HEIC" });
    expect(isPreviewable(heif)).toBe(false);
    expect(isCroppable(heif)).toBe(false);
  });

  it("never previews or crops videos", () => {
    const video = makeVideoItem(1);
    expect(isPreviewable(video)).toBe(false);
    expect(isCroppable(video)).toBe(false);
    expect(canOpenOriginal(video)).toBe(true);
  });

  it("opens videos, RAW-only shots and unpreviewable files in the default app", () => {
    expect(isRawOnly(makeRawOnlyItem(1))).toBe(true);
    expect(canOpenOriginal(makeRawOnlyItem(1))).toBe(true);
    expect(canOpenOriginal(makePairItem(1))).toBe(false);
    expect(canOpenOriginal(makeItem(1))).toBe(false);
    expect(canOpenOriginal(makeItem(1, { format: "tiff", filename: "IMG_1234.TIF" }))).toBe(true);
  });
});

describe("crop file names", () => {
  it("defaults to the base name, suffix and .jpg", () => {
    expect(defaultCropFileName(makeItem(1), SETTINGS)).toBe("IMG_1234_crop.jpg");
    expect(defaultCropFileName({ ...makeItem(1), baseName: "" }, { cropSuffix: "-edit" })).toBe("IMG_1234-edit.jpg");
  });

  it("checks what the user typed", () => {
    expect(checkCropFileName("  holiday  ")).toEqual({ name: "holiday.jpg", error: null });
    expect(checkCropFileName("Beach.JPEG")).toEqual({ name: "Beach.JPEG", error: null });
    expect(checkCropFileName("IMG_1234_crop.jpg")).toEqual({ name: "IMG_1234_crop.jpg", error: null });
    expect(checkCropFileName("shot.png")).toEqual({ name: "shot.png.jpg", error: null });
    expect(checkCropFileName("   ").error).toBe("Enter a file name.");
    expect(checkCropFileName("a/b").error).toBe("Use a name without slashes.");
    expect(checkCropFileName("a\\b").error).toBe("Use a name without slashes.");
    expect(checkCropFileName(".secret").error).toMatch(/dot/);
  });
});

describe("fullResolutionSize", () => {
  it("prefers EXIF and applies the EXIF orientation", () => {
    const item = makeItem(1);
    expect(fullResolutionSize(item, makeMetadata(item, { width: 6192, height: 4128 }), null)).toEqual({
      width: 6192,
      height: 4128,
    });
    expect(fullResolutionSize(item, makeMetadata(item, { width: 6192, height: 4128, orientation: 6 }), null)).toEqual({
      width: 4128,
      height: 6192,
    });
  });

  it("follows the oriented preview when the reported size disagrees", () => {
    const item = makeItem(1);
    // Already-oriented EXIF sizes plus an orientation tag would swap twice; the preview decides.
    const meta = makeMetadata(item, { width: 4128, height: 6192, orientation: 6 });
    expect(fullResolutionSize(item, meta, { width: 2133, height: 3200 })).toEqual({ width: 4128, height: 6192 });
    expect(fullResolutionSize(item, null, { width: 2000, height: 3000 })).toEqual({ width: 4000, height: 6000 });
  });

  it("falls back to the camera's object info, then gives up", () => {
    const item = makeItem(1);
    expect(fullResolutionSize(item, makeMetadata(item, { width: null, height: null }), null)).toEqual({
      width: 6000,
      height: 4000,
    });
    expect(fullResolutionSize(item, null, null)).toEqual({ width: 6000, height: 4000 });
    expect(fullResolutionSize(makeRawOnlyItem(1), null, null)).toBeNull();
    const noSizes = makeItem(1, { width: 0, height: 0 });
    const bare = { file: makeFile({ width: null, height: null }), exif: null, cropSourceWidth: null, cropSourceHeight: null };
    expect(fullResolutionSize(noSizes, bare, null)).toBeNull();
  });
});

describe("cropSourceSize", () => {
  it("prefers the size the backend crops from", () => {
    const item = makeRawOnlyItem(1);
    // A DNG whose embedded preview is smaller than the RAW, shown portrait.
    const meta = makeMetadata(item, { width: 6192, height: 4128, orientation: 6 }, { width: 1600, height: 2400 });
    expect(cropSourceSize(item, meta, { width: 2133, height: 3200 })).toEqual({ width: 1600, height: 2400 });
  });

  it("falls back to the full-resolution size", () => {
    const item = makeItem(1);
    expect(cropSourceSize(item, makeMetadata(item, { width: 6192, height: 4128 }), null)).toEqual({ width: 6192, height: 4128 });
    expect(cropSourceSize(item, null, null)).toEqual({ width: 6000, height: 4000 });
  });
});

describe("preloading", () => {
  const created: FakeImage[] = [];

  class FakeImage {
    decoding = "auto";
    src = "";
    complete = false;
    naturalWidth = 0;
    onerror: (() => void) | null = null;
    constructor() {
      created.push(this);
    }
    decode() {
      return Promise.resolve();
    }
  }

  afterEach(() => {
    clearPreloaded();
    created.length = 0;
    vi.unstubAllGlobals();
  });

  it("reports a preview as preloaded once it has loaded", () => {
    vi.stubGlobal("Image", FakeImage);
    preloadImage("openptp://localhost/1/preview/2?v=a");
    expect(created).toHaveLength(1);
    expect(created[0].src).toBe("openptp://localhost/1/preview/2?v=a");
    expect(isPreloaded("openptp://localhost/1/preview/2?v=a")).toBe(false);
    created[0].complete = true;
    created[0].naturalWidth = 3200;
    expect(isPreloaded("openptp://localhost/1/preview/2?v=a")).toBe(true);
    // Asking again reuses the same image.
    preloadImage("openptp://localhost/1/preview/2?v=a");
    expect(created).toHaveLength(1);
  });

  it("keeps only the most recent few and forgets failures", () => {
    vi.stubGlobal("Image", FakeImage);
    for (let i = 0; i < 6; i += 1) preloadImage(`u${i}`);
    for (const img of created) {
      img.complete = true;
      img.naturalWidth = 10;
    }
    expect(isPreloaded("u0")).toBe(false);
    expect(isPreloaded("u1")).toBe(false);
    expect(isPreloaded("u5")).toBe(true);
    created[5].onerror?.();
    expect(isPreloaded("u5")).toBe(false);
    clearPreloaded();
    expect(isPreloaded("u4")).toBe(false);
  });
});
