import { afterEach, describe, expect, it, vi } from "vitest";

import {
  cacheBuster,
  checkCropFileName,
  clearPreloaded,
  defaultCropFileName,
  cropSource,
  cropSourceSize,
  fullPictureSize,
  fullResolutionSize,
  fullSrc,
  isCroppable,
  isPreloaded,
  isPreviewable,
  isRawOnly,
  originalAction,
  preloadImage,
  previewSrc,
  primaryFile,
  thumbnailSrc,
} from "./media";
import { outputSize } from "./cropMath";
import { INITIAL_CROP_STATE, cropReducer } from "./cropState";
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
    expect(fullSrc(7, item)).toBe("openptp://localhost/7/full/102?v=12345678-IMG_1234.JPG");
    expect(fullSrc(7, item, 1)).toBe(`openptp://localhost/7/full/102?v=${encodeURIComponent("12345678-IMG_1234.JPG~retry1")}`);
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
  it("previews and crops JPEG, PNG and RAW photos", () => {
    expect(isPreviewable(makeItem(1))).toBe(true);
    expect(isCroppable(makeItem(1))).toBe(true);
    expect(isPreviewable(makeRawOnlyItem(1))).toBe(true);
    expect(isCroppable(makeRawOnlyItem(1))).toBe(true);
    for (const [format, filename] of [["png", "IMG_1234.PNG"], ["raw", "IMG_1234.CR3"], ["raw", "IMG_1234.NEF"]] as const) {
      expect(isPreviewable(makeItem(1, { format, filename }))).toBe(true);
      expect(isCroppable(makeItem(1, { format, filename }))).toBe(true);
    }
    const heif = makeItem(1, { format: "heif", filename: "IMG_1234.HEIC" });
    expect(isPreviewable(heif)).toBe(false);
    expect(isCroppable(heif)).toBe(false);
  });

  it("never previews or crops videos", () => {
    const video = makeVideoItem(1);
    expect(isPreviewable(video)).toBe(false);
    expect(isCroppable(video)).toBe(false);
    expect(originalAction(video)).toBe("open");
  });

  it("opens videos, RAW-only shots and unpreviewable photos in the default app", () => {
    expect(isRawOnly(makeRawOnlyItem(1))).toBe(true);
    expect(originalAction(makeRawOnlyItem(1))).toBe("open");
    expect(originalAction(makePairItem(1))).toBeNull();
    expect(originalAction(makeItem(1))).toBeNull();
    expect(originalAction(makeItem(1, { format: "tiff", filename: "IMG_1234.TIF" }))).toBe("open");
    expect(originalAction(makeItem(1, { format: "raw", filename: "IMG_1234.CR3" }))).toBe("open");
  });

  it("shows any other file in the file manager, whatever format the camera says it is", () => {
    // Listed as a video by its PTP format code, but named to open in Terminal.
    const disguised = makeVideoItem(1, { filename: "NOTES.terminal" });
    expect(originalAction(disguised)).toBe("reveal");
    for (const filename of ["setup.jar", "link.fileloc", "site.webloc", "README", "MEMO.WAV", "IMG_1234.JPG.app"]) {
      expect(originalAction(makeItem(1, { format: "other", filename })), filename).toBe("reveal");
    }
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

describe("fullPictureSize", () => {
  const preview = { width: 3200, height: 2133 };

  it("is the size a crop is cut from", () => {
    const item = makeItem(1);
    expect(fullPictureSize(item, null, preview)).toEqual({ width: 6000, height: 4000 });
    const meta = makeMetadata(item, { width: 6192, height: 4128 }, { width: 6192, height: 4128 });
    expect(fullPictureSize(item, meta, preview)).toEqual({ width: 6192, height: 4128 });
    // The JPEG inside a RAW file can be smaller than the RAW.
    const raw = makeRawOnlyItem(1);
    const inside = makeMetadata(raw, { width: 7728, height: 5152 }, { width: 4416, height: 2944 });
    expect(fullPictureSize(raw, inside, preview)).toEqual({ width: 4416, height: 2944 });
  });

  it("is the preview's own size when that was never scaled down", () => {
    const raw = makeRawOnlyItem(1);
    const small = { width: 1616, height: 1080 };
    expect(fullPictureSize(raw, makeMetadata(raw, { width: 6000, height: 4000 }), small)).toEqual(small);
  });

  it("is unknown when nothing known fits the preview", () => {
    const item = makeItem(1, { width: null, height: null });
    expect(fullPictureSize(item, null, preview)).toBeNull();
    expect(fullPictureSize(item, null, null)).toBeNull();
    const square = makeMetadata(item, { width: 4000, height: 4000 }, { width: 4000, height: 4000 });
    expect(fullPictureSize(item, square, preview)).toBeNull();
    const smaller = makeMetadata(item, { width: 3000, height: 2000 }, { width: 3000, height: 2000 });
    expect(fullPictureSize(item, smaller, preview)).toBeNull();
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

  it("turns a size the backend turned twice back to the preview's shape", () => {
    // A JPEG whose frame header lies past the head the backend reads: it falls back to EXIF
    // sizes the camera already wrote upright, then turns them for orientation 6.
    const item = makeItem(1, { width: 600, height: 400 });
    const meta = makeMetadata(item, { width: 400, height: 600, orientation: 6 }, { width: 600, height: 400 });
    const preview = { width: 400, height: 600 };
    expect(cropSourceSize(item, meta, preview)).toEqual({ width: 400, height: 600 });
    expect(cropSourceSize(item, meta, preview)).toEqual(fullResolutionSize(item, meta, preview));
    expect(cropSource(item, meta, preview)).toEqual({ size: { width: 400, height: 600 }, exact: true, approximate: false });
    // A square crop in that frame comes out square from the 400 x 600 file.
    const space = cropSourceSize(item, meta, preview)!;
    const { rect } = cropReducer(INITIAL_CROP_STATE, { type: "preset", id: "1:1", frame: space, nativeFocalMm: 28 });
    expect(outputSize(rect, space)).toEqual({ width: 400, height: 400 });
    expect(Math.round(rect.width * 400)).toBe(Math.round(rect.height * 600));
  });

  it("uses the preview's own size when the backend's describes another picture", () => {
    // A DNG whose largest tagged preview doesn't decode, so the crop comes from a smaller one.
    const item = makeRawOnlyItem(1);
    const meta = makeMetadata(item, { width: 6000, height: 4000 }, { width: 3000, height: 4000 });
    expect(cropSource(item, meta, { width: 1200, height: 2000 })).toEqual({
      size: { width: 1200, height: 2000 },
      exact: false,
      approximate: true,
    });
    // Before the preview loads, the thumbnail only says which way round the picture is.
    expect(cropSource(item, meta, { width: 192, height: 320 }, null)).toEqual({
      size: { width: 3000, height: 4000 },
      exact: true,
      approximate: false,
    });
    // Rounding in a downscaled preview isn't a different picture.
    expect(cropSource(item, makeMetadata(item, {}, { width: 6000, height: 4000 }), { width: 3200, height: 2133 })?.exact).toBe(true);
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
