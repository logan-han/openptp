/**
 * Pure geometry for the crop editor. No DOM, no React.
 *
 * Coordinate spaces:
 * - Normalised (`NormRect`): 0..1 of the *displayed frame*, which is the oriented image after
 *   `rotateQuarterTurns` clockwise quarter turns and then an optional horizontal flip. This is
 *   what `api.cropAndSave` takes.
 * - Frame pixels (`Rect`): the same frame measured in pixels (full resolution when known).
 *   Aspect locks and minimum sizes only make sense here, because a 1:1 crop of a 3:2 frame is
 *   not square in normalised units.
 * - Display pixels: the frame as drawn on screen. It is a uniform scale of frame pixels.
 */
import type { NormRect } from "../../lib/types";

export interface Size {
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

/** A rectangle in some pixel space (frame or display pixels). */
export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type QuarterTurns = 0 | 1 | 2 | 3;
export type RotateDirection = "cw" | "ccw";
export type Orientation = "landscape" | "portrait";

/** Resize handles: edges and corners, named by compass direction. */
export type Handle = "n" | "ne" | "e" | "se" | "s" | "sw" | "w" | "nw";

/** Every handle, clockwise from the top-left corner. */
export const HANDLES: readonly Handle[] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

export const FULL_RECT: NormRect = { x: 0, y: 0, width: 1, height: 1 };

/** The smallest crop side, as a fraction of the frame's shorter side. */
export const MIN_CROP_FRACTION = 0.05;

export function clamp(value: number, min: number, max: number): number {
  // When min > max the upper bound wins, so a rectangle never leaves its bounds.
  return Math.min(Math.max(value, min), max);
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

export function normaliseQuarterTurns(turns: number): QuarterTurns {
  if (!isFiniteNumber(turns)) return 0;
  return ((((Math.round(turns) % 4) + 4) % 4) as QuarterTurns);
}

/** Size of a frame after `turns` clockwise quarter turns (flipping never changes it). */
export function rotatedSize(size: Size, turns: number): Size {
  return normaliseQuarterTurns(turns) % 2 === 1
    ? { width: size.height, height: size.width }
    : { width: size.width, height: size.height };
}

export function aspectOf(size: Size): number {
  return size.height > 0 ? size.width / size.height : 1;
}

export function orientationOf(size: Size): Orientation {
  return size.width >= size.height ? "landscape" : "portrait";
}

/** Minimum crop side in frame pixels. */
export function minCropSide(frame: Size): number {
  return MIN_CROP_FRACTION * Math.min(frame.width, frame.height);
}

/** Largest size with the aspect of `content` that fits inside `box` (may scale up). */
export function fitSize(content: Size, box: Size): Size {
  if (!(content.width > 0 && content.height > 0 && box.width > 0 && box.height > 0)) {
    return { width: 0, height: 0 };
  }
  const scale = Math.min(box.width / content.width, box.height / content.height);
  return { width: content.width * scale, height: content.height * scale };
}

/** How much bigger than the fitted photo 100% has to be for zooming to be worth it. */
const MIN_ZOOM_IN = 1.25;

export interface ZoomedSize extends Size {
  /** One pixel of the photo for each pixel of the screen. */
  actual: boolean;
}

/**
 * The size to show a zoomed `photo` at, in CSS pixels, on a screen with `pixelRatio` pixels to
 * each of those. That is 100%, unless the photo is about that big when it is `fitted` to the
 * window (a small photo or a big screen): then it is twice the fitted size, so that zooming
 * always gets clearly closer.
 */
export function zoomedSize(photo: Size, fitted: Size, pixelRatio: number): ZoomedSize {
  const ratio = pixelRatio > 0 ? pixelRatio : 1;
  const width = photo.width / ratio;
  if (width >= fitted.width * MIN_ZOOM_IN) return { width, height: photo.height / ratio, actual: true };
  return { width: fitted.width * 2, height: fitted.height * 2, actual: false };
}

// ---------------------------------------------------------------------------------------------
// Conversions
// ---------------------------------------------------------------------------------------------

/** Normalised rect to pixels of a frame (or of the display, which works the same way). */
export function toPixels(rect: NormRect, frame: Size): Rect {
  return {
    x: rect.x * frame.width,
    y: rect.y * frame.height,
    width: rect.width * frame.width,
    height: rect.height * frame.height,
  };
}

/** Pixels of a frame (or of the display) to a normalised rect. */
export function toNorm(rect: Rect, frame: Size): NormRect {
  if (!(frame.width > 0 && frame.height > 0)) return { ...FULL_RECT };
  return {
    x: rect.x / frame.width,
    y: rect.y / frame.height,
    width: rect.width / frame.width,
    height: rect.height / frame.height,
  };
}

/** Normalised rect to display pixels for drawing the overlay. */
export const normToDisplay = toPixels;

/** Display pixels (for example a rectangle drawn with the pointer) to a normalised rect. */
export const displayToNorm = toNorm;

/**
 * Tidy a normalised rect: a negative width or height (dragged past the opposite edge) is
 * turned around, then the rect is clamped into the unit square. Non-finite input gives the
 * full frame.
 */
export function normaliseRect(rect: NormRect): NormRect {
  let { x, y, width, height } = rect;
  if (![x, y, width, height].every(isFiniteNumber)) return { ...FULL_RECT };
  if (width < 0) {
    x += width;
    width = -width;
  }
  if (height < 0) {
    y += height;
    height = -height;
  }
  const left = clamp(x, 0, 1);
  const top = clamp(y, 0, 1);
  const right = clamp(x + width, left, 1);
  const bottom = clamp(y + height, top, 1);
  return { x: left, y: top, width: right - left, height: bottom - top };
}

/** Round to `digits` decimals for the API, staying inside the unit square. */
export function roundRect(rect: NormRect, digits = 6): NormRect {
  const factor = 10 ** digits;
  const round = (value: number) => Math.round(value * factor) / factor;
  const n = normaliseRect(rect);
  const x = round(n.x);
  const y = round(n.y);
  return {
    x,
    y,
    width: Math.min(round(n.width), round(1 - x)),
    height: Math.min(round(n.height), round(1 - y)),
  };
}

/** Output size in pixels of a normalised crop of `frame` (at least 1 x 1). */
export function outputSize(rect: NormRect, frame: Size): Size {
  return {
    width: Math.max(1, Math.round(rect.width * frame.width)),
    height: Math.max(1, Math.round(rect.height * frame.height)),
  };
}

// ---------------------------------------------------------------------------------------------
// Constraining, moving and resizing (pixel space)
// ---------------------------------------------------------------------------------------------

/**
 * Keep a pixel rect inside `bounds` and at least `min` on each side (as far as the bounds
 * allow). The rect is shrunk only when it is larger than the bounds; otherwise it is moved.
 */
export function clampRect(rect: Rect, bounds: Size, min = 0): Rect {
  const width = clamp(rect.width, Math.min(min, bounds.width), bounds.width);
  const height = clamp(rect.height, Math.min(min, bounds.height), bounds.height);
  return {
    x: clamp(rect.x, 0, bounds.width - width),
    y: clamp(rect.y, 0, bounds.height - height),
    width,
    height,
  };
}

/** Move by (dx, dy), stopping at the edges of `bounds`. The size never changes. */
export function moveRect(rect: Rect, dx: number, dy: number, bounds: Size): Rect {
  return {
    x: clamp(rect.x + dx, 0, Math.max(0, bounds.width - rect.width)),
    y: clamp(rect.y + dy, 0, Math.max(0, bounds.height - rect.height)),
    width: rect.width,
    height: rect.height,
  };
}

export interface ResizeOptions {
  bounds: Size;
  /** Locked width / height in pixels, or null for a free crop. */
  aspect: number | null;
  /** Minimum side in pixels. */
  min: number;
}

/**
 * Resize `start` by dragging `handle` by (dx, dy) pixels. Without an aspect lock each moved
 * edge stops at the bounds and at `min` from the opposite edge. With a lock, corners scale
 * about the opposite corner (following the pointer projected onto the diagonal) and edges
 * scale about the middle of the opposite edge, shifting sideways when needed to stay inside.
 */
export function resizeRect(start: Rect, handle: Handle, dx: number, dy: number, options: ResizeOptions): Rect {
  const { bounds, min } = options;
  const aspect = options.aspect != null && options.aspect > 0 && Number.isFinite(options.aspect) ? options.aspect : null;
  const west = handle.includes("w");
  const east = handle.includes("e");
  const north = handle.includes("n");
  const south = handle.includes("s");

  if (aspect === null) {
    const minWidth = Math.min(min, bounds.width);
    const minHeight = Math.min(min, bounds.height);
    let left = start.x;
    let right = start.x + start.width;
    let top = start.y;
    let bottom = start.y + start.height;
    if (west) left = clamp(left + dx, 0, Math.max(0, right - minWidth));
    if (east) right = clamp(right + dx, Math.min(bounds.width, left + minWidth), bounds.width);
    if (north) top = clamp(top + dy, 0, Math.max(0, bottom - minHeight));
    if (south) bottom = clamp(bottom + dy, Math.min(bounds.height, top + minHeight), bounds.height);
    return { x: left, y: top, width: right - left, height: bottom - top };
  }

  // Smallest width that keeps both sides at least `min`.
  const minWidth = Math.max(min, min * aspect);

  if ((north || south) && (east || west)) {
    const signX = east ? 1 : -1;
    const signY = south ? 1 : -1;
    const anchorX = east ? start.x : start.x + start.width;
    const anchorY = south ? start.y : start.y + start.height;
    // Outward extents from the anchor after the move, projected onto the (aspect, 1) diagonal.
    const extentX = start.width + signX * dx;
    const extentY = start.height + signY * dy;
    const projectedHeight = (extentX * aspect + extentY) / (aspect * aspect + 1);
    const roomX = east ? bounds.width - anchorX : anchorX;
    const roomY = south ? bounds.height - anchorY : anchorY;
    const width = clamp(projectedHeight * aspect, minWidth, Math.min(roomX, roomY * aspect));
    const height = width / aspect;
    return {
      x: east ? anchorX : anchorX - width,
      y: south ? anchorY : anchorY - height,
      width,
      height,
    };
  }

  if (east || west) {
    const right = start.x + start.width;
    const centreY = start.y + start.height / 2;
    const proposed = east ? start.width + dx : start.width - dx;
    const room = east ? bounds.width - start.x : right;
    const width = clamp(proposed, minWidth, Math.min(room, bounds.height * aspect));
    const height = width / aspect;
    return {
      x: east ? start.x : right - width,
      y: clamp(centreY - height / 2, 0, bounds.height - height),
      width,
      height,
    };
  }

  const bottom = start.y + start.height;
  const centreX = start.x + start.width / 2;
  const proposed = south ? start.height + dy : start.height - dy;
  const room = south ? bounds.height - start.y : bottom;
  const height = clamp(proposed, minWidth / aspect, Math.min(room, bounds.width / aspect));
  const width = height * aspect;
  return {
    x: clamp(centreX - width / 2, 0, bounds.width - width),
    y: south ? start.y : bottom - height,
    width,
    height,
  };
}

/**
 * The largest rect of `aspect` (width / height) inside `bounds`, scaled linearly by `scale`,
 * centred on `centre` (the middle of the bounds by default) and moved back inside if needed.
 */
export function centredAspectRect(bounds: Size, aspect: number, scale = 1, centre?: Point): Rect {
  const largest = fitSize({ width: aspect, height: 1 }, bounds);
  const k = clamp(scale, 0, 1);
  const width = largest.width * k;
  const height = largest.height * k;
  const c = centre ?? { x: bounds.width / 2, y: bounds.height / 2 };
  return clampRect({ x: c.x - width / 2, y: c.y - height / 2, width, height }, bounds);
}

/**
 * Re-shape `rect` to `aspect`, keeping its centre and, as far as the bounds allow, its area
 * (used for the portrait/landscape swap and after the frame changes shape).
 */
export function fitAspect(rect: Rect, aspect: number, bounds: Size, min = 0): Rect {
  if (!(aspect > 0 && Number.isFinite(aspect))) return clampRect(rect, bounds, min);
  const area = Math.max(rect.width * rect.height, 0);
  let width = Math.sqrt(area * aspect);
  let height = width / aspect;
  if (width > 0) {
    const shrink = Math.min(1, bounds.width / width, bounds.height / height);
    width *= shrink;
    height *= shrink;
  }
  const minWidth = Math.min(Math.max(min, min * aspect), bounds.width, bounds.height * aspect);
  if (!(width >= minWidth)) {
    width = minWidth;
    height = width / aspect;
  }
  const centreX = rect.x + rect.width / 2;
  const centreY = rect.y + rect.height / 2;
  return clampRect({ x: centreX - width / 2, y: centreY - height / 2, width, height }, bounds);
}

export function rectCentre(rect: Rect): Point {
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
}

// ---------------------------------------------------------------------------------------------
// Rotation and flipping
// ---------------------------------------------------------------------------------------------

/**
 * Where a normalised crop ends up when the displayed picture turns a quarter on screen, so it
 * keeps covering the same part of the photo.
 */
export function rotateNormRect(rect: NormRect, direction: RotateDirection): NormRect {
  return direction === "cw"
    ? { x: 1 - rect.y - rect.height, y: rect.x, width: rect.height, height: rect.width }
    : { x: rect.y, y: 1 - rect.x - rect.width, width: rect.height, height: rect.width };
}

/** Where a normalised crop ends up when the displayed picture is mirrored left to right. */
export function flipNormRect(rect: NormRect): NormRect {
  return { ...rect, x: 1 - rect.x - rect.width };
}

/**
 * New `rotateQuarterTurns` after turning the *displayed* picture a quarter on screen. The API
 * rotates first and flips second, and a flip reverses the sense of a later rotation, so with
 * the flip on a clockwise turn on screen is one quarter turn less.
 */
export function rotateTurns(turns: number, flipped: boolean, direction: RotateDirection): QuarterTurns {
  const step = direction === "cw" ? 1 : -1;
  return normaliseQuarterTurns(turns + (flipped ? -step : step));
}

/**
 * CSS transform that shows the oriented image rotated then flipped, matching the backend.
 * CSS applies the right-most function first, so the rotation comes last in the string.
 */
export function imageTransform(turns: number, flipped: boolean): string {
  const parts: string[] = [];
  if (flipped) parts.push("scaleX(-1)");
  const quarter = normaliseQuarterTurns(turns);
  if (quarter !== 0) parts.push(`rotate(${quarter * 90}deg)`);
  return parts.length > 0 ? parts.join(" ") : "none";
}

/**
 * Box for the image element inside a displayed frame of `display` size: before rotation the
 * element has the unrotated proportions, centred so that turning it about its centre fills
 * the frame exactly.
 */
export function imageBox(display: Size, turns: number): Rect {
  const element = rotatedSize(display, turns);
  return {
    x: (display.width - element.width) / 2,
    y: (display.height - element.height) / 2,
    width: element.width,
    height: element.height,
  };
}

// ---------------------------------------------------------------------------------------------
// Aspect presets
// ---------------------------------------------------------------------------------------------

/** Focal lengths (35 mm equivalent) a crop can frame a photo like. */
export const FOCAL_TARGETS_MM = [35, 50, 85, 135] as const;

export type FocalTargetMm = (typeof FOCAL_TARGETS_MM)[number];

/**
 * The longest focal crop offered, as a multiple of the photo's own focal length. Four times
 * keeps a quarter of each side, a sixteenth of the pixels.
 */
export const MAX_FOCAL_CROP_FACTOR = 4;

export type AspectPresetId = "free" | "original" | "1:1" | "4:5" | "3:2" | "16:9" | `${FocalTargetMm}mm`;

export interface AspectPreset {
  id: AspectPresetId;
  label: string;
  /**
   * free: no lock; source: the photo's own proportions; ratio: `ratio`; focal: frames the photo
   * as a longer lens would, at its own proportions.
   */
  kind: "free" | "source" | "ratio" | "focal";
  /** Long side over short side, for `ratio` presets. */
  ratio?: number;
  /** Equivalent focal length the crop frames like, for `focal` presets. */
  focalMm?: number;
}

export const ASPECT_PRESETS: readonly AspectPreset[] = [
  { id: "free", label: "Free", kind: "free" },
  { id: "original", label: "Original", kind: "source" },
  { id: "1:1", label: "1:1", kind: "ratio", ratio: 1 },
  { id: "4:5", label: "4:5", kind: "ratio", ratio: 5 / 4 },
  { id: "3:2", label: "3:2", kind: "ratio", ratio: 3 / 2 },
  { id: "16:9", label: "16:9", kind: "ratio", ratio: 16 / 9 },
  ...FOCAL_TARGETS_MM.map((mm): AspectPreset => ({ id: `${mm}mm`, label: `${mm} mm`, kind: "focal", focalMm: mm })),
];

export function presetById(id: AspectPresetId): AspectPreset {
  return ASPECT_PRESETS.find((p) => p.id === id) ?? ASPECT_PRESETS[0];
}

/**
 * The presets to offer for a photo taken at `nativeFocalMm` (35 mm equivalent, from its
 * metadata): every ratio, and the focal crops that suit it. With the focal length unknown there
 * are no focal crops, since there is nothing to scale from.
 */
export function presetsFor(nativeFocalMm: number | null | undefined): AspectPreset[] {
  return ASPECT_PRESETS.filter((p) => p.kind !== "focal" || focalCropScale(nativeFocalMm, p.focalMm ?? 0) !== null);
}

/** Long side over short side of a preset in `frame`, or null for Free. */
export function presetLongRatio(preset: AspectPreset, frame: Size): number | null {
  switch (preset.kind) {
    case "free":
      return null;
    case "ratio":
      return preset.ratio ?? null;
    case "source":
    case "focal": {
      const long = Math.max(frame.width, frame.height);
      const short = Math.min(frame.width, frame.height);
      return short > 0 ? long / short : null;
    }
  }
}

/** Width / height of a long-over-short ratio in the given orientation. */
export function orientedRatio(longRatio: number, orientation: Orientation): number {
  return orientation === "landscape" ? longRatio : 1 / longRatio;
}

/** Locked width / height in pixels for a preset, or null when the crop is free. */
export function presetAspect(preset: AspectPreset, frame: Size, orientation: Orientation | null): number | null {
  const long = presetLongRatio(preset, frame);
  if (long === null) return null;
  return orientedRatio(long, orientation ?? orientationOf(frame));
}

/** Whether a preset can be swapped between portrait and landscape. */
export function canSwapOrientation(preset: AspectPreset, frame: Size): boolean {
  if (preset.kind !== "ratio" && preset.kind !== "source") return false;
  const long = presetLongRatio(preset, frame);
  return long !== null && Math.abs(long - 1) > 1e-6;
}

/**
 * Linear scale of a centred crop that makes a photo taken at `nativeMm` (35 mm equivalent) frame
 * like a `targetMm` lens: native / target, so 28 mm to 50 mm keeps 0.56 of each side. Null when
 * the native focal length is unknown, the target isn't longer than it, or the target is more
 * than MAX_FOCAL_CROP_FACTOR times it.
 */
export function focalCropScale(nativeMm: number | null | undefined, targetMm: number): number | null {
  if (nativeMm == null || !Number.isFinite(nativeMm) || nativeMm <= 0) return null;
  if (!Number.isFinite(targetMm) || targetMm <= nativeMm || targetMm > nativeMm * MAX_FOCAL_CROP_FACTOR) return null;
  return nativeMm / targetMm;
}

export interface PresetResult {
  rect: Rect;
  orientation: Orientation | null;
}

/**
 * Apply a preset to the current crop (pixel space). Ratio presets give the largest crop of
 * that shape around the current crop's centre, in the frame's orientation. Focal presets give
 * a centred crop of the frame's own shape at `focalCropScale` from `nativeFocalMm`, or null
 * when the photo can't make that crop (see `presetsFor`). Free leaves the crop alone.
 */
export function applyPreset(
  preset: AspectPreset,
  current: Rect,
  frame: Size,
  nativeFocalMm: number | null | undefined,
): PresetResult | null {
  if (preset.kind === "free") return { rect: current, orientation: null };
  const orientation = orientationOf(frame);
  if (preset.kind === "focal") {
    const scale = focalCropScale(nativeFocalMm, preset.focalMm ?? 0);
    if (scale === null) return null;
    return { rect: centredAspectRect(frame, aspectOf(frame), scale), orientation };
  }
  const aspect = presetAspect(preset, frame, orientation) ?? aspectOf(frame);
  return { rect: centredAspectRect(frame, aspect, 1, rectCentre(current)), orientation };
}

// ---------------------------------------------------------------------------------------------
// Readouts
// ---------------------------------------------------------------------------------------------

const COMMON_RATIOS: readonly [number, number][] = [
  [1, 1],
  [5, 4],
  [4, 3],
  [7, 5],
  [3, 2],
  [16, 10],
  [5, 3],
  [16, 9],
  [2, 1],
  [21, 9],
];

/** "3:2", "4:5", "1:1", or "1.43:1" / "1:1.43" when it isn't a common ratio. */
export function describeRatio(width: number, height: number): string {
  if (!(width > 0 && height > 0)) return "";
  const ratio = width / height;
  const landscape = ratio >= 1;
  const long = landscape ? ratio : 1 / ratio;
  for (const [a, b] of COMMON_RATIOS) {
    const target = a / b;
    if (Math.abs(long - target) / target < 0.005) return landscape ? `${a}:${b}` : `${b}:${a}`;
  }
  const value = long.toFixed(2);
  return landscape ? `${value}:1` : `1:${value}`;
}
