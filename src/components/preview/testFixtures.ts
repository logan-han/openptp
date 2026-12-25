/** Test data and a mock backend for the preview tests (not part of the app bundle). */
import { vi } from "vitest";

import type { Backend } from "../../lib/backend/types";
import type { CameraFile, ExifSummary, ItemMetadata, PhotoItem, Settings } from "../../lib/types";

const STORAGE = 0x00010001;

/** The parts of the backend the viewer uses, as spies with sensible defaults. */
export function createApiMock(): Backend {
  const api: Partial<Backend> = {
    kind: "mock",
    previewUrl: vi.fn(
      (session: number, handle: number, v: string) => `openptp://localhost/${session}/preview/${handle}?v=${encodeURIComponent(v)}`,
    ),
    thumbnailUrl: vi.fn(
      (session: number, handle: number, v: string) => `openptp://localhost/${session}/thumb/${handle}?v=${encodeURIComponent(v)}`,
    ),
    fullUrl: vi.fn(
      (session: number, handle: number, v: string) => `openptp://localhost/${session}/full/${handle}?v=${encodeURIComponent(v)}`,
    ),
    // The backend gives no reason unless a test says otherwise.
    mediaProblem: vi.fn(async () => null),
    // Pending unless a test says otherwise.
    itemMetadata: vi.fn(() => new Promise<ItemMetadata>(() => {})),
    cropAndSave: vi.fn(),
    pickFolder: vi.fn(async () => null),
    openOriginal: vi.fn(async (_handle: number, reveal: boolean) => ({
      path: "/Users/me/Library/Caches/OpenPTP/originals/IMG_1234.MOV",
      revealed: reveal,
    })),
  };
  return api as Backend;
}

export function makeFile(overrides: Partial<CameraFile> = {}): CameraFile {
  return {
    handle: 101,
    storageId: STORAGE,
    parent: 7,
    folder: "DCIM/102MEDIA",
    filename: "IMG_1234.JPG",
    format: "jpeg",
    size: 12_345_678,
    capturedAt: "2026-11-04T15:42:10",
    modifiedAt: "2026-11-04T15:42:10",
    width: 6000,
    height: 4000,
    protected: false,
    hasThumbnail: true,
    ...overrides,
  };
}

function itemFrom(baseName: string, files: CameraFile[], overrides: Partial<PhotoItem> = {}): PhotoItem {
  const primary = files[0];
  return {
    id: `${STORAGE}:${primary.handle}`,
    storageId: STORAGE,
    folder: primary.folder,
    baseName,
    kind: primary.format === "video" ? "video" : "photo",
    capturedAt: primary.capturedAt,
    primary: primary.handle,
    files,
    totalSize: files.reduce((sum, f) => sum + f.size, 0),
    protected: files.some((f) => f.protected),
    hasRaw: files.some((f) => f.format === "dng" || f.format === "raw"),
    hasJpeg: files.some((f) => f.format === "jpeg"),
    ...overrides,
  };
}

function baseName(n: number): string {
  return `IMG_${String(1233 + n).padStart(4, "0")}`;
}

/** A JPEG photo: n = 1 gives IMG_1234.JPG. */
export function makeItem(n = 1, overrides: Partial<CameraFile> = {}): PhotoItem {
  const name = baseName(n);
  return itemFrom(name, [makeFile({ handle: 100 + n * 2, filename: `${name}.JPG`, ...overrides })]);
}

/** JPEG + DNG pair, JPEG first. */
export function makePairItem(n = 1): PhotoItem {
  const name = baseName(n);
  return itemFrom(name, [
    makeFile({ handle: 100 + n * 2, filename: `${name}.JPG` }),
    makeFile({ handle: 101 + n * 2, filename: `${name}.DNG`, format: "dng", size: 31_200_000 }),
  ]);
}

export function makeRawOnlyItem(n = 1): PhotoItem {
  const name = baseName(n);
  return itemFrom(name, [
    makeFile({ handle: 100 + n * 2, filename: `${name}.DNG`, format: "dng", size: 31_200_000, width: null, height: null }),
  ]);
}

export function makeVideoItem(n = 1, overrides: Partial<CameraFile> = {}): PhotoItem {
  const name = baseName(n);
  return itemFrom(name, [
    makeFile({ handle: 100 + n * 2, filename: `${name}.MOV`, format: "video", size: 412_000_000, width: 1920, height: 1080, ...overrides }),
  ]);
}

export function makeExif(overrides: Partial<ExifSummary> = {}): ExifSummary {
  return {
    make: "Example Imaging",
    model: "Example Camera X1",
    lens: "Example Zoom 16-60mm F2.8",
    focalLengthMm: 18.7,
    focalLength35mm: 28,
    fNumber: 2.8,
    exposureTime: "1/250",
    iso: 200,
    exposureBias: 0.7,
    capturedAt: "2026-11-04T15:42:10",
    width: 6000,
    height: 4000,
    orientation: 1,
    ...overrides,
  };
}

export function makeMetadata(
  item: PhotoItem,
  exif: Partial<ExifSummary> | null = {},
  cropSource: { width: number; height: number } | null = null,
): ItemMetadata {
  return {
    file: item.files[0],
    exif: exif === null ? null : makeExif(exif),
    cropSourceWidth: cropSource?.width ?? null,
    cropSourceHeight: cropSource?.height ?? null,
  };
}

export const SETTINGS: Settings = {
  destinationDir: "/Users/me/Pictures/OpenPTP",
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

/** Pretend an <img> finished loading with the given natural size. */
export function setNaturalSize(img: HTMLImageElement, width: number, height: number): void {
  Object.defineProperty(img, "naturalWidth", { value: width, configurable: true });
  Object.defineProperty(img, "naturalHeight", { value: height, configurable: true });
}

/**
 * jsdom has no layout: give elements matching `selector` a size so components that measure
 * themselves can be exercised. Returns a function that restores the original behaviour.
 */
export function fakeLayout(sizes: Record<string, { width: number; height: number }>): () => void {
  const original = HTMLElement.prototype.getBoundingClientRect;
  HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect(this: HTMLElement) {
    for (const [selector, size] of Object.entries(sizes)) {
      if (this.matches(selector)) {
        return {
          x: 0,
          y: 0,
          top: 0,
          left: 0,
          width: size.width,
          height: size.height,
          right: size.width,
          bottom: size.height,
          toJSON: () => ({}),
        } as DOMRect;
      }
    }
    return original.call(this);
  };
  return () => {
    HTMLElement.prototype.getBoundingClientRect = original;
  };
}
