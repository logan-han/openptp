// Mirror of crates/openptp-core/src/model.rs and settings.rs (serde camelCase).
// Keep both files in sync; the Rust side is the source of truth.

export type ErrorKind =
  | "notConnected"
  | "notFound"
  | "exclusiveAccess"
  | "permissionDenied"
  | "disconnected"
  | "unsupported"
  | "writeProtected"
  | "busy"
  | "cancelled"
  | "timeout"
  | "protocol"
  | "io"
  | "diskFull"
  | "invalidInput"
  | "image"
  | "internal";

/** Every rejected backend call rejects with this shape. */
export interface ApiError {
  kind: ErrorKind;
  message: string;
  detail: string | null;
}

export const DEMO_CAMERA_ID = "demo";

export interface CameraSummary {
  id: string;
  manufacturer: string | null;
  model: string;
  serial: string | null;
  vendorId: number;
  productId: number;
  usbSpeed: string | null;
  slowLink: boolean;
  isDemo: boolean;
}

export interface Capabilities {
  canDelete: boolean;
  canPartialRead: boolean;
  canThumbnail: boolean;
  canUpload: boolean;
  supportedOperations: string[];
  vendorExtension: string | null;
}

export type StorageKind = "internal" | "removable" | "other";

export interface StorageSummary {
  id: number;
  label: string;
  kind: StorageKind;
  capacityBytes: number;
  freeBytes: number;
  /**
   * The camera refuses to delete files on this store (PTP ReadOnlyWithoutDeletion). A store
   * that only refuses new files is not read-only here, so Move and Delete stay available.
   */
  readOnly: boolean;
  /** False for stores that hold no photos, such as the read-only "Software License" store some cameras have. */
  isMedia: boolean;
}

export interface CameraDetails {
  summary: CameraSummary;
  firmware: string | null;
  batteryPercent: number | null;
  capabilities: Capabilities;
  storages: StorageSummary[];
  /** Part of every media URL; changes on every connect. */
  session: number;
}

export type FileFormat =
  | "jpeg"
  | "dng"
  | "raw"
  | "heif"
  | "tiff"
  | "png"
  | "video"
  | "audio"
  | "other";

/** "YYYY-MM-DDTHH:MM:SS" camera-local time, optionally with "+HH:MM" offset. */
export type CameraDate = string;

export interface CameraFile {
  handle: number;
  storageId: number;
  /**
   * Parent folder handle, 0 for the storage root. When the camera couldn't describe a parent
   * folder this keeps its raw handle, and `folder` holds only the part of the path that could
   * be resolved (possibly empty).
   */
  parent: number;
  /** "DCIM/100MEDIA" */
  folder: string;
  filename: string;
  format: FileFormat;
  size: number;
  capturedAt: CameraDate | null;
  modifiedAt: CameraDate | null;
  width: number | null;
  height: number | null;
  protected: boolean;
  hasThumbnail: boolean;
}

export type ItemKind = "photo" | "video" | "other";

export interface PhotoItem {
  /** "<storageId>:<primary handle>" */
  id: string;
  storageId: number;
  folder: string;
  baseName: string;
  kind: ItemKind;
  capturedAt: CameraDate | null;
  /** Handle for thumbnail / preview / crop. */
  primary: number;
  /** All files of this shot, primary first. */
  files: CameraFile[];
  totalSize: number;
  protected: boolean;
  hasRaw: boolean;
  hasJpeg: boolean;
}

export interface CatalogProgress {
  storageId: number;
  /** Objects (files and folders) inspected so far on this storage. */
  scanned: number;
  foldersScanned: number;
  currentFolder: string | null;
  /**
   * Objects (files and folders) the camera listed for this storage, once known. It can grow
   * while the storage is read, on a camera that lists one folder at a time.
   */
  total: number | null;
  /**
   * Shots completed since the previous progress message, newest first; empty when none. A
   * RAW+JPEG pair comes only once both of its files are known. Their files are in the app's
   * index already, so they can be acted on at once.
   */
  newItems: PhotoItem[];
  /**
   * These shots come from the listing saved on an earlier connection: the camera listed exactly
   * the same objects with the same free space, so they weren't read again. They are as good as
   * shots just read.
   */
  fromCache: boolean;
  /** Handles of the files in `newItems` that OpenPTP copied to this computer before. */
  copied: number[];
}

export interface Catalog {
  session: number;
  /** The files of the storages that were listed, grouped into shots. */
  items: PhotoItem[];
  fileCount: number;
  /** Every storage on the camera with fresh free space, not only the ones listed. */
  storages: StorageSummary[];
  /** Handles of the files in `items` that OpenPTP copied to this computer before. */
  copied: number[];
}

export interface ExifSummary {
  make: string | null;
  model: string | null;
  lens: string | null;
  focalLengthMm: number | null;
  focalLength35mm: number | null;
  fNumber: number | null;
  exposureTime: string | null;
  iso: number | null;
  exposureBias: number | null;
  capturedAt: CameraDate | null;
  /** Stored pixel size, before EXIF orientation: swap for orientations 5 to 8. */
  width: number | null;
  height: number | null;
  /** EXIF orientation 1..8. */
  orientation: number | null;
}

export interface ItemMetadata {
  file: CameraFile;
  exif: ExifSummary | null;
  /**
   * Size of the picture a crop is cut from, as displayed (after EXIF orientation): the image
   * itself for JPEG and PNG, the largest embedded preview for a RAW file, which can be smaller
   * than the RAW picture. Null when unknown.
   */
  cropSourceWidth: number | null;
  cropSourceHeight: number | null;
}

export type TransferMode = "copy" | "move";
export type FolderLayout = "flat" | "byDate" | "byYearThenDate" | "cameraFolders";
export type ConflictPolicy = "skipIdentical" | "rename" | "overwrite";

export interface TransferRequest {
  /** File handles; expand items to all their files. */
  handles: number[];
  mode: TransferMode;
  destinationDir: string;
  layout: FolderLayout;
  conflict: ConflictPolicy;
  /** Start even when the disk doesn't seem to have room; without it that rejects with "diskFull". */
  ignoreFreeSpace: boolean;
}

export type FileStatus = "copied" | "moved" | "skipped" | "copiedNotDeleted" | "failed";

/** A file that a transfer, delete or crop couldn't deal with completely. */
export interface FileFailure {
  handle: number;
  filename: string;
  kind: ErrorKind;
  /** Plain sentence saying what happened. */
  message: string;
  /** Technical detail (PTP response code, OS error). */
  detail: string | null;
}

export interface TransferOutcome {
  jobId: string;
  mode: TransferMode;
  copied: number;
  moved: number;
  skipped: number;
  notDeleted: number;
  failed: number;
  bytesTransferred: number;
  cancelled: boolean;
  destinationDir: string;
  /** One entry for every failed and every copiedNotDeleted file, saying what happened. */
  failures: FileFailure[];
  /** Gone from the camera: drop from the grid. */
  removedHandles: number[];
  savedPaths: string[];
}

export type TransferEvent =
  | { type: "started"; jobId: string; fileCount: number; bytesTotal: number }
  | {
      type: "progress";
      jobId: string;
      fileIndex: number;
      fileCount: number;
      currentFile: string;
      bytesDone: number;
      bytesTotal: number;
      fileBytesDone: number;
      fileBytesTotal: number;
    }
  | {
      type: "fileDone";
      jobId: string;
      handle: number;
      filename: string;
      status: FileStatus;
      path: string | null;
      message: string | null;
      /** The computer has a complete copy of the file now. False for one that couldn't be checked. */
      onComputer: boolean;
    }
  | { type: "finished"; jobId: string; outcome: TransferOutcome };

export interface DeleteOutcome {
  deleted: number[];
  failed: FileFailure[];
}

/** Normalised 0..1 in the displayed frame (after EXIF orientation, rotation, flip). */
export interface NormRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface CropRequest {
  handle: number;
  rect: NormRect;
  /** Clockwise quarter turns 0..3. */
  rotateQuarterTurns: number;
  flipHorizontal: boolean;
  quality: number;
  destinationDir: string;
  fileName: string | null;
  /** Delete these files from the camera after saving; [] keeps originals. */
  deleteHandles: number[];
}

export interface CropResult {
  path: string;
  width: number;
  height: number;
  deleted: number[];
  deleteFailures: FileFailure[];
}

export interface ReleaseReport {
  actions: string[];
  released: boolean;
}

export interface Diagnostics {
  appVersion: string;
  os: string;
  arch: string;
  logPath: string | null;
  cacheDir: string | null;
  camera: CameraDetails | null;
  recentLog: string[];
}

export type SortOrder = "newestFirst" | "oldestFirst" | "name";
export type Theme = "system" | "dark" | "light";

export interface Settings {
  destinationDir: string;
  folderLayout: FolderLayout;
  conflictPolicy: ConflictPolicy;
  pairRawJpeg: boolean;
  confirmDelete: boolean;
  cropQuality: number;
  cropSuffix: string;
  showHiddenStorages: boolean;
  thumbnailSize: number;
  sortOrder: SortOrder;
  theme: Theme;
  autoReleaseSystemHold: boolean;
  cacheLimitMb: number;
}

export interface CameraDisconnectedEvent {
  id: string;
  reason: string;
}
