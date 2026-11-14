// Settings::default() and the limits Settings::save() holds values to, mirrored from
// crates/openptp-core/src/settings.rs.

import type { Settings } from "./types";

/** Settings::default() before the real ones load (the destination is filled in by the backend). */
export const DEFAULT_SETTINGS: Settings = {
  destinationDir: "",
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

/** Lowest Settings::crop_quality (CROP_QUALITY_RANGE in settings.rs). */
export const CROP_QUALITY_MIN = 1;
/** Highest Settings::crop_quality (CROP_QUALITY_RANGE in settings.rs). */
export const CROP_QUALITY_MAX = 100;
/** Smallest Settings::thumbnail_size, in CSS px (THUMBNAIL_SIZE_RANGE in settings.rs). */
export const THUMBNAIL_SIZE_MIN = 96;
/** Largest Settings::thumbnail_size, in CSS px (THUMBNAIL_SIZE_RANGE in settings.rs). */
export const THUMBNAIL_SIZE_MAX = 400;
/** Settings::cache_limit_mb is a whole number of MB from 256 (MIN_CACHE_LIMIT_MB in settings.rs). */
export const MIN_CACHE_LIMIT_MB = 256;
