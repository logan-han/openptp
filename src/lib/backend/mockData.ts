// Deterministic fake camera contents for the in-browser mock backend: a fictional camera with
// internal memory (about 120 shots over four days in DCIM/100MEDIA and 101MEDIA), an SD card
// (about 30 shots), and a read-only store that holds no photos, like the licence store some
// cameras have.

import type { CameraFile, FileFormat, PhotoItem, StorageSummary } from "../types";
import { hashString, prng } from "./mockScene";

export const INTERNAL_STORAGE_ID = 0x00080001;
export const SD_STORAGE_ID = 0x00010001;
export const LICENSE_STORAGE_ID = 0x00020001;

/** Shot taken by the fake camera, kept for scenes and EXIF. */
export interface MockShot {
  baseName: string;
  storageId: number;
  folder: string;
  capturedAt: string;
  portrait: boolean;
  seed: number;
  hour: number;
  /** 35 mm-equivalent focal length of the zoom when it was taken. */
  focalLength35mm: number;
}

export interface MockStorage {
  summary: StorageSummary;
  files: CameraFile[];
}

export interface MockDataset {
  storages: MockStorage[];
  /** By base name + storage: "524289/IMG_0123". */
  shots: Map<string, MockShot>;
}

export function shotKey(storageId: number, baseName: string): string {
  return `${storageId}/${baseName}`;
}

interface DayPlan {
  date: string; // YYYY-MM-DD
  start: string; // HH:MM
  shots: number;
}

interface StoragePlan {
  id: number;
  label: string;
  kind: StorageSummary["kind"];
  capacityBytes: number;
  firstNumber: number;
  /** Shots per folder, in order; folder names count up from 100MEDIA. */
  folderSizes: number[];
  firstFolder: number;
  days: DayPlan[];
  videos: number[]; // file numbers that are .MOV
  protectedNumbers: number[];
  noThumbnail: number[];
}

export type DatasetVariant = "standard" | "empty" | "big" | "demo";

const GB = 1_000_000_000;

function plans(variant: DatasetVariant): StoragePlan[] {
  if (variant === "demo") {
    return [
      {
        id: INTERNAL_STORAGE_ID,
        label: "Internal memory",
        kind: "internal",
        capacityBytes: 53 * GB,
        firstNumber: 1,
        folderSizes: [18],
        firstFolder: 100,
        days: [
          { date: "2026-10-30", start: "08:10", shots: 6 },
          { date: "2026-10-31", start: "15:20", shots: 7 },
          { date: "2026-11-01", start: "18:05", shots: 5 },
        ],
        videos: [9],
        protectedNumbers: [4],
        noThumbnail: [],
      },
      {
        id: SD_STORAGE_ID,
        label: "SD card",
        kind: "removable",
        capacityBytes: 64 * GB,
        firstNumber: 19,
        folderSizes: [6],
        firstFolder: 101,
        days: [{ date: "2026-10-25", start: "10:30", shots: 6 }],
        videos: [],
        protectedNumbers: [],
        noThumbnail: [],
      },
    ];
  }
  if (variant === "big") {
    const days: DayPlan[] = [];
    for (let d = 0; d < 40; d++) {
      const date = new Date(2026, 8, 25 + d);
      const key = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
      days.push({ date: key, start: d % 3 === 0 ? "06:40" : d % 3 === 1 ? "11:15" : "16:30", shots: 72 });
    }
    return [
      {
        id: INTERNAL_STORAGE_ID,
        label: "Internal memory",
        kind: "internal",
        capacityBytes: 53 * GB,
        firstNumber: 101,
        folderSizes: [999, 999, 882],
        firstFolder: 100,
        days,
        videos: [450, 1210, 2002],
        protectedNumbers: [127, 1500],
        noThumbnail: [],
      },
      {
        id: SD_STORAGE_ID,
        label: "SD card",
        kind: "removable",
        capacityBytes: 128 * GB,
        firstNumber: 3001,
        folderSizes: [120],
        firstFolder: 103,
        days: [{ date: "2026-11-03", start: "09:00", shots: 120 }],
        videos: [3050],
        protectedNumbers: [],
        noThumbnail: [],
      },
    ];
  }
  return [
    {
      id: INTERNAL_STORAGE_ID,
      label: "Internal memory",
      kind: "internal",
      capacityBytes: 53 * GB,
      firstNumber: 101,
      folderSizes: [84, 36],
      firstFolder: 100,
      days: [
        { date: "2026-10-31", start: "07:12", shots: 32 },
        { date: "2026-11-01", start: "16:40", shots: 30 },
        { date: "2026-11-03", start: "11:05", shots: 28 },
        { date: "2026-11-04", start: "06:48", shots: 30 },
      ],
      videos: [142, 203],
      protectedNumbers: [127],
      noThumbnail: [],
    },
    {
      id: SD_STORAGE_ID,
      label: "SD card",
      kind: "removable",
      capacityBytes: 64 * GB,
      firstNumber: 71,
      folderSizes: [30],
      firstFolder: 100,
      days: [{ date: "2026-10-24", start: "09:30", shots: 30 }],
      videos: [90],
      protectedNumbers: [83],
      noThumbnail: [90],
    },
  ];
}

const pad2 = (n: number) => String(n).padStart(2, "0");

function addSeconds(date: string, time: string, seconds: number): { stamp: string; hour: number } {
  const [y, m, d] = date.split("-").map(Number);
  const [hh, mm] = time.split(":").map(Number);
  const t = new Date(Date.UTC(y, m - 1, d, hh, mm, 0) + seconds * 1000);
  const stamp = `${t.getUTCFullYear()}-${pad2(t.getUTCMonth() + 1)}-${pad2(t.getUTCDate())}T${pad2(t.getUTCHours())}:${pad2(t.getUTCMinutes())}:${pad2(t.getUTCSeconds())}`;
  return { stamp, hour: t.getUTCHours() };
}

/** The fake camera's sensor: 6000 x 4000 (24 MP, 3:2). */
export const SENSOR_LONG_SIDE = 6000;
export const SENSOR_SHORT_SIDE = 4000;

/** 35 mm-equivalent focal lengths the fake camera's zoom is used at, spread over the shots. */
export const FOCAL_LENGTHS_35MM: readonly number[] = [24, 28, 35, 50, 85];

/** File names like many cameras use: "IMG_0123". */
export function mockBaseName(number: number): string {
  return `IMG_${String(number).padStart(4, "0")}`;
}

export function buildDataset(variant: DatasetVariant): MockDataset {
  const shots = new Map<string, MockShot>();
  const storages: MockStorage[] = [];
  let handle = 1;
  const rand = prng(variant === "demo" ? 7 : variant === "big" ? 99 : 2026);

  for (const plan of plans(variant)) {
    const files: CameraFile[] = [];
    if (variant !== "empty") {
      // Folders first, like the camera's own handle order.
      const dcim = handle++;
      const folderHandles = plan.folderSizes.map(() => handle++);
      void dcim;
      let number = plan.firstNumber;
      let folderIndex = 0;
      let inFolder = 0;
      for (const day of plan.days) {
        let offset = 0;
        for (let i = 0; i < day.shots; i++) {
          // Bursts of a few seconds, pauses of minutes, now and then a long wander.
          const r = rand();
          offset += r < 0.25 ? 2 + Math.floor(rand() * 6) : r < 0.85 ? 40 + Math.floor(rand() * 420) : 900 + Math.floor(rand() * 1500);
          const { stamp, hour } = addSeconds(day.date, day.start, offset);
          while (folderIndex < plan.folderSizes.length - 1 && inFolder >= plan.folderSizes[folderIndex]) {
            folderIndex += 1;
            inFolder = 0;
          }
          inFolder += 1;
          const folder = `DCIM/${plan.firstFolder + folderIndex}MEDIA`;
          const parent = folderHandles[folderIndex];
          const baseName = mockBaseName(number);
          const isVideo = plan.videos.includes(number);
          const isProtected = plan.protectedNumbers.includes(number);
          const portrait = !isVideo && rand() < 0.16;
          const t = rand();
          const type: "pair" | "jpeg" | "raw" = isVideo || isProtected ? "jpeg" : t < 0.4 ? "pair" : t < 0.88 ? "jpeg" : "raw";
          const seed = hashString(`${plan.id}/${baseName}`);
          // Its own stream, so the zoom setting doesn't change the rest of the dataset.
          const zoom = prng(hashString(`zoom/${plan.id}/${baseName}`))();
          shots.set(shotKey(plan.id, baseName), {
            baseName,
            storageId: plan.id,
            folder,
            capturedAt: stamp,
            portrait,
            seed,
            hour,
            focalLength35mm: FOCAL_LENGTHS_35MM[Math.floor(zoom * FOCAL_LENGTHS_35MM.length)],
          });
          const [w, h] = portrait ? [SENSOR_SHORT_SIDE, SENSOR_LONG_SIDE] : [SENSOR_LONG_SIDE, SENSOR_SHORT_SIDE];
          const make = (ext: string, format: FileFormat, size: number): CameraFile => ({
            handle: handle++,
            storageId: plan.id,
            parent,
            folder,
            filename: `${baseName}.${ext}`,
            format,
            size,
            capturedAt: stamp,
            modifiedAt: stamp,
            width: format === "video" ? 1920 : w,
            height: format === "video" ? 1080 : h,
            protected: isProtected,
            hasThumbnail: !plan.noThumbnail.includes(number),
          });
          if (isVideo) {
            files.push(make("MOV", "video", Math.round((40 + rand() * 210) * 1_000_000)));
          } else {
            const jpegSize = Math.round((7.2 + rand() * 6.6) * 1_000_000);
            const dngSize = Math.round((33 + rand() * 14) * 1_000_000);
            if (type !== "raw") files.push(make("JPG", "jpeg", jpegSize));
            if (type !== "jpeg") files.push(make("DNG", "dng", dngSize));
          }
          number += 1;
        }
      }
    }
    const used = files.reduce((n, f) => n + f.size, 0);
    // Firmware, menus and the like take a little space even on an empty card.
    const reserved = plan.kind === "internal" ? 1_350_000_000 : 18_000_000;
    storages.push({
      summary: {
        id: plan.id,
        label: plan.label,
        kind: plan.kind,
        capacityBytes: plan.capacityBytes,
        freeBytes: Math.max(0, plan.capacityBytes - used - reserved),
        readOnly: false,
        isMedia: true,
      },
      files,
    });
  }

  // A store of licence texts, as some cameras have: read-only, not media, hidden unless asked for.
  const licenceFiles: CameraFile[] = [];
  if (variant !== "empty") {
    const folder = handle++;
    for (const [name, size] of [
      ["OSS_LICENSE.TXT", 182_344],
      ["OSS_LICENSE_JA.TXT", 201_877],
      ["NOTICE.HTM", 9_812],
    ] as const) {
      licenceFiles.push({
        handle: handle++,
        storageId: LICENSE_STORAGE_ID,
        parent: folder,
        folder: "LICENSE",
        filename: name,
        format: "other",
        size,
        capturedAt: null,
        modifiedAt: "2026-03-02T09:00:00",
        width: null,
        height: null,
        protected: true,
        hasThumbnail: false,
      });
    }
  }
  storages.push({
    summary: {
      id: LICENSE_STORAGE_ID,
      label: "Software License",
      kind: "other",
      capacityBytes: 4_194_304,
      freeBytes: 0,
      readOnly: true,
      isMedia: false,
    },
    files: licenceFiles,
  });

  return { storages, shots };
}

const RAW_FORMATS: ReadonlySet<FileFormat> = new Set(["dng", "raw"]);
const IMAGE_FORMATS: ReadonlySet<FileFormat> = new Set(["jpeg", "dng", "raw", "heif", "tiff", "png"]);

function stemOf(filename: string): string {
  const i = filename.lastIndexOf(".");
  return i > 0 ? filename.slice(0, i) : filename;
}

/**
 * The Rust catalogue rules (crates/openptp-core/src/catalog.rs) in TypeScript: with pairing,
 * RAW + JPEG files sharing a stem in one folder become one item whose primary is the JPEG.
 * Videos and other files are never paired. Sorted newest first, undated last.
 */
export function buildItems(files: readonly CameraFile[], pairRawJpeg: boolean): PhotoItem[] {
  const groups = new Map<string, CameraFile[]>();
  const singles: CameraFile[][] = [];
  for (const f of files) {
    const pairable = pairRawJpeg && (f.format === "jpeg" || RAW_FORMATS.has(f.format));
    if (!pairable) {
      singles.push([f]);
      continue;
    }
    const key = `${f.storageId}|${f.folder}|${stemOf(f.filename).toLowerCase()}`;
    const g = groups.get(key);
    if (g) g.push(f);
    else groups.set(key, [f]);
  }
  const items: PhotoItem[] = [];
  for (const g of [...groups.values(), ...singles]) {
    // Pair at most one JPEG with RAWs; extra JPEGs with the same stem stand alone.
    const jpegs = g.filter((f) => f.format === "jpeg");
    const raws = g.filter((f) => RAW_FORMATS.has(f.format));
    const others = g.filter((f) => f.format !== "jpeg" && !RAW_FORMATS.has(f.format));
    const bundles: CameraFile[][] = [];
    if (jpegs.length > 0 || raws.length > 0) {
      bundles.push([...(jpegs.length ? [jpegs[0]] : []), ...raws]);
      for (const extra of jpegs.slice(1)) bundles.push([extra]);
    }
    for (const o of others) bundles.push([o]);
    for (const bundle of bundles) {
      const primary = bundle.find((f) => f.format === "jpeg") ?? bundle.find((f) => RAW_FORMATS.has(f.format)) ?? bundle[0];
      const ordered = [primary, ...bundle.filter((f) => f !== primary)];
      items.push({
        id: `${primary.storageId}:${primary.handle}`,
        storageId: primary.storageId,
        folder: primary.folder,
        baseName: stemOf(primary.filename),
        kind: primary.format === "video" ? "video" : IMAGE_FORMATS.has(primary.format) ? "photo" : "other",
        capturedAt: primary.capturedAt ?? primary.modifiedAt,
        primary: primary.handle,
        files: ordered,
        totalSize: ordered.reduce((n, f) => n + f.size, 0),
        protected: ordered.some((f) => f.protected),
        hasRaw: ordered.some((f) => RAW_FORMATS.has(f.format)),
        hasJpeg: ordered.some((f) => f.format === "jpeg"),
      });
    }
  }
  items.sort((a, b) => {
    const da = a.capturedAt;
    const db = b.capturedAt;
    if (da !== db) {
      if (da === null) return 1;
      if (db === null) return -1;
      return da < db ? 1 : -1;
    }
    return a.baseName < b.baseName ? 1 : a.baseName > b.baseName ? -1 : 0;
  });
  return items;
}
