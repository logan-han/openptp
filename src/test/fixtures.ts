// Builders for catalogue data in unit tests.

import type { CameraDetails, CameraFile, FileFormat, PhotoItem } from "../lib/types";

let nextHandle = 1000;

export function file(filename: string, overrides: Partial<CameraFile> = {}): CameraFile {
  const ext = filename.split(".").pop()?.toLowerCase() ?? "";
  const format: FileFormat =
    ext === "jpg" ? "jpeg" : ext === "dng" ? "dng" : ext === "mov" ? "video" : ext === "pef" ? "raw" : "other";
  return {
    handle: nextHandle++,
    storageId: 1,
    parent: 0,
    folder: "DCIM/100MEDIA",
    filename,
    format,
    size: format === "dng" ? 40_000_000 : format === "video" ? 120_000_000 : 10_000_000,
    capturedAt: "2026-11-04T10:15:00",
    modifiedAt: "2026-11-04T10:15:00",
    width: 6192,
    height: 4128,
    protected: false,
    hasThumbnail: true,
    ...overrides,
  };
}

/** One shot from files; primary is the JPEG if present, else the RAW, else the first. */
export function item(files: CameraFile[], overrides: Partial<PhotoItem> = {}): PhotoItem {
  const primary =
    files.find((f) => f.format === "jpeg") ?? files.find((f) => f.format === "dng" || f.format === "raw") ?? files[0];
  const ordered = [primary, ...files.filter((f) => f !== primary)];
  return {
    id: `${primary.storageId}:${primary.handle}`,
    storageId: primary.storageId,
    folder: primary.folder,
    baseName: primary.filename.replace(/\.[^.]+$/, ""),
    kind: primary.format === "video" ? "video" : primary.format === "other" ? "other" : "photo",
    capturedAt: primary.capturedAt,
    primary: primary.handle,
    files: ordered,
    totalSize: ordered.reduce((n, f) => n + f.size, 0),
    protected: ordered.some((f) => f.protected),
    hasRaw: ordered.some((f) => f.format === "dng" || f.format === "raw"),
    hasJpeg: ordered.some((f) => f.format === "jpeg"),
    ...overrides,
  };
}

/** A JPEG-only, pair, RAW-only or video shot named `stem`, taken at `at`. */
export function shot(
  stem: string,
  type: "jpeg" | "pair" | "raw" | "video",
  at: string | null = "2026-11-04T10:15:00",
  overrides: Partial<CameraFile> = {},
): PhotoItem {
  const o = { capturedAt: at, modifiedAt: at, ...overrides };
  switch (type) {
    case "jpeg":
      return item([file(`${stem}.JPG`, o)]);
    case "raw":
      return item([file(`${stem}.DNG`, o)]);
    case "video":
      return item([file(`${stem}.MOV`, o)]);
    case "pair":
      return item([file(`${stem}.JPG`, o), file(`${stem}.DNG`, o)]);
  }
}

export function cameraDetails(overrides: Partial<CameraDetails> = {}): CameraDetails {
  return {
    summary: {
      id: "usb-1",
      manufacturer: "Example Imaging",
      model: "Example Camera X1",
      serial: "123",
      vendorId: 0x1209,
      productId: 0x0001,
      usbSpeed: "USB 2.0 (480 Mbit/s)",
      slowLink: false,
      isDemo: false,
    },
    firmware: "1.11",
    batteryPercent: 76,
    capabilities: {
      canDelete: true,
      canPartialRead: true,
      canThumbnail: true,
      canUpload: false,
      supportedOperations: ["0x100B"],
      vendorExtension: null,
    },
    storages: [
      { id: 1, label: "Internal memory", kind: "internal", capacityBytes: 53e9, freeBytes: 40e9, readOnly: false, isMedia: true },
      { id: 2, label: "SD card", kind: "removable", capacityBytes: 64e9, freeBytes: 60e9, readOnly: false, isMedia: true },
    ],
    session: 1,
    ...overrides,
  };
}

/** In-memory stand-in for localStorage. */
export function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  return {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => {
      data.set(k, v);
    },
    removeItem: (k: string) => {
      data.delete(k);
    },
    data,
  };
}
