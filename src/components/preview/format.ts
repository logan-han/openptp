/** Display formatting for the viewer, info panel and crop editor (Australian English). */
import type { ApiError, CameraDate, CameraFile, FileFormat } from "../../lib/types";

const LOCALE = "en-AU";

const integer = new Intl.NumberFormat(LOCALE, { maximumFractionDigits: 0 });

export function formatCount(value: number): string {
  return integer.format(value);
}

/** "12 of 340" for the 0-based `index`. */
export function formatPosition(index: number, total: number): string {
  return `${formatCount(index + 1)} of ${formatCount(total)}`;
}

// ---------------------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------------------

export interface CameraDateParts {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
  second: number;
  /** "+10:00", "-03:30", "Z", or null when the camera gave no zone. */
  offset: string | null;
}

const CAMERA_DATE = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?\s*(Z|[+-]\d{2}:?\d{2})?$/;

/** Parse a camera date ("YYYY-MM-DDTHH:MM:SS", optional offset) without shifting time zones. */
export function parseCameraDate(value: CameraDate | null | undefined): CameraDateParts | null {
  if (!value) return null;
  const m = CAMERA_DATE.exec(value.trim());
  if (!m) return null;
  const [year, month, day, hour, minute] = [m[1], m[2], m[3], m[4], m[5]].map(Number);
  const second = m[6] ? Number(m[6]) : 0;
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 60) {
    return null;
  }
  let offset: string | null = m[7] ?? null;
  if (offset && offset !== "Z" && !offset.includes(":")) offset = `${offset.slice(0, 3)}:${offset.slice(3)}`;
  return { year, month, day, hour, minute, second, offset };
}

// The parts are assembled by hand: engines disagree on the joiner ("," or "at").
const dateParts = new Intl.DateTimeFormat(LOCALE, {
  weekday: "short",
  day: "numeric",
  month: "short",
  year: "numeric",
  hour: "numeric",
  minute: "2-digit",
  second: "2-digit",
  hour12: true,
  timeZone: "UTC",
});

/**
 * Capture time exactly as the camera recorded it (camera clocks have no reliable zone, so the
 * wall time is shown as is). "short": "4 Nov 2026, 3:42 pm"; "long" adds the weekday, seconds
 * and the offset when there is one. Null when the date is missing or unreadable.
 */
export function formatCaptureDate(value: CameraDate | null | undefined, style: "short" | "long" = "short"): string | null {
  const parts = parseCameraDate(value);
  if (!parts) return null;
  const date = new Date(
    Date.UTC(parts.year, parts.month - 1, parts.day, parts.hour, parts.minute, Math.min(parts.second, 59)),
  );
  if (Number.isNaN(date.getTime())) return null;
  const p: Partial<Record<Intl.DateTimeFormatPartTypes, string>> = {};
  for (const part of dateParts.formatToParts(date)) p[part.type] = part.value;
  // A no-break space keeps "11:01 am" together when the info panel wraps the line.
  const period = p.dayPeriod ? ` ${p.dayPeriod.toLowerCase()}` : "";
  const day = `${p.day} ${p.month} ${p.year}`;
  if (style === "short") return `${day}, ${p.hour}:${p.minute}${period}`;
  const text = `${p.weekday} ${day}, ${p.hour}:${p.minute}:${p.second}${period}`;
  if (!parts.offset) return text;
  return `${text} (UTC${parts.offset === "Z" ? "" : parts.offset})`;
}

// ---------------------------------------------------------------------------------------------
// Sizes and numbers
// ---------------------------------------------------------------------------------------------

const BYTE_UNITS = ["KB", "MB", "GB", "TB"];

/** Decimal units like Finder and GNOME Files: "940 B", "12.3 MB", "128 MB", "1.9 GB". */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1000) return `${Math.round(bytes)} B`;
  let value = bytes;
  let unit = -1;
  do {
    value /= 1000;
    unit += 1;
  } while (value >= 999.95 && unit < BYTE_UNITS.length - 1);
  const digits = value < 100 ? 1 : 0;
  return `${value.toFixed(digits)} ${BYTE_UNITS[unit]}`;
}

function trimNumber(value: number, digits: number): string {
  return String(Number(value.toFixed(digits)));
}

/** "4,512 x 3,008 px" */
export function formatDimensions(width: number, height: number): string {
  return `${formatCount(width)} x ${formatCount(height)} px`;
}

/** "25.6 MP" */
export function formatMegapixels(width: number, height: number): string {
  return `${((width * height) / 1_000_000).toFixed(1)} MP`;
}

/** "f/2.8", "f/4", "f/11" */
export function formatAperture(fNumber: number): string {
  return `f/${trimNumber(fNumber, 1)}`;
}

/** "18.3 mm" */
export function formatFocalLength(mm: number): string {
  return `${trimNumber(mm, 1)} mm`;
}

/**
 * Tooltip of a focal-length crop preset: "Frame as a 50 mm lens would (from 28 mm)". The
 * article follows how the number is said: "an 85 mm lens", "an 18 mm lens".
 */
export function focalCropTip(targetMm: number, nativeMm: number): string {
  const lens = formatFocalLength(targetMm);
  const article = /^(8|1[18](?!\d))/.test(lens) ? "an" : "a";
  return `Frame as ${article} ${lens} lens would (from ${formatFocalLength(nativeMm)})`;
}

/** The backend gives "1/250" or `2.5"`; show both in seconds: "1/250 s", "2.5 s". */
export function formatShutter(exposureTime: string): string {
  const value = exposureTime.trim();
  const seconds = value.replace(/(["″]|s|sec)$/i, "").trim();
  if (/^\d+(\.\d+)?(\/\d+(\.\d+)?)?$/.test(seconds)) return `${seconds} s`;
  return value;
}

/** "ISO 200" (cameras never group ISO digits). */
export function formatIso(iso: number): string {
  return `ISO ${Math.round(iso)}`;
}

/** "+0.7 EV", "−1.3 EV", "0 EV" */
export function formatExposureBias(ev: number): string {
  if (!Number.isFinite(ev) || Math.abs(ev) < 0.05) return "0 EV";
  const sign = ev > 0 ? "+" : "−";
  return `${sign}${Math.abs(ev).toFixed(1)} EV`;
}

/**
 * The maker named once: "Example Camera X1" from Make "Example Imaging" and Model "Example
 * Camera X1", but "Example Imaging X1" when the model is just "X1".
 */
export function cameraName(make: string | null | undefined, model: string | null | undefined): string | null {
  const mk = make?.trim() ?? "";
  const md = model?.trim() ?? "";
  if (!md) return mk || null;
  if (!mk) return md;
  const brand = mk.split(/[\s,]+/)[0]?.toLowerCase() ?? "";
  if (brand && md.toLowerCase().startsWith(brand)) return md;
  return `${mk} ${md}`;
}

// ---------------------------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------------------------

/** "JPG" from "IMG_1234.JPG"; "" when there is no extension. */
export function extensionOf(filename: string): string {
  const dot = filename.lastIndexOf(".");
  return dot > 0 && dot < filename.length - 1 ? filename.slice(dot + 1).toUpperCase() : "";
}

const FORMAT_LABELS: Record<FileFormat, string> = {
  jpeg: "JPEG",
  dng: "DNG",
  raw: "RAW",
  heif: "HEIF",
  tiff: "TIFF",
  png: "PNG",
  video: "Video",
  audio: "Audio",
  other: "File",
};

/** "JPEG", "DNG", "PEF" (other RAW), "MOV" (video), ... */
export function fileTypeLabel(file: Pick<CameraFile, "format" | "filename">): string {
  const ext = extensionOf(file.filename);
  switch (file.format) {
    case "raw":
    case "video":
    case "audio":
    case "other":
      return ext || FORMAT_LABELS[file.format];
    default:
      return FORMAT_LABELS[file.format];
  }
}

/** Human list of file names: "A.JPG", "A.JPG and A.DNG", "A, B and C". */
export function listNames(names: readonly string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/** Anything a backend call rejects with, as an ApiError with a plain sentence. */
export function asApiError(err: unknown, fallback: string): ApiError {
  if (err && typeof err === "object" && "message" in err) {
    const e = err as Partial<ApiError> & { message: unknown };
    const message = typeof e.message === "string" && e.message.trim() ? e.message : fallback;
    return {
      kind: e.kind ?? "internal",
      message,
      detail: typeof e.detail === "string" && e.detail ? e.detail : null,
    };
  }
  return { kind: "internal", message: fallback, detail: err == null ? null : String(err) };
}
