// Australian English formatting for sizes, dates, durations and speeds.
//
// Names are spelt out by hand instead of going through Intl.DateTimeFormat: WebKit on macOS,
// WebKitGTK and Node ship different ICU data, and the UI (and its tests) must read the same
// everywhere. Sizes use decimal units (1 GB = 1,000,000,000 bytes), like Finder and GNOME Files.

import type { CameraDate } from "./types";

const numberFormats = new Map<number, Intl.NumberFormat>();

function numberFormat(maxFractionDigits: number): Intl.NumberFormat {
  let f = numberFormats.get(maxFractionDigits);
  if (!f) {
    f = new Intl.NumberFormat("en-AU", { maximumFractionDigits: maxFractionDigits });
    numberFormats.set(maxFractionDigits, f);
  }
  return f;
}

/** "1,910" */
export function formatNumber(n: number, maxFractionDigits = 0): string {
  return numberFormat(maxFractionDigits).format(n);
}

/** "1 photo", "12 photos", "1,910 files". `plural` defaults to `${singular}s`. */
export function plural(n: number, singular: string, pluralForm = `${singular}s`): string {
  return `${formatNumber(n)} ${n === 1 ? singular : pluralForm}`;
}

const BYTE_UNITS = ["KB", "MB", "GB", "TB", "PB"];

/** "0 bytes", "999 bytes", "1.5 KB", "12.3 MB", "342 MB", "1.2 GB", "53 GB". */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "Unknown size";
  if (bytes < 1000) return plural(Math.round(bytes), "byte");
  let value = bytes;
  let unit = -1;
  // Step up while the rounded value would print as 1,000 or more ("999.96 KB" is "1 MB").
  while (unit < BYTE_UNITS.length - 1) {
    value /= 1000;
    unit += 1;
    const digits = value < 100 ? 1 : 0;
    const rounded = Number(value.toFixed(digits));
    if (rounded < 1000) break;
  }
  const digits = value < 100 ? 1 : 0;
  return `${formatNumber(Number(value.toFixed(digits)), digits)} ${BYTE_UNITS[unit]}`;
}

/** "38.5 MB/s". */
export function formatSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "";
  return `${formatBytes(bytesPerSecond)}/s`;
}

// ---------------------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------------------

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

const CAMERA_DATE = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?/;

/**
 * Parse a camera date ("2026-11-04T10:15:30", optionally with an offset) as local wall-clock
 * time. Any offset is ignored on purpose: the photographer wants the time the camera showed
 * when the shot was taken, not that moment converted to the computer's zone.
 */
export function parseCameraDate(value: CameraDate | null | undefined): Date | null {
  if (!value) return null;
  const m = CAMERA_DATE.exec(value);
  if (!m) return null;
  const [year, month, day, hour, minute, second] = [m[1], m[2], m[3], m[4], m[5], m[6]].map((p) =>
    p === undefined ? 0 : Number(p),
  );
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) {
    return null;
  }
  const d = new Date(year, month - 1, day, hour, minute, second);
  // Reject dates JS rolled over ("2026-02-31" would otherwise become 3 March).
  if (d.getMonth() !== month - 1 || d.getDate() !== day) return null;
  return d;
}

/** "2026-11-04" for a camera date, or null. Cheap: no Date involved. */
export function cameraDayKey(value: CameraDate | null | undefined): string | null {
  if (!value) return null;
  const m = CAMERA_DATE.exec(value);
  return m ? `${m[1]}-${m[2]}-${m[3]}` : null;
}

/** "Wed 4 Nov 2026" */
export function formatDate(d: Date): string {
  return `${WEEKDAYS[d.getDay()].slice(0, 3)} ${d.getDate()} ${MONTHS[d.getMonth()].slice(0, 3)} ${d.getFullYear()}`;
}

/** "Wednesday 4 November 2026" */
export function formatLongDate(d: Date): string {
  return `${WEEKDAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]} ${d.getFullYear()}`;
}

/** "10:15 am", "12:05 pm", "12:00 am" */
export function formatTime(d: Date): string {
  const h = d.getHours();
  const hour12 = h % 12 === 0 ? 12 : h % 12;
  const minutes = String(d.getMinutes()).padStart(2, "0");
  return `${hour12}:${minutes} ${h < 12 ? "am" : "pm"}`;
}

/** "Wed 4 Nov 2026, 10:15 am" */
export function formatDateTime(d: Date): string {
  return `${formatDate(d)}, ${formatTime(d)}`;
}

/** Camera date as "Wed 4 Nov 2026, 10:15 am", or `fallback` when missing/invalid. */
export function formatCameraDateTime(value: CameraDate | null | undefined, fallback = "Unknown date"): string {
  const d = parseCameraDate(value);
  return d ? formatDateTime(d) : fallback;
}

// ---------------------------------------------------------------------------------------------
// Durations
// ---------------------------------------------------------------------------------------------

/**
 * Human duration: "less than a second", "45 seconds", "1 minute 5 seconds", "12 minutes",
 * "1 hour 5 minutes". Seconds are dropped from 10 minutes up and minutes from 10 hours up,
 * because nobody needs that precision for a transfer.
 */
export function formatDuration(totalSeconds: number): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds < 0) return "";
  const s = Math.round(totalSeconds);
  if (s < 1) return "less than a second";
  if (s < 60) return plural(s, "second");
  const hours = Math.floor(s / 3600);
  const minutes = Math.floor((s % 3600) / 60);
  const seconds = s % 60;
  if (hours === 0) {
    if (minutes >= 10 || seconds === 0) return plural(minutes, "minute");
    return `${plural(minutes, "minute")} ${plural(seconds, "second")}`;
  }
  if (hours >= 10 || minutes === 0) return plural(hours, "hour");
  return `${plural(hours, "hour")} ${plural(minutes, "minute")}`;
}

/**
 * Time left for a progress readout: "About 10 seconds left", "About 2 minutes left". Rounds
 * up so the estimate errs on the long side, and to steps that don't flicker every update.
 */
export function formatTimeLeft(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "";
  if (seconds < 5) return "A few seconds left";
  let rounded: number;
  if (seconds < 60) rounded = Math.ceil(seconds / 5) * 5;
  else if (seconds < 600) rounded = Math.ceil(seconds / 30) * 30;
  else if (seconds < 3600) rounded = Math.ceil(seconds / 60) * 60;
  else rounded = Math.ceil(seconds / 300) * 300;
  return `About ${formatDuration(rounded)} left`;
}
