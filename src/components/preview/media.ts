/** Media URLs, capabilities per item and preview preloading for the viewer. */
import { api } from "../../lib/api";
import { opensInDefaultApp } from "../../lib/fileTypes";
import type { CameraFile, FileFormat, ItemMetadata, PhotoItem, Settings } from "../../lib/types";
import type { Size } from "./cropMath";

/** Formats the backend can render a preview for, and crop. RAW files show the JPEG inside them. */
const PREVIEWABLE: ReadonlySet<FileFormat> = new Set<FileFormat>(["jpeg", "dng", "raw", "png"]);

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

/** Every pixel of the picture the preview shows. `attempt` works as in {@link previewSrc}. */
export function fullSrc(session: number, item: PhotoItem, attempt = 0): string {
  const v = cacheBuster(item);
  return api.fullUrl(session, item.primary, attempt > 0 ? `${v}~retry${attempt}` : v);
}

/** The backend can render a preview: not a video, and the primary file is JPEG, PNG or RAW. */
export function isPreviewable(item: PhotoItem): boolean {
  const file = primaryFile(item);
  return item.kind !== "video" && file !== null && PREVIEWABLE.has(file.format);
}

/** Crop works on photos whose primary file is JPEG, PNG or RAW. */
export function isCroppable(item: PhotoItem): boolean {
  const file = primaryFile(item);
  return item.kind === "photo" && file !== null && PREVIEWABLE.has(file.format);
}

/** Only RAW files, no JPEG beside them. */
export function isRawOnly(item: PhotoItem): boolean {
  return item.hasRaw && !item.hasJpeg;
}

/** What the viewer offers for an original it can't show in full itself. */
export type OriginalAction = "open" | "reveal";

/**
 * Videos, RAW-only shots and anything OpenPTP can't preview open in the default app when their
 * name says they are photos, RAW files or videos. Anything else is shown in Finder or the file
 * manager instead (see src/lib/fileTypes.ts). Null when the viewer shows the item itself.
 */
export function originalAction(item: PhotoItem): OriginalAction | null {
  if (!(item.kind === "video" || isRawOnly(item) || !isPreviewable(item))) return null;
  const file = primaryFile(item);
  return file && opensInDefaultApp(file.filename) ? "open" : "reveal";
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

export interface CropSource {
  /** Pixels the crop is cut from, as displayed. */
  size: Size;
  /** The backend measured the picture, and its shape agrees with the preview's. */
  exact: boolean;
  /** The backend's size didn't fit the preview, so the preview's own size stands in. */
  approximate: boolean;
}

/** How far apart two pictures' proportions may be and still be the same picture. */
const SAME_PROPORTIONS = 0.01;

function hasSize(size: Size | null | undefined): size is Size {
  return !!size && size.width > 0 && size.height > 0;
}

/** `size` turned to the landscape or portrait shape of `shown`, when both have one. */
function matchShape(size: Size, shown: Size | null | undefined): Size {
  if (!hasSize(shown) || shown.width === shown.height || size.width === size.height) return size;
  const shownLandscape = shown.width > shown.height;
  const sizeLandscape = size.width > size.height;
  return shownLandscape === sizeLandscape ? size : { width: size.height, height: size.width };
}

/** Whether two sizes can be the same picture at different scales. */
export function sameProportions(a: Size, b: Size): boolean {
  const want = b.width / b.height;
  return Math.abs(a.width / a.height - want) <= SAME_PROPORTIONS * want;
}

/**
 * The picture a crop is cut from, as displayed: the backend's crop source size when it knows it
 * (for a RAW file that is the JPEG inside it, which can be smaller than the RAW), else the
 * full-resolution size. The backend's size is turned to the shape of `shown` (the preview, or
 * the thumbnail until it loads), as the backend can turn an EXIF size that a camera already
 * wrote upright. When even then its proportions differ from the loaded `preview`, it describes
 * some other picture, and the preview's own size stands in so that aspect locks stay true.
 */
export function cropSource(
  item: PhotoItem,
  metadata: ItemMetadata | null | undefined,
  shown: Size | null | undefined,
  preview: Size | null | undefined = shown,
): CropSource | null {
  const width = metadata?.cropSourceWidth ?? null;
  const height = metadata?.cropSourceHeight ?? null;
  if (width && height && width > 0 && height > 0) {
    const size = matchShape({ width, height }, shown);
    if (hasSize(preview) && !sameProportions(size, preview)) {
      return { size: { width: preview.width, height: preview.height }, exact: false, approximate: true };
    }
    return { size, exact: true, approximate: false };
  }
  const full = fullResolutionSize(item, metadata, shown);
  return full ? { size: full, exact: false, approximate: false } : null;
}

/**
 * Long edge the backend scales previews down to (`PREVIEW_MAX_EDGE` in
 * crates/openptp-core/src/imaging/mod.rs). It never scales one up.
 */
export const PREVIEW_MAX_EDGE = 3200;

/**
 * Size of the picture {@link fullSrc} gives, as displayed, before it has loaded: the preview's own
 * when that wasn't scaled down, else the size a crop is cut from, which is the same picture. Null
 * when nothing known fits the preview.
 */
export function fullPictureSize(
  item: PhotoItem,
  metadata: ItemMetadata | null | undefined,
  preview: Size | null | undefined,
): Size | null {
  if (!hasSize(preview)) return null;
  if (Math.max(preview.width, preview.height) < PREVIEW_MAX_EDGE) return preview;
  const source = cropSource(item, metadata, preview);
  if (!source || !sameProportions(source.size, preview)) return null;
  return !source.approximate && source.size.width >= preview.width ? source.size : null;
}

/** The size of {@link cropSource}. */
export function cropSourceSize(
  item: PhotoItem,
  metadata: ItemMetadata | null | undefined,
  preview: Size | null | undefined,
): Size | null {
  return cropSource(item, metadata, preview)?.size ?? null;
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
