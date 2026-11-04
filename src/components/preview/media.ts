/** Media URLs, capabilities per item and preview preloading for the viewer. */
import { api } from "../../lib/api";
import type { CameraFile, FileFormat, ItemMetadata, PhotoItem, Settings } from "../../lib/types";
import type { Size } from "./cropMath";

/** Formats the backend can render a preview for, and crop. */
const PREVIEWABLE: ReadonlySet<FileFormat> = new Set<FileFormat>(["jpeg", "dng", "png"]);

/** The file the item's thumbnail, preview and crop come from. */
export function primaryFile(item: PhotoItem): CameraFile | null {
  return item.files.find((f) => f.handle === item.primary) ?? item.files[0] ?? null;
}

/** Cache buster for media URLs: "<size>-<filename>" of the primary file. */
export function cacheBuster(item: PhotoItem): string {
  const file = primaryFile(item);
  return file ? `${file.size}-${file.filename}` : `${item.totalSize}-${item.baseName}`;
}

export function thumbnailSrc(session: number, item: PhotoItem): string {
  return api.thumbnailUrl(session, item.primary, cacheBuster(item));
}

/** `attempt` > 0 changes the cache buster so a retry really asks the backend again. */
export function previewSrc(session: number, item: PhotoItem, attempt = 0): string {
  const v = cacheBuster(item);
  return api.previewUrl(session, item.primary, attempt > 0 ? `${v}~retry${attempt}` : v);
}

/** The backend can render a preview: not a video, and the primary file is JPEG, DNG or PNG. */
export function isPreviewable(item: PhotoItem): boolean {
  const file = primaryFile(item);
  return item.kind !== "video" && file !== null && PREVIEWABLE.has(file.format);
}

/** Crop works on photos whose primary file is JPEG, DNG or PNG. */
export function isCroppable(item: PhotoItem): boolean {
  const file = primaryFile(item);
  return item.kind === "photo" && file !== null && PREVIEWABLE.has(file.format);
}

/** Only RAW files, no JPEG beside them. */
export function isRawOnly(item: PhotoItem): boolean {
  return item.hasRaw && !item.hasJpeg;
}

/** Videos, RAW-only shots and anything OpenPTP can't preview open in the default app. */
export function canOpenOriginal(item: PhotoItem): boolean {
  return item.kind === "video" || isRawOnly(item) || !isPreviewable(item);
}

/** Default crop file name: "<baseName><cropSuffix>.jpg". */
export function defaultCropFileName(item: PhotoItem, settings: Pick<Settings, "cropSuffix">): string {
  const stem = item.baseName || primaryFile(item)?.filename.replace(/\.[^.]*$/, "") || "crop";
  return `${stem}${settings.cropSuffix}.jpg`;
}

export interface FileNameCheck {
  /** The name to send, with ".jpg" added when it has no JPEG extension. */
  name: string | null;
  error: string | null;
}

/** Validate the crop file name the user typed. */
export function checkCropFileName(input: string): FileNameCheck {
  const trimmed = input.trim();
  if (!trimmed) return { name: null, error: "Enter a file name." };
  if (/[/\\\u0000]/.test(trimmed)) return { name: null, error: "Use a name without slashes." };
  if (trimmed.startsWith(".")) return { name: null, error: "Names starting with a dot are hidden. Choose another name." };
  const name = /\.jpe?g$/i.test(trimmed) ? trimmed : `${trimmed}.jpg`;
  return { name, error: null };
}

/**
 * Full-resolution size of the image as displayed (after EXIF orientation), from the EXIF
 * summary, then the camera's object info. Cameras report sensor-oriented sizes, so the EXIF
 * orientation swaps them, and when the oriented preview is known its shape has the last word.
 */
export function fullResolutionSize(
  item: PhotoItem,
  metadata: ItemMetadata | null | undefined,
  preview: Size | null | undefined,
): Size | null {
  const exif = metadata?.exif ?? null;
  let width = exif?.width ?? null;
  let height = exif?.height ?? null;
  if (!(width && height && width > 0 && height > 0)) {
    const file = metadata?.file ?? primaryFile(item);
    width = file?.width ?? null;
    height = file?.height ?? null;
  }
  if (!(width && height && width > 0 && height > 0)) return null;
  const orientation = exif?.orientation ?? 1;
  let size: Size = orientation >= 5 && orientation <= 8 ? { width: height, height: width } : { width, height };
  if (preview && preview.width > 0 && preview.height > 0 && preview.width !== preview.height && size.width !== size.height) {
    const previewLandscape = preview.width > preview.height;
    const sizeLandscape = size.width > size.height;
    if (previewLandscape !== sizeLandscape) size = { width: size.height, height: size.width };
  }
  return size;
}

/**
 * Size of the picture a crop is cut from, as displayed: the backend's crop source size when it
 * knows it (for a DNG that is the JPEG preview inside it, which can be smaller than the RAW),
 * else the full-resolution size.
 */
export function cropSourceSize(
  item: PhotoItem,
  metadata: ItemMetadata | null | undefined,
  preview: Size | null | undefined,
): Size | null {
  const width = metadata?.cropSourceWidth ?? null;
  const height = metadata?.cropSourceHeight ?? null;
  if (width && height && width > 0 && height > 0) return { width, height };
  return fullResolutionSize(item, metadata, preview);
}

// ---------------------------------------------------------------------------------------------
// Preloading
// ---------------------------------------------------------------------------------------------

/** Decoded neighbours kept alive; previews are up to 3200 px, so only a few. */
const MAX_PRELOADED = 4;
const preloaded = new Map<string, HTMLImageElement>();

/** Start loading (and decoding) a preview so stepping to it shows it at once. */
export function preloadImage(url: string): void {
  const existing = preloaded.get(url);
  if (existing) {
    preloaded.delete(url);
    preloaded.set(url, existing);
    return;
  }
  if (typeof Image === "undefined") return;
  const img = new Image();
  img.decoding = "async";
  const forget = () => {
    if (preloaded.get(url) === img) preloaded.delete(url);
  };
  img.onerror = forget;
  img.src = url;
  if (typeof img.decode === "function") img.decode().catch(forget);
  preloaded.set(url, img);
  while (preloaded.size > MAX_PRELOADED) {
    const oldest = preloaded.keys().next().value;
    if (oldest === undefined) break;
    preloaded.delete(oldest);
  }
}

/** True when `url` was preloaded and has finished loading. */
export function isPreloaded(url: string): boolean {
  const img = preloaded.get(url);
  return !!img && img.complete && img.naturalWidth > 0;
}

/** Drop every preloaded image (when the viewer closes). */
export function clearPreloaded(): void {
  preloaded.clear();
}
