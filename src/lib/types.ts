// Mirror of crates/grab-core/src/model.rs and settings.rs (serde camelCase).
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
  knownModel: boolean;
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
  readOnly: boolean;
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
  parent: number;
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
  scanned: number;
  foldersScanned: number;
  currentFolder: string | null;
}

export interface Catalog {
  session: number;
  items: PhotoItem[];
  fileCount: number;
  storages: StorageSummary[];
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
  width: number | null;
  height: number | null;
  orientation: number | null;
}

export interface ItemMetadata {
  file: CameraFile;
  exif: ExifSummary | null;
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
}

export type FileStatus = "copied" | "moved" | "skipped" | "copiedNotDeleted" | "failed";

export interface FileFailure {
  handle: number;
  filename: string;
  message: string;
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

/** Culling marks, kept in the frontend per session. */
export type Mark = "pick" | "reject";
