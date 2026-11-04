// Which camera files OpenPTP hands to the default app: photos, RAW files and videos, judged by
// the extension of the file's own name. A device names its files itself, and anything else
// (a Terminal settings file, a Java archive) could run code when opened, so it is shown in
// Finder or the file manager instead. The backend decides (`opens_in_default_app` in
// src-tauri/src/commands.rs, over `FileFormat::from_filename` in openptp-core's model.rs);
// this mirror only picks the button the viewer shows.

const OPENABLE_EXTENSIONS: ReadonlySet<string> = new Set([
  // JPEG, DNG and other RAW files
  "jpg",
  "jpeg",
  "jpe",
  "dng",
  "pef",
  "cr2",
  "cr3",
  "crw",
  "nef",
  "nrw",
  "arw",
  "srf",
  "sr2",
  "raf",
  "orf",
  "rw2",
  "rwl",
  "srw",
  "x3f",
  "3fr",
  "iiq",
  "erf",
  "mef",
  "mos",
  "kdc",
  // Other photos
  "heic",
  "heif",
  "hif",
  "tif",
  "tiff",
  "png",
  // Videos
  "mov",
  "mp4",
  "m4v",
  "avi",
  "mts",
  "m2ts",
  "3gp",
  "mkv",
]);

/** The extension of `filename`, lower case, or "" when it has none. */
function extensionOf(filename: string): string {
  const dot = filename.lastIndexOf(".");
  return dot >= 0 ? filename.slice(dot + 1).toLowerCase() : "";
}

/** True for a photo, RAW file or video that the default app may open. */
export function opensInDefaultApp(filename: string): boolean {
  return OPENABLE_EXTENSIONS.has(extensionOf(filename));
}
