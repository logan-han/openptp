import { describe, expect, it } from "vitest";

import {
  cameraDayKey,
  formatBytes,
  formatCameraDateTime,
  formatDate,
  formatDateTime,
  formatDuration,
  formatLongDate,
  formatNumber,
  formatSpeed,
  formatTime,
  formatTimeLeft,
  parseCameraDate,
  plural,
} from "./format";

describe("formatBytes", () => {
  it("uses decimal units with sensible precision", () => {
    expect(formatBytes(0)).toBe("0 bytes");
    expect(formatBytes(1)).toBe("1 byte");
    expect(formatBytes(999)).toBe("999 bytes");
    expect(formatBytes(1500)).toBe("1.5 KB");
    expect(formatBytes(12_345_678)).toBe("12.3 MB");
    expect(formatBytes(342_000_000)).toBe("342 MB");
    expect(formatBytes(1_200_000_000)).toBe("1.2 GB");
    expect(formatBytes(53_000_000_000)).toBe("53 GB");
    expect(formatBytes(48_512_000_000)).toBe("48.5 GB");
    expect(formatBytes(2_500_000_000_000)).toBe("2.5 TB");
  });

  it("rolls over to the next unit instead of printing 1,000", () => {
    expect(formatBytes(999_960)).toBe("1 MB");
    expect(formatBytes(999_499)).toBe("999 KB");
  });

  it("copes with nonsense", () => {
    expect(formatBytes(-1)).toBe("Unknown size");
    expect(formatBytes(Number.NaN)).toBe("Unknown size");
  });
});

describe("numbers and plurals", () => {
  it("groups thousands the Australian way", () => {
    expect(formatNumber(1910)).toBe("1,910");
    expect(formatNumber(1234.56, 1)).toBe("1,234.6");
  });

  it("pluralises", () => {
    expect(plural(1, "photo")).toBe("1 photo");
    expect(plural(12, "photo")).toBe("12 photos");
    expect(plural(2, "copy", "copies")).toBe("2 copies");
    expect(plural(3000, "file")).toBe("3,000 files");
  });
});

describe("speeds", () => {
  it("formats bytes per second", () => {
    expect(formatSpeed(38_500_000)).toBe("38.5 MB/s");
    expect(formatSpeed(0)).toBe("");
    expect(formatSpeed(Number.POSITIVE_INFINITY)).toBe("");
  });
});

describe("camera dates", () => {
  it("parses as local wall-clock time and ignores offsets", () => {
    const d = parseCameraDate("2026-11-04T10:15:30+10:00")!;
    expect(d.getFullYear()).toBe(2026);
    expect(d.getMonth()).toBe(10);
    expect(d.getDate()).toBe(4);
    expect(d.getHours()).toBe(10);
    expect(d.getMinutes()).toBe(15);
    expect(d.getSeconds()).toBe(30);
  });

  it("accepts a space separator, date-only values and missing seconds", () => {
    expect(parseCameraDate("2026-11-04 10:15:30")?.getHours()).toBe(10);
    expect(parseCameraDate("2026-11-04")?.getHours()).toBe(0);
    expect(parseCameraDate("2026-11-04T07:05")?.getMinutes()).toBe(5);
  });

  it("rejects invalid dates instead of rolling them over", () => {
    expect(parseCameraDate("2026-02-31T10:00:00")).toBeNull();
    expect(parseCameraDate("2026-13-01T10:00:00")).toBeNull();
    expect(parseCameraDate("2026-11-04T25:00:00")).toBeNull();
    expect(parseCameraDate("yesterday")).toBeNull();
    expect(parseCameraDate(null)).toBeNull();
    expect(parseCameraDate("")).toBeNull();
  });

  it("extracts the day key without building a Date", () => {
    expect(cameraDayKey("2026-11-04T10:15:30+10:00")).toBe("2026-11-04");
    expect(cameraDayKey(null)).toBeNull();
    expect(cameraDayKey("junk")).toBeNull();
  });
});

describe("date formatting", () => {
  const d = new Date(2026, 10, 4, 10, 15);

  it("formats short and long dates in en-AU order", () => {
    expect(formatDate(d)).toBe("Wed 4 Nov 2026");
    expect(formatLongDate(d)).toBe("Wednesday 4 November 2026");
    expect(formatLongDate(new Date(2026, 9, 31))).toBe("Saturday 31 October 2026");
  });

  it("formats times with lower-case am/pm", () => {
    expect(formatTime(d)).toBe("10:15 am");
    expect(formatTime(new Date(2026, 10, 4, 0, 5))).toBe("12:05 am");
    expect(formatTime(new Date(2026, 10, 4, 12, 0))).toBe("12:00 pm");
    expect(formatTime(new Date(2026, 10, 4, 18, 42))).toBe("6:42 pm");
  });

  it("combines date and time", () => {
    expect(formatDateTime(d)).toBe("Wed 4 Nov 2026, 10:15 am");
    expect(formatCameraDateTime("2026-11-04T10:15:00")).toBe("Wed 4 Nov 2026, 10:15 am");
    expect(formatCameraDateTime(null)).toBe("Unknown date");
    expect(formatCameraDateTime("bad", "No date")).toBe("No date");
  });
});

describe("durations", () => {
  it("reads naturally", () => {
    expect(formatDuration(0.4)).toBe("less than a second");
    expect(formatDuration(1)).toBe("1 second");
    expect(formatDuration(45)).toBe("45 seconds");
    expect(formatDuration(60)).toBe("1 minute");
    expect(formatDuration(65)).toBe("1 minute 5 seconds");
    expect(formatDuration(12 * 60 + 30)).toBe("12 minutes");
    expect(formatDuration(3600)).toBe("1 hour");
    expect(formatDuration(3900)).toBe("1 hour 5 minutes");
    expect(formatDuration(11 * 3600 + 120)).toBe("11 hours");
    expect(formatDuration(-1)).toBe("");
  });

  it("rounds time left up to calm steps", () => {
    expect(formatTimeLeft(3)).toBe("A few seconds left");
    expect(formatTimeLeft(7)).toBe("About 10 seconds left");
    expect(formatTimeLeft(41)).toBe("About 45 seconds left");
    expect(formatTimeLeft(70)).toBe("About 1 minute 30 seconds left");
    expect(formatTimeLeft(125)).toBe("About 2 minutes 30 seconds left");
    expect(formatTimeLeft(1250)).toBe("About 21 minutes left");
    expect(formatTimeLeft(4000)).toBe("About 1 hour 10 minutes left");
    expect(formatTimeLeft(Number.NaN)).toBe("");
  });
});
