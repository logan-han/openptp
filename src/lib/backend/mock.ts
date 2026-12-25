import { apiError } from "../errors";
import { formatBytes } from "../format";
import { opensInDefaultApp } from "../fileTypes";
import { joinPath, layoutSubfolder } from "../paths";
import { detectPlatform, type Platform } from "../platform";
import {
  CROP_QUALITY_MAX,
  CROP_QUALITY_MIN,
  DEFAULT_SETTINGS,
  MIN_CACHE_LIMIT_MB,
  THUMBNAIL_SIZE_MAX,
  THUMBNAIL_SIZE_MIN,
} from "../settings";
import {
  DEMO_CAMERA_ID,
  type ApiError,
  type CameraDetails,
  type CameraDisconnectedEvent,
  type CameraFile,
  type CameraSummary,
  type Capabilities,
  type Catalog,
  type CatalogProgress,
  type CropRequest,
  type CropResult,
  type DeleteOutcome,
  type Diagnostics,
  type FileFailure,
  type FileFormat,
  type FileStatus,
  type ItemMetadata,
  type PhotoItem,
  type Settings,
  type TransferEvent,
  type TransferOutcome,
  type TransferRequest,
} from "../types";
import {
  SENSOR_LONG_SIDE,
  SENSOR_SHORT_SIDE,
  buildDataset,
  buildItems,
  shotKey,
  type DatasetVariant,
  type MockDataset,
  type MockShot,
  type MockStorage,
} from "./mockData";
import { prng, sceneSvg, svgDataUrl } from "./mockScene";
import { MOCK_APP_VERSION, createMockUpdater, type MockUpdates } from "./mockUpdater";
import type { Backend, OpenedOriginal, Unlisten } from "./types";

/**
 * In-browser fake backend for `pnpm dev` in a normal browser, unit tests and Playwright.
 * Simulates a fictional camera (the Example Camera X1 by Example Imaging) with internal memory
 * and an SD card, 150 items (JPEG-only, RAW+JPEG pairs, RAW-only, portraits, 2 protected files,
 * 3 videos) shot at focal lengths from 24 to 85 mm equivalent, plus a hidden store that holds
 * no photos, realistic latency (catalogue about 1 s, transfers about 40 MB/s, deletes about
 * 100 ms per file), transfer progress and the camera's refusals. Media URLs are generated SVG
 * scenes.
 *
 * The catalogue streams like the real one: each storage's object count once it is listed, then
 * the shots newest first as they are read (a RAW+JPEG pair once both files are), in batches of
 * about 50 files or every 250 ms, then the whole listing as the answer. Each storage's listing
 * is saved. On a new connection, a storage that lists exactly what it did then (the same
 * objects and free space) comes from the saved listing, all at once (`fromCache`), without
 * being read again; a refresh always reads the camera.
 *
 * Behaviour switches via URL query parameters, combinable with commas (`?mock=nodelete,slow`):
 * `exclusive` (the system holds the camera: connecting without releaseSystemHold fails with
 * exclusiveAccess until it has been released once, as with macOS's ptpcamerad),
 * `permission`, `nocamera`, `empty`, `nodelete` (a camera that only allows copying: DeviceInfo
 * leaves out DeleteObject, so the app shows Copy only), `slow` (10x latency),
 * `big` (about 3,000 items), `slowlink` (USB 1.1 link), `cached` (OpenPTP saved the camera's
 * listings on an earlier connection and nothing has changed since, so the first look comes from
 * them), `dropoff` (the camera drops off the bus 150 ms after its first connect and comes
 * back 2 s later), `diskfull` (the computer's disk has 60 MB left) and `copied` (OpenPTP copied
 * all but the newest day's photos on an earlier connection). In-app updates
 * (src/lib/backend/mockUpdater.ts) find nothing newer unless `update` (a newer version),
 * `updateerror` (checking fails), `installerror` (a newer version that fails to install) or
 * `flatpak` (no in-app updates). In dev builds `window.__openptpMock` (see {@link MockControls})
 * lets tests plug and unplug the camera.
 */

export type MockSwitch =
  | "exclusive"
  | "permission"
  | "nocamera"
  | "empty"
  | "nodelete"
  | "slow"
  | "big"
  | "slowlink"
  | "cached"
  | "dropoff"
  | "diskfull"
  | "copied"
  | "update"
  | "updateerror"
  | "installerror"
  | "flatpak";

const SWITCHES: ReadonlySet<string> = new Set<MockSwitch>([
  "exclusive",
  "permission",
  "nocamera",
  "empty",
  "nodelete",
  "slow",
  "big",
  "slowlink",
  "cached",
  "dropoff",
  "diskfull",
  "copied",
  "update",
  "updateerror",
  "installerror",
  "flatpak",
]);

/** Formats the backend crops: the picture itself, or the JPEG inside a RAW file. */
const CROPPABLE: ReadonlySet<FileFormat> = new Set<FileFormat>(["jpeg", "dng", "raw", "png"]);

/** Long and short side of the pictures, as the backend makes them for a photo of the mock's size. */
const MEDIA_SIZES = {
  thumb: [320, 213],
  preview: [3200, 2133],
  full: [SENSOR_LONG_SIDE, SENSOR_SHORT_SIDE],
} as const;

/** Switches from a query string: `?mock=a,b` or `?mock=a&mock=b`. Unknown names are ignored. */
export function parseMockSwitches(search: string): Set<MockSwitch> {
  const out = new Set<MockSwitch>();
  const params = new URLSearchParams(search);
  for (const value of params.getAll("mock")) {
    for (const part of value.split(",")) {
      const name = part.trim().toLowerCase();
      if (SWITCHES.has(name)) out.add(name as MockSwitch);
    }
  }
  return out;
}

export interface MockOptions {
  switches: Iterable<MockSwitch>;
  /** Multiplies every simulated delay: 1 normal, 10 slow, 0 instant (unit tests). */
  latencyScale?: number;
  platform?: Platform;
}

/** The mock's own camera (`"main"`, plugged in unless `nocamera`) or a second one (`"other"`). */
export type MockCameraName = "main" | "other";

/** Test hooks, exposed as `window.__openptpMock` in dev builds. */
export interface MockControls {
  /** Plug a camera in: the main camera by default. */
  plug(which?: MockCameraName): void;
  /** Unplug a camera; when it was connected, the app gets `camera-disconnected`. */
  unplug(which?: MockCameraName): void;
  /** The connected camera drops off the bus without being unplugged (cable glitch). */
  dropConnection(reason?: string): void;
  /**
   * The main camera's card is formatted in the camera and filled again with numbering reset:
   * the same names and handles, but new photos taken later, of other sizes. Call it while the
   * camera is unplugged.
   */
  reuseCard(): void;
  /** What the fake camera holds right now, for assertions. */
  fileNames(storageId?: number): string[];
  isConnected(): boolean;
  /** Paths "written" on the fake computer. */
  savedPaths(): string[];
  revealedPaths(): string[];
  /** Checks for updates so far, and restarts into an installed update. */
  updateChecks(): number;
  relaunchCount(): number;
  /** Update problems the app wrote to its log. */
  loggedUpdateProblems(): string[];
}

export type MockBackend = Backend & { readonly controls: MockControls };

const MAIN_ID = "usb-14200000";
const OTHER_ID = "usb-14300000";

/**
 * A clearly fictional camera. Its USB id is pid.codes' test VID/PID 1209:0001, which is only for
 * private testing and must never ship on a device, so it can't be mistaken for a real camera.
 */
const MAIN_SUMMARY: CameraSummary = {
  id: MAIN_ID,
  manufacturer: "Example Imaging",
  model: "Example Camera X1",
  serial: "0128763",
  vendorId: 0x1209,
  productId: 0x0001,
  usbSpeed: "USB 2.0 (480 Mbit/s)",
  slowLink: false,
  isDemo: false,
};

/** A second camera that reports no product name, so it is listed by its USB id. */
const OTHER_SUMMARY: CameraSummary = {
  id: OTHER_ID,
  manufacturer: null,
  model: "Camera (1d6b:0104)",
  serial: null,
  vendorId: 0x1d6b,
  productId: 0x0104,
  usbSpeed: "USB 2.0 (480 Mbit/s)",
  slowLink: false,
  isDemo: false,
};

/** As the Rust demo camera reports itself (MockOptions::demo). */
const DEMO_SUMMARY: CameraSummary = {
  id: DEMO_CAMERA_ID,
  manufacturer: null,
  model: "OpenPTP Demo Camera",
  serial: "DEMO0001",
  vendorId: 0,
  productId: 0,
  usbSpeed: null,
  slowLink: false,
  isDemo: true,
};

interface ExifTags {
  make: string;
  model: string;
  lens: string | null;
  /** Focal length times this is the 35 mm equivalent. */
  cropFactor: number;
}

/** What the main camera writes into its photos: an APS-C body with a 16-60 mm zoom. */
const MAIN_EXIF: ExifTags = { make: "Example Imaging", model: "Example Camera X1", lens: "Example Zoom 16-60mm F2.8", cropFactor: 1.5 };
/** The tags of the Rust demo camera's photos, which name no lens. */
const DEMO_EXIF: ExifTags = { make: "OpenPTP", model: "Demo Camera", lens: null, cropFactor: 1.5 };

/** "1209", as USB ids are written. */
const hex4 = (n: number) => n.toString(16).padStart(4, "0");

const BASE_OPERATIONS = [
  "0x1001",
  "0x1002",
  "0x1003",
  "0x1004",
  "0x1005",
  "0x1006",
  "0x1007",
  "0x1008",
  "0x1009",
  "0x100A",
  "0x100B",
  "0x1014",
  "0x1015",
  "0x1016",
  "0x101B",
  "0x9801",
  "0x9802",
  "0x9803",
  "0x9805",
];

/** Settings::default() from crates/openptp-core/src/settings.rs. */
export function defaultMockSettings(platform: Platform): Settings {
  return { ...DEFAULT_SETTINGS, destinationDir: `${homeFor(platform)}/Pictures/OpenPTP` };
}

function homeFor(platform: Platform): string {
  return platform === "macos" ? "/Users/sam" : "/home/sam";
}

/**
 * Why Tauri can't turn a number into an unsigned Rust field, worded as serde words it, or null
 * when it can. JSON has no NaN or infinity, so those arrive as null.
 */
function unsignedProblem(value: number, rustType: "u8" | "u32" | "u64"): string | null {
  const limit = 2 ** (rustType === "u8" ? 8 : rustType === "u32" ? 32 : 64);
  if (!Number.isFinite(value)) return `invalid type: null, expected ${rustType}`;
  // serde_json reads a number too big for a u64 as a float.
  if (!Number.isInteger(value) || (rustType === "u64" && value >= limit)) {
    return `invalid type: floating point \`${value}\`, expected ${rustType}`;
  }
  if (value < 0 || value >= limit) return `invalid value: integer \`${value}\`, expected ${rustType}`;
  return null;
}

/** Fields Tauri rejects before Settings::save() sees them, with the error Tauri sends back. */
function settingsArgumentError(s: Settings): ApiError | null {
  const problem =
    unsignedProblem(s.cropQuality, "u8") ?? unsignedProblem(s.thumbnailSize, "u32") ?? unsignedProblem(s.cacheLimitMb, "u64");
  // Tauri rejects with a plain string, which the real backend reports as an internal error.
  return problem ? apiError("internal", `invalid args \`settings\` for command \`save_settings\`: ${problem}`) : null;
}

/** Settings::save() validation, mirrored. */
function clampSettings(s: Settings, fallback: Settings): Settings {
  const clamp = (n: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, Math.round(Number.isFinite(n) ? n : lo)));
  return {
    ...s,
    destinationDir: s.destinationDir.trim() || fallback.destinationDir,
    cropQuality: clamp(s.cropQuality, CROP_QUALITY_MIN, CROP_QUALITY_MAX),
    cropSuffix: s.cropSuffix.trim() || fallback.cropSuffix,
    thumbnailSize: clamp(s.thumbnailSize, THUMBNAIL_SIZE_MIN, THUMBNAIL_SIZE_MAX),
    cacheLimitMb: Math.max(MIN_CACHE_LIMIT_MB, s.cacheLimitMb),
  };
}

function createEmitter<T>() {
  const listeners = new Set<(value: T) => void>();
  return {
    on(cb: (value: T) => void): Unlisten {
      listeners.add(cb);
      return () => {
        listeners.delete(cb);
      };
    },
    emit(value: T) {
      for (const cb of [...listeners]) cb(value);
    },
  };
}

const MB = 1_000_000;
/** ~40 MB/s, a typical real-world USB 2.0 rate. */
const CHUNK_BYTES = 4 * MB;
const CHUNK_MS = 100;

/** What the computer's disk has left with the `diskfull` switch. */
const LITTLE_ROOM = 60 * MB;

const BROKEN_IMAGE = "data:image/png;base64,iVBORw0KGgo=";
/** The Rust side's wording, so the UI shows the same sentences against the mock. */
const CANT_DELETE = "This camera doesn't allow deleting files over USB.";
const DISCONNECTED = "The camera was disconnected.";
const DISK_FULL = "The destination disk is full.";

/**
 * The permission error the core gives on Linux: the explanation as the message
 * (`release::linux_permission_message`) and, as the detail, exactly the commands to paste
 * into a terminal, on one line (`release::linux_permission_help`).
 */
function linuxPermissionError(vendorId: number): ApiError {
  const vid = hex4(vendorId);
  const rule = `SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="${vid}", TAG+="uaccess"`;
  return apiError(
    "permissionDenied",
    `Your user isn't allowed to access the camera over USB. Linux needs a udev rule for this camera's maker (USB vendor ${vid}). The OpenPTP .deb and .rpm packages install one for standard PTP and MTP cameras; for other installs, or a camera that rule doesn't cover, run the command, then unplug the camera and plug it back in.`,
    `echo '${rule}' | sudo tee /etc/udev/rules.d/60-openptp-camera-${vid}.rules > /dev/null && sudo udevadm control --reload-rules`,
  );
}

/** `days` days after `stamp` ("YYYY-MM-DDTHH:MM:SS", maybe with an offset), at the same time of day. */
function daysLater(stamp: string | null, days: number): string | null {
  if (!stamp) return stamp;
  const [y, m, d] = stamp.slice(0, 10).split("-").map(Number);
  const t = new Date(Date.UTC(y, m - 1, d + days));
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${t.getUTCFullYear()}-${pad(t.getUTCMonth() + 1)}-${pad(t.getUTCDate())}${stamp.slice(10)}`;
}

const sanitiseName = (name: string) => name.replace(/[/\\\0]/g, "_").replace(/^\.+/, "") || "file";

/** A storage's objects: its files, their folders and the DCIM folder they sit in. */
function objectCount(storage: MockStorage): number {
  if (storage.files.length === 0) return 0;
  return storage.files.length + new Set(storage.files.map((f) => f.folder)).size + 1;
}

/**
 * What shows that a storage hasn't changed since it was listed, as the app's saved listings
 * keep it: every object the camera lists (its files and their folders) and the free space.
 */
function fingerprint(storage: MockStorage): string {
  const handles = storage.files.map((f) => f.handle).sort((a, b) => a - b);
  const folders = [...new Set(storage.files.map((f) => f.folder))].sort();
  return JSON.stringify([handles, folders, storage.summary.freeBytes]);
}

/** What the app's copy history tells a camera's file by (crates/openptp-core/src/history.rs). */
const copiedKey = (f: CameraFile) => `${f.filename}/${f.size}/${(f.capturedAt ?? f.modifiedAt ?? "").slice(0, 19)}`;

/** A storage's listing as saved for the next look: what the camera listed then, and its files. */
interface SavedListing {
  fingerprint: string;
  files: CameraFile[];
}

/** Streamed shots go out in batches of about this many files, as the real catalogue sends them... */
const STREAM_BATCH_FILES = 50;
/** ...or at least this often while shots are waiting, in ms. */
const STREAM_BATCH_MS = 250;
/** One listing of a storage's objects (GetObjectHandles), in ms. */
const LISTING_MS = 60;

export function createMockBackend(options: MockOptions): MockBackend {
  const switches = new Set(options.switches);
  const platform = options.platform ?? detectPlatform();
  const scale = options.latencyScale ?? (switches.has("slow") ? 10 : 1);
  const canDelete = !switches.has("nodelete");
  const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms * scale));

  const camerasChanged = createEmitter<CameraSummary[]>();
  const disconnected = createEmitter<CameraDisconnectedEvent>();

  const updates: MockUpdates = switches.has("installerror")
    ? "installFails"
    : switches.has("updateerror")
      ? "checkFails"
      : switches.has("update")
        ? "available"
        : "none";
  const updater = createMockUpdater({ updates, flatpak: switches.has("flatpak"), sleep });

  const mainSummary: CameraSummary = switches.has("slowlink")
    ? { ...MAIN_SUMMARY, usbSpeed: "USB 1.1 (12 Mbit/s)", slowLink: true }
    : MAIN_SUMMARY;

  const plugged = new Set<string>(switches.has("nocamera") ? [] : [MAIN_ID]);
  let exclusiveArmed = switches.has("exclusive");
  let session = 0;
  let connected: { id: string; summary: CameraSummary; dataset: MockDataset } | null = null;
  let settings = defaultMockSettings(platform);
  const defaults = defaultMockSettings(platform);

  // The camera's contents live as long as the page, so a refresh after a move shows the move.
  const datasets = new Map<string, MockDataset>();
  const datasetFor = (id: string): MockDataset => {
    let ds = datasets.get(id);
    if (!ds) {
      const variant: DatasetVariant =
        id === DEMO_CAMERA_ID ? "demo" : switches.has("empty") ? "empty" : switches.has("big") ? "big" : "standard";
      ds = buildDataset(variant);
      datasets.set(id, ds);
    }
    return ds;
  };

  /** Saved listings, by "<camera id>/<storage id>", as the app keeps them in its cache. */
  const savedListings = new Map<string, SavedListing>();
  /** The session each storage was last listed on: a saved listing only stands in for the first. */
  const listedOn = new Map<string, number>();
  if (switches.has("cached")) {
    for (const storage of datasetFor(MAIN_ID).storages) {
      if (!storage.summary.isMedia) continue;
      savedListings.set(`${MAIN_ID}/${storage.summary.id}`, { fingerprint: fingerprint(storage), files: storage.files.slice() });
    }
  }
  let dropOffArmed = switches.has("dropoff");

  /** Files copied from each camera, by {@link copiedKey}: the app keeps these for good. */
  const copyHistory = new Map<string, Set<string>>();
  const historyOf = (cameraId: string): Set<string> => {
    let known = copyHistory.get(cameraId);
    if (!known) copyHistory.set(cameraId, (known = new Set()));
    return known;
  };
  if (switches.has("copied")) {
    const files = datasetFor(MAIN_ID).storages.flatMap((s) => s.files);
    const newestDay = files.map((f) => f.capturedAt?.slice(0, 10) ?? "").sort().at(-1);
    for (const f of files) if (f.capturedAt?.slice(0, 10) !== newestDay) historyOf(MAIN_ID).add(copiedKey(f));
  }

  const disk = new Map<string, number>();
  let diskFree = switches.has("diskfull") ? LITTLE_ROOM : Number.POSITIVE_INFINITY;
  const saved: string[] = [];
  const revealed: string[] = [];
  const jobs = new Map<string, { cancelled: boolean }>();
  let jobCounter = 0;
  const mediaCaches = { thumb: new Map<number, string>(), preview: new Map<number, string>(), full: new Map<number, string>() };
  const forgetPictures = () => Object.values(mediaCaches).forEach((cache) => cache.clear());

  const summaries = (): CameraSummary[] =>
    [...plugged].map((id) => (id === MAIN_ID ? mainSummary : OTHER_SUMMARY)).sort((a, b) => a.id.localeCompare(b.id));

  const requireConnected = () => {
    if (!connected) throw apiError("notConnected", "No camera is connected.");
    if (!connected.summary.isDemo && !plugged.has(connected.id)) {
      throw apiError("disconnected", "The camera was disconnected.", "USB device is gone (LIBUSB_ERROR_NO_DEVICE)");
    }
    return connected;
  };

  const capabilities = (summary: CameraSummary): Capabilities => {
    const ops = canDelete || summary.isDemo ? BASE_OPERATIONS : BASE_OPERATIONS.filter((op) => op !== "0x100B");
    return {
      canDelete: canDelete || summary.isDemo,
      canPartialRead: true,
      canThumbnail: true,
      canUpload: false,
      supportedOperations: ops,
      vendorExtension: summary.isDemo ? null : "microsoft.com: 1.0",
    };
  };

  const details = (): CameraDetails => {
    const c = requireConnected();
    return {
      summary: c.summary,
      firmware: c.summary.isDemo ? "1.00" : "1.11",
      batteryPercent: 76,
      capabilities: capabilities(c.summary),
      storages: c.dataset.storages.map((s) => ({ ...s.summary })),
      session,
    };
  };

  const findFile = (handle: number): { file: CameraFile; storage: MockDataset["storages"][number] } | null => {
    if (!connected) return null;
    for (const storage of connected.dataset.storages) {
      const file = storage.files.find((f) => f.handle === handle);
      if (file) return { file, storage };
    }
    return null;
  };

  const shotFor = (file: CameraFile): MockShot | undefined => {
    if (!connected) return undefined;
    const stem = file.filename.replace(/\.[^.]+$/, "");
    return connected.dataset.shots.get(shotKey(file.storageId, stem));
  };

  const removeFile = (handle: number) => {
    const hit = findFile(handle);
    if (!hit) return;
    hit.storage.files = hit.storage.files.filter((f) => f.handle !== handle);
    hit.storage.summary = { ...hit.storage.summary, freeBytes: hit.storage.summary.freeBytes + hit.file.size };
  };

  const cameraGone = () => connected !== null && !connected.summary.isDemo && !plugged.has(connected.id);

  /**
   * The `dropoff` switch: the camera leaves the bus moments after it was opened, then comes
   * back, as some cameras do while they get ready. As the real app sees it: the connection is
   * lost first, the camera list changes later, and the camera returns a while after that.
   */
  const dropOffAndReturn = async (link: NonNullable<typeof connected>) => {
    await sleep(150);
    if (connected !== link) return;
    connected = null;
    plugged.delete(link.id);
    disconnected.emit({ id: link.id, reason: DISCONNECTED });
    await sleep(800);
    camerasChanged.emit(summaries());
    await sleep(1200);
    plugged.add(link.id);
    camerasChanged.emit(summaries());
  };

  /** Delete one file the way the camera would, throwing ApiErrors like the Rust side. */
  const deleteOne = async (handle: number) => {
    const hit = findFile(handle);
    if (!hit) throw apiError("notFound", "That file isn't on the camera any more.");
    await sleep(100);
    const c = requireConnected();
    if (!capabilities(c.summary).canDelete) {
      throw apiError("unsupported", CANT_DELETE, "DeleteObject (0x100B) is not in DeviceInfo.OperationsSupported");
    }
    if (hit.file.protected || hit.storage.summary.readOnly) {
      throw apiError(
        "writeProtected",
        "This file is protected on the camera.",
        "DeleteObject (0x100B) answered ObjectWriteProtected (0x200D)",
      );
    }
    removeFile(handle);
  };

  const gone = (): ApiError => ({ kind: "disconnected", message: DISCONNECTED, detail: null });

  /** A FileFailure the way the Rust side reports one. */
  const failureOf = (handle: number, filename: string, e: ApiError): FileFailure => ({
    handle,
    filename,
    kind: e.kind,
    message: e.message,
    detail: e.detail,
  });

  /** Pick a free name the way naming::resolve_conflict does for Rename. */
  const freePath = (dir: string, filename: string): string => {
    const dot = filename.lastIndexOf(".");
    const stem = dot > 0 ? filename.slice(0, dot) : filename;
    const ext = dot > 0 ? filename.slice(dot) : "";
    for (let n = 1; ; n++) {
      const candidate = joinPath(dir, `${stem}-${n}${ext}`);
      if (!disk.has(candidate)) return candidate;
    }
  };

  /** transfer::check_room for the fake disk: a file the folder already has needs no room. */
  const checkRoom = (files: readonly CameraFile[], req: TransferRequest) => {
    const needed = files
      .filter((f) => {
        const target = joinPath(req.destinationDir, layoutSubfolder(req.layout, dayOf(f), f.folder), sanitiseName(f.filename));
        return !(req.conflict === "skipIdentical" && req.mode === "copy" && disk.get(target) === f.size);
      })
      .reduce((n, f) => n + f.size, 0);
    if (needed <= diskFree) return;
    throw apiError(
      "diskFull",
      `There isn't enough room on the disk: this needs ${formatBytes(needed)}, and ${formatBytes(diskFree)} is free. Free some up, or choose another folder.`,
      `${req.destinationDir}: ${needed} bytes needed, ${diskFree} free`,
    );
  };

  const dayOf = (file: CameraFile) => (file.capturedAt ?? file.modifiedAt ?? "2026-11-04").slice(0, 10);

  const runTransfer = async (jobId: string, files: CameraFile[], req: TransferRequest, emit: (e: TransferEvent) => void) => {
    const job = jobs.get(jobId)!;
    const history = historyOf(connected?.id ?? MAIN_ID);
    const bytesTotal = files.reduce((n, f) => n + f.size, 0);
    const fileCount = files.length;
    const outcome: TransferOutcome = {
      jobId,
      mode: req.mode,
      copied: 0,
      moved: 0,
      skipped: 0,
      notDeleted: 0,
      failed: 0,
      bytesTransferred: 0,
      cancelled: false,
      destinationDir: req.destinationDir,
      failures: [],
      removedHandles: [],
      savedPaths: [],
    };
    await sleep(40);
    emit({ type: "started", jobId, fileCount, bytesTotal });
    let bytesDone = 0;
    const done = (file: CameraFile, status: FileStatus, path: string | null, message: string | null) => {
      const onComputer = status !== "failed";
      if (onComputer) history.add(copiedKey(file));
      emit({ type: "fileDone", jobId, handle: file.handle, filename: file.filename, status, path, message, onComputer });
    };
    /** A failed or copiedNotDeleted file: counted in the outcome's failures, as in Rust. */
    const problem = (file: CameraFile, status: "failed" | "copiedNotDeleted", path: string | null, e: ApiError) => {
      outcome.failures.push(failureOf(file.handle, file.filename, e));
      done(file, status, path, e.message);
    };

    for (let index = 0; index < files.length; index++) {
      const file = files[index];
      if (job.cancelled) {
        outcome.cancelled = true;
        break;
      }
      if (cameraGone()) {
        outcome.failed += 1;
        problem(file, "failed", null, gone());
        continue;
      }
      const dir = joinPath(req.destinationDir, layoutSubfolder(req.layout, dayOf(file), file.folder));
      const name = sanitiseName(file.filename);
      let target = joinPath(dir, name);
      let identical = false;
      const existing = disk.get(target);
      if (existing !== undefined) {
        if (req.conflict === "overwrite") identical = false;
        else if (req.conflict === "skipIdentical" && existing === file.size) identical = true;
        else target = freePath(dir, name);
      }
      if (identical && req.mode === "copy") {
        outcome.skipped += 1;
        outcome.savedPaths.push(target);
        bytesDone += file.size;
        emit({
          type: "progress",
          jobId,
          fileIndex: index,
          fileCount,
          currentFile: file.filename,
          bytesDone,
          bytesTotal,
          fileBytesDone: file.size,
          fileBytesTotal: file.size,
        });
        done(file, "skipped", target, "Already in the destination folder.");
        continue;
      }
      if (file.size > diskFree) {
        outcome.failed += 1;
        bytesDone += file.size;
        problem(file, "failed", null, apiError("diskFull", DISK_FULL, `${dir}: the file is ${file.size} bytes and ${diskFree} are free`));
        continue;
      }
      // Download (or, for an identical file before a move, read back to verify) in chunks.
      let fileDone = 0;
      let failed: ApiError | null = null;
      emit({
        type: "progress",
        jobId,
        fileIndex: index,
        fileCount,
        currentFile: file.filename,
        bytesDone,
        bytesTotal,
        fileBytesDone: 0,
        fileBytesTotal: file.size,
      });
      while (fileDone < file.size) {
        await sleep(CHUNK_MS);
        if (job.cancelled) break;
        if (cameraGone()) {
          failed = gone();
          break;
        }
        const chunk = Math.min(CHUNK_BYTES, file.size - fileDone);
        fileDone += chunk;
        bytesDone += chunk;
        emit({
          type: "progress",
          jobId,
          fileIndex: index,
          fileCount,
          currentFile: file.filename,
          bytesDone,
          bytesTotal,
          fileBytesDone: fileDone,
          fileBytesTotal: file.size,
        });
      }
      if (failed) {
        outcome.failed += 1;
        problem(file, "failed", null, failed);
        continue;
      }
      if (fileDone < file.size) {
        // Cancelled mid-file: the partial download is thrown away.
        outcome.cancelled = true;
        break;
      }
      disk.set(target, file.size);
      diskFree -= file.size;
      saved.push(target);
      outcome.savedPaths.push(target);
      outcome.bytesTransferred += file.size;
      if (req.mode === "copy") {
        outcome.copied += 1;
        done(file, "copied", target, null);
        continue;
      }
      try {
        await deleteOne(file.handle);
        outcome.moved += 1;
        outcome.removedHandles.push(file.handle);
        done(file, "moved", target, null);
      } catch (err) {
        const e = err as ApiError;
        outcome.notDeleted += 1;
        problem(file, "copiedNotDeleted", target, { ...e, message: `Copied, but the camera didn't delete it: ${e.message}` });
      }
    }
    jobs.delete(jobId);
    emit({ type: "finished", jobId, outcome });
  };

  const exifFor = (file: CameraFile, shot: MockShot | undefined): ItemMetadata["exif"] => {
    if (file.format === "video" || file.format === "other") return null;
    const r = prng(shot?.seed ?? file.handle);
    const apertures = [2.8, 3.5, 4, 5.6, 8, 11];
    const shutters = ["1/4000", "1/2000", "1/1000", "1/500", "1/250", "1/125", "1/60", "1/30", "1/15"];
    const isos = [200, 400, 800, 1600, 3200, 6400];
    const night = shot ? shot.hour < 6 || shot.hour >= 20 : false;
    const tags = connected?.summary.isDemo ? DEMO_EXIF : MAIN_EXIF;
    const focal35 = shot?.focalLength35mm ?? null;
    return {
      make: tags.make,
      model: tags.model,
      lens: tags.lens,
      focalLengthMm: focal35 === null ? null : Math.round((focal35 / tags.cropFactor) * 10) / 10,
      focalLength35mm: focal35,
      fNumber: apertures[Math.floor(r() * apertures.length)],
      exposureTime: shutters[Math.floor(r() * (night ? 3 : shutters.length)) + (night ? 6 : 0)] ?? "1/125",
      iso: isos[Math.floor(r() * (night ? 2 : 3)) + (night ? 4 : 0)] ?? 400,
      exposureBias: [-1, -0.7, -0.3, 0, 0, 0, 0.3, 0.7][Math.floor(r() * 8)],
      capturedAt: file.capturedAt,
      width: file.width,
      height: file.height,
      orientation: 1,
    };
  };

  const mediaUrl = (handle: number, size: keyof typeof MEDIA_SIZES): string => {
    const cache = mediaCaches[size];
    const cached = cache.get(handle);
    if (cached) return cached;
    const hit = findFile(handle);
    if (!hit || (size === "thumb" && !hit.file.hasThumbnail) || hit.file.format === "other" || hit.file.format === "audio") {
      return BROKEN_IMAGE;
    }
    const shot = shotFor(hit.file);
    const portrait = shot?.portrait ?? false;
    const [long, short] = MEDIA_SIZES[size];
    const [w, h] = portrait ? [short, long] : [long, short];
    const url = svgDataUrl(
      sceneSvg({
        label: shot?.baseName ?? hit.file.filename,
        seed: shot?.seed ?? hit.file.handle,
        hour: shot?.hour ?? 12,
        portrait,
        width: w,
        height: h,
        video: hit.file.format === "video",
      }),
    );
    cache.set(handle, url);
    return url;
  };

  const controls: MockControls = {
    plug(which = "main") {
      const id = which === "main" ? MAIN_ID : OTHER_ID;
      if (plugged.has(id)) return;
      plugged.add(id);
      camerasChanged.emit(summaries());
    },
    unplug(which = "main") {
      const id = which === "main" ? MAIN_ID : OTHER_ID;
      if (!plugged.delete(id)) return;
      camerasChanged.emit(summaries());
      if (connected?.id === id) {
        connected = null;
        // The token the Rust side sends when a camera leaves the USB bus.
        disconnected.emit({ id, reason: "unplugged" });
      }
    },
    reuseCard() {
      const card = datasetFor(MAIN_ID).storages.find((st) => st.summary.kind === "removable");
      if (!card) return;
      card.files = card.files.map((f) => ({
        ...f,
        capturedAt: daysLater(f.capturedAt, 11),
        modifiedAt: daysLater(f.modifiedAt, 11),
        size: f.size + 4096,
      }));
      // The bigger photos take that much more room.
      card.summary = { ...card.summary, freeBytes: card.summary.freeBytes - 4096 * card.files.length };
      forgetPictures();
    },
    dropConnection(reason = "The camera stopped responding.") {
      if (!connected) return;
      const id = connected.id;
      connected = null;
      disconnected.emit({ id, reason });
    },
    fileNames(storageId) {
      if (!connected) return [];
      return connected.dataset.storages
        .filter((s) => storageId === undefined || s.summary.id === storageId)
        .flatMap((s) => s.files.map((f) => f.filename))
        .sort();
    },
    isConnected: () => connected !== null,
    savedPaths: () => [...saved],
    revealedPaths: () => [...revealed],
    updateChecks: () => updater.checks(),
    relaunchCount: () => updater.relaunches(),
    loggedUpdateProblems: () => updater.loggedProblems(),
  };

  const backend: MockBackend = {
    kind: "mock",
    controls,

    async listCameras() {
      await sleep(60);
      return summaries();
    },

    async connectCamera(id, releaseSystemHold) {
      await sleep(350);
      if (id === DEMO_CAMERA_ID) {
        session += 1;
        forgetPictures();
        connected = { id, summary: DEMO_SUMMARY, dataset: datasetFor(id) };
        return details();
      }
      if (!plugged.has(id)) {
        throw apiError("notFound", "That camera isn't plugged in any more.", `No USB device with id ${id}`);
      }
      const summary = id === MAIN_ID ? mainSummary : OTHER_SUMMARY;
      if (switches.has("permission")) {
        throw platform === "linux"
          ? linuxPermissionError(summary.vendorId)
          : apiError("permissionDenied", "Your user isn't allowed to access the camera over USB.", "USB error: Access denied (insufficient permissions)");
      }
      if (exclusiveArmed) {
        if (!releaseSystemHold) {
          throw apiError(
            "exclusiveAccess",
            platform === "linux"
              ? "Another app, usually the file manager, has the camera open."
              : "macOS's Image Capture service (ptpcamerad) is using the camera.",
            platform === "linux"
              ? "LIBUSB_ERROR_BUSY: interface 0 claimed by gvfsd-gphoto2 (pid 2231)"
              : "kIOReturnExclusiveAccess (0xe00002c5): UsbExclusiveOwner = ptpcamerad (pid 523)",
          );
        }
        await sleep(800);
        exclusiveArmed = false;
      }
      session += 1;
      forgetPictures();
      connected = { id, summary, dataset: datasetFor(id) };
      if (dropOffArmed && id === MAIN_ID) {
        dropOffArmed = false;
        void dropOffAndReturn(connected);
      }
      return details();
    },

    async disconnectCamera() {
      await sleep(80);
      connected = null;
    },

    async cameraDetails() {
      await sleep(60);
      if (!connected) return null;
      return details();
    },

    async loadCatalog(storageIds, onProgress): Promise<Catalog> {
      const c = requireConnected();
      const sessionAtStart = session;
      const targets =
        storageIds.length === 0
          ? c.dataset.storages.filter((s) => s.summary.isMedia)
          : storageIds.map((id) => {
              const s = c.dataset.storages.find((st) => st.summary.id === id);
              if (!s) throw apiError("notFound", "That storage isn't on the camera any more.", `StorageID 0x${id.toString(16).padStart(8, "0")}`);
              return s;
            });
      const pairing = settings.pairRawJpeg;
      const stillThere = () => connected === c && session === sessionAtStart && (c.summary.isDemo || plugged.has(c.id));
      const check = () => {
        if (!stillThere()) throw apiError("disconnected", "The camera was disconnected while OpenPTP was reading it.");
      };
      // About a second for a full read, spread over the objects, with the shots in batches of
      // about 50 files or every 250 ms.
      const totalObjects = Math.max(1, targets.reduce((n, s) => n + objectCount(s), 0));
      const perObjectMs = 1000 / totalObjects;
      const perMessage = Math.min(
        STREAM_BATCH_FILES,
        scale > 0 ? Math.max(1, Math.round(STREAM_BATCH_MS / (perObjectMs * scale))) : Math.max(1, Math.ceil(totalObjects / 12)),
      );

      const history = historyOf(c.id);
      const copiedBefore = (files: readonly CameraFile[]) => files.filter((f) => history.has(copiedKey(f))).map((f) => f.handle);

      const progress = (storageId: number, p: Partial<CatalogProgress>): CatalogProgress => ({
        storageId,
        scanned: 0,
        foldersScanned: 0,
        currentFolder: null,
        total: null,
        newItems: [],
        fromCache: false,
        ...p,
        copied: copiedBefore(p.newItems?.flatMap((i) => i.files) ?? []),
      });

      /** Shots whose files are all still there: one deleted or moved meanwhile can't be sent. */
      const present = (storageId: number, items: readonly PhotoItem[]): PhotoItem[] => {
        const handles = new Set(c.dataset.storages.find((s) => s.summary.id === storageId)?.files.map((f) => f.handle));
        return items.filter((i) => i.files.every((f) => handles.has(f.handle)));
      };

      /** Read `items` (newest first), sending each shot once all of its files have been read. */
      const read = async (storageId: number, items: readonly PhotoItem[], scannedBefore: number, total: number, folders: number) => {
        let scanned = scannedBefore;
        let batch: PhotoItem[] = [];
        let objects = 0;
        const send = async () => {
          await sleep(objects * perObjectMs);
          check();
          scanned += objects;
          onProgress(
            progress(storageId, { scanned, foldersScanned: folders, total, newItems: present(storageId, batch), currentFolder: batch.at(-1)?.folder ?? null }),
          );
          batch = [];
          objects = 0;
        };
        for (const item of items) {
          batch.push(item);
          objects += item.files.length;
          if (objects >= perMessage) await send();
        }
        if (batch.length) await send();
      };

      for (const storage of targets) {
        const id = storage.summary.id;
        const key = `${c.id}/${id}`;
        // One listing of the storage's objects first, which shows whether it has changed.
        await sleep(LISTING_MS);
        check();
        const listed = fingerprint(storage);
        const files = storage.files.slice();
        const total = objectCount(storage);
        const folders = new Set(files.map((f) => f.folder)).size;
        const saved = listedOn.get(key) === sessionAtStart ? undefined : savedListings.get(key);
        if (saved?.fingerprint === listed) {
          // Exactly what it listed last time: the saved files, all at once, nothing read again.
          const done = progress(id, { scanned: total, foldersScanned: folders, total });
          onProgress(done);
          const items = present(id, buildItems(saved.files, pairing));
          if (items.length > 0) onProgress(progress(id, { ...done, newItems: items, fromCache: true }));
          continue;
        }
        onProgress(progress(id, { total }));
        // The folders, then every file, newest first.
        const foldersRead = folders + (total ? 1 : 0);
        await sleep(foldersRead * perObjectMs);
        check();
        onProgress(progress(id, { scanned: foldersRead, foldersScanned: folders, total, currentFolder: storage.files[0]?.folder ?? null }));
        await read(id, buildItems(files, pairing), foldersRead, total, folders);
        onProgress(progress(id, { scanned: total, foldersScanned: folders, total }));
        savedListings.set(key, { fingerprint: listed, files });
      }
      check();
      for (const storage of targets) listedOn.set(`${c.id}/${storage.summary.id}`, sessionAtStart);
      // The answer is the listing as it stands now, without what was deleted or moved meanwhile.
      const files = targets.flatMap((s) => s.files);
      return {
        session: sessionAtStart,
        items: buildItems(files, pairing),
        fileCount: files.length,
        storages: c.dataset.storages.map((s) => ({ ...s.summary })),
        copied: copiedBefore(files),
      };
    },

    async itemMetadata(handle) {
      requireConnected();
      await sleep(120);
      const hit = findFile(handle);
      if (!hit) throw apiError("notFound", "That file isn't on the camera any more.");
      // Mock photos are stored upright and their RAW files embed a full-size preview.
      const croppable = CROPPABLE.has(hit.file.format);
      return {
        file: hit.file,
        exif: exifFor(hit.file, shotFor(hit.file)),
        cropSourceWidth: croppable ? hit.file.width : null,
        cropSourceHeight: croppable ? hit.file.height : null,
      };
    },

    async startTransfer(request, onEvent) {
      requireConnected();
      await sleep(30);
      if (request.handles.length === 0) throw apiError("invalidInput", "Choose some photos to transfer first.");
      if (!request.destinationDir.trim()) throw apiError("invalidInput", "Choose a destination folder first.");
      const files: CameraFile[] = [];
      for (const handle of request.handles) {
        const hit = findFile(handle);
        if (!hit) throw apiError("notFound", "Some of those files aren't on the camera any more. Refresh and try again.", `Unknown handle ${handle}`);
        files.push(hit.file);
      }
      if (!request.ignoreFreeSpace) checkRoom(files, request);
      const jobId = `job-${++jobCounter}`;
      jobs.set(jobId, { cancelled: false });
      void runTransfer(jobId, files, request, onEvent);
      return jobId;
    },

    async cancelTransfer(jobId) {
      const job = jobs.get(jobId);
      if (job) job.cancelled = true;
    },

    async deleteFiles(handles): Promise<DeleteOutcome> {
      const c = requireConnected();
      if (!capabilities(c.summary).canDelete) {
        throw apiError("unsupported", CANT_DELETE, "DeleteObject (0x100B) is not in DeviceInfo.OperationsSupported");
      }
      const deleted: number[] = [];
      const failed: FileFailure[] = [];
      for (const handle of handles) {
        const filename = findFile(handle)?.file.filename ?? `Object ${handle}`;
        try {
          await deleteOne(handle);
          deleted.push(handle);
        } catch (err) {
          const e = err as ApiError;
          failed.push(failureOf(handle, filename, e));
          if (e.kind === "disconnected") {
            for (const rest of handles.slice(handles.indexOf(handle) + 1)) {
              failed.push(failureOf(rest, findFile(rest)?.file.filename ?? `Object ${rest}`, gone()));
            }
            break;
          }
        }
      }
      return { deleted, failed };
    },

    async cropAndSave(request: CropRequest): Promise<CropResult> {
      requireConnected();
      const hit = findFile(request.handle);
      if (!hit) throw apiError("notFound", "That file isn't on the camera any more.");
      if (!CROPPABLE.has(hit.file.format)) {
        throw apiError("unsupported", "Cropping isn't available for this file type.");
      }
      await sleep(700);
      const quarter = ((request.rotateQuarterTurns % 4) + 4) % 4;
      const srcW = hit.file.width ?? SENSOR_LONG_SIDE;
      const srcH = hit.file.height ?? SENSOR_SHORT_SIDE;
      const [dispW, dispH] = quarter % 2 === 1 ? [srcH, srcW] : [srcW, srcH];
      const width = Math.max(1, Math.round(dispW * request.rect.width));
      const height = Math.max(1, Math.round(dispH * request.rect.height));
      const stem = hit.file.filename.replace(/\.[^.]+$/, "");
      const name = sanitiseName(request.fileName?.trim() || `${stem}${settings.cropSuffix}.jpg`);
      let path = joinPath(request.destinationDir, name);
      if (disk.has(path)) path = freePath(request.destinationDir, name);
      disk.set(path, Math.round(width * height * 0.35));
      saved.push(path);
      const deleted: number[] = [];
      const deleteFailures: FileFailure[] = [];
      for (const handle of request.deleteHandles) {
        const filename = findFile(handle)?.file.filename ?? `Object ${handle}`;
        try {
          await deleteOne(handle);
          deleted.push(handle);
        } catch (err) {
          deleteFailures.push(failureOf(handle, filename, err as ApiError));
        }
      }
      return { path, width, height, deleted, deleteFailures };
    },

    async openOriginal(handle, reveal): Promise<OpenedOriginal> {
      requireConnected();
      const hit = findFile(handle);
      if (!hit) throw apiError("notFound", "That file isn't on the camera any more.");
      await sleep(Math.min(3000, (hit.file.size / (40 * MB)) * 1000));
      const cacheRoot = platform === "macos" ? `${homeFor(platform)}/Library/Caches/life.han.openptp` : `${homeFor(platform)}/.cache/life.han.openptp`;
      const path = joinPath(cacheRoot, "originals", String(session), hit.file.filename);
      // As the Rust side: only photos, RAW files and videos open in another app.
      const shown = reveal || !opensInDefaultApp(hit.file.filename);
      if (shown) revealed.push(path);
      return { path, revealed: shown };
    },

    async revealPath(path) {
      await sleep(20);
      revealed.push(path);
    },

    async getSettings() {
      await sleep(20);
      return { ...settings };
    },

    async saveSettings(next) {
      await sleep(40);
      const rejected = settingsArgumentError(next);
      if (rejected) throw rejected;
      settings = clampSettings(next, defaults);
      return { ...settings };
    },

    async diagnostics(): Promise<Diagnostics> {
      await sleep(150);
      const now = new Date();
      const stamp = (secondsAgo: number) => {
        const t = new Date(now.getTime() - secondsAgo * 1000);
        return t.toISOString().replace("Z", "");
      };
      const cam = connected && (connected.summary.isDemo || plugged.has(connected.id)) ? details() : null;
      const mainCaps = capabilities(mainSummary);
      return {
        appVersion: `${MOCK_APP_VERSION} (in-browser mock)`,
        os: platform === "macos" ? "macOS 26.1" : platform === "linux" ? "Linux (Fedora 43)" : "Unknown OS",
        arch: platform === "macos" ? "aarch64" : "x86_64",
        logPath:
          platform === "macos" ? `${homeFor(platform)}/Library/Logs/life.han.openptp/openptp.log` : `${homeFor(platform)}/.local/share/life.han.openptp/logs/openptp.log`,
        cacheDir: platform === "macos" ? `${homeFor(platform)}/Library/Caches/life.han.openptp` : `${homeFor(platform)}/.cache/life.han.openptp`,
        camera: cam,
        recentLog: [
          `${stamp(95)} INFO  openptp: OpenPTP ${MOCK_APP_VERSION} starting (mock backend)`,
          `${stamp(94)} INFO  openptp_core::camera::discovery: found ${hex4(MAIN_SUMMARY.vendorId)}:${hex4(MAIN_SUMMARY.productId)} "${MAIN_SUMMARY.model}" at ${MAIN_ID}`,
          `${stamp(93)} DEBUG openptp_core::camera::ptp: OpenSession ok, DeviceInfo: ${mainCaps.supportedOperations.length} operations, vendor extension "microsoft.com: 1.0"`,
          `${stamp(93)} INFO  openptp_core::camera::ptp: camera connected id=${MAIN_ID} model=${MAIN_SUMMARY.model} firmware=1.11 can_delete=${mainCaps.canDelete} can_partial_read=${mainCaps.canPartialRead} elapsed_ms=412`,
          `${stamp(92)} DEBUG openptp_core::camera::ptp: storage 0x00080001 Internal memory, 0x00010001 SD card, 0x00020001 Software License (not media)`,
          `${stamp(90)} INFO  openptp_core::catalog: catalogue ready in 1.04 s`,
          ...(cam ? [`${stamp(2)} DEBUG openptp_core::media: thumbnail cache hit rate 0.82`] : [`${stamp(2)} INFO  openptp: no camera connected`]),
        ],
      };
    },

    async pickFolder() {
      await sleep(250);
      return `${homeFor(platform)}/Pictures/Camera Imports`;
    },

    thumbnailUrl: (_session, handle) => mediaUrl(handle, "thumb"),
    previewUrl: (_session, handle) => mediaUrl(handle, "preview"),
    fullUrl: (_session, handle) => mediaUrl(handle, "full"),
    async mediaProblem(url) {
      await sleep(20);
      // The only picture the mock fails to give is the broken one for files without a picture.
      return url === BROKEN_IMAGE ? { status: 404, message: "There's no picture for this file." } : null;
    },

    async onCamerasChanged(cb) {
      return camerasChanged.on(cb);
    },
    async onCameraDisconnected(cb) {
      return disconnected.on(cb);
    },

    appInfo: () => updater.appInfo(),
    checkForUpdate: () => updater.checkForUpdate(),
    installUpdate: (onEvent) => updater.installUpdate(onEvent),
    relaunch: () => updater.relaunch(),
    logUpdateProblem: (stage, problem) => updater.logUpdateProblem(stage, problem),
  };
  return backend;
}

declare global {
  interface Window {
    __openptpMock?: MockControls;
  }
}

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** The fake the app uses outside Tauri, configured from the page's query string. */
export const mockBackend: Backend = createMockBackend({
  switches: typeof window === "undefined" ? [] : parseMockSwitches(window.location.search),
});

if (import.meta.env.DEV && typeof window !== "undefined" && !inTauri) {
  window.__openptpMock = (mockBackend as MockBackend).controls;
}
