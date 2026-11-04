import { describe, expect, it } from "vitest";

import {
  asApiError,
  cameraName,
  extensionOf,
  fileTypeLabel,
  focalCropTip,
  formatAperture,
  formatBytes,
  formatCaptureDate,
  formatCount,
  formatDimensions,
  formatExposureBias,
  formatFocalLength,
  formatIso,
  formatMegapixels,
  formatPosition,
  formatShutter,
  listNames,
  parseCameraDate,
} from "./format";

/** Intl may use narrow no-break spaces before "pm"; compare with plain spaces. */
const plain = (s: string | null) => s?.replace(/[  ]/g, " ") ?? null;

describe("dates", () => {
  it("parses camera dates without touching time zones", () => {
    expect(parseCameraDate("2026-11-04T15:42:10")).toEqual({
      year: 2026,
      month: 11,
      day: 4,
      hour: 15,
      minute: 42,
      second: 10,
      offset: null,
    });
    expect(parseCameraDate("2026-11-04T15:42:10+10:00")?.offset).toBe("+10:00");
    expect(parseCameraDate("2026-11-04T15:42:10+1030")?.offset).toBe("+10:30");
    expect(parseCameraDate("2026-11-04 15:42")?.second).toBe(0);
    expect(parseCameraDate("2026-11-04T15:42:10.25Z")?.offset).toBe("Z");
  });

  it("rejects missing and malformed dates", () => {
    expect(parseCameraDate(null)).toBeNull();
    expect(parseCameraDate("")).toBeNull();
    expect(parseCameraDate("0000:00:00 00:00:00")).toBeNull();
    expect(parseCameraDate("2026-13-01T00:00:00")).toBeNull();
    expect(parseCameraDate("2026-11-04T25:00:00")).toBeNull();
    expect(parseCameraDate("yesterday")).toBeNull();
  });

  it("formats the wall time the camera recorded, Australian style", () => {
    expect(plain(formatCaptureDate("2026-11-04T15:42:10"))).toBe("4 Nov 2026, 3:42 pm");
    expect(plain(formatCaptureDate("2026-11-04T09:05:00+10:00"))).toBe("4 Nov 2026, 9:05 am");
    expect(plain(formatCaptureDate("2026-11-04T15:42:10", "long"))).toBe("Wed 4 Nov 2026, 3:42:10 pm");
    expect(plain(formatCaptureDate("2026-11-04T15:42:10+11:00", "long"))).toBe("Wed 4 Nov 2026, 3:42:10 pm (UTC+11:00)");
    expect(plain(formatCaptureDate("2026-11-04T15:42:10Z", "long"))).toBe("Wed 4 Nov 2026, 3:42:10 pm (UTC)");
    expect(formatCaptureDate(null)).toBeNull();
  });
});

describe("numbers and sizes", () => {
  it("formats counts and positions", () => {
    expect(formatCount(1910)).toBe("1,910");
    expect(formatPosition(11, 340)).toBe("12 of 340");
    expect(formatPosition(0, 1910)).toBe("1 of 1,910");
  });

  it("formats bytes in decimal units", () => {
    expect(formatBytes(940)).toBe("940 B");
    expect(formatBytes(12_345)).toBe("12.3 KB");
    expect(formatBytes(12_300_000)).toBe("12.3 MB");
    expect(formatBytes(128_400_000)).toBe("128 MB");
    expect(formatBytes(999_999)).toBe("1.0 MB");
    expect(formatBytes(1_900_000_000)).toBe("1.9 GB");
    expect(formatBytes(-1)).toBe("");
  });

  it("formats dimensions and megapixels", () => {
    expect(formatDimensions(4512, 3008)).toBe("4,512 x 3,008 px");
    expect(formatMegapixels(6192, 4128)).toBe("25.6 MP");
  });
});

describe("exposure", () => {
  it("formats aperture and focal length without needless decimals", () => {
    expect(formatAperture(2.8)).toBe("f/2.8");
    expect(formatAperture(4)).toBe("f/4");
    expect(formatAperture(11.0)).toBe("f/11");
    expect(formatAperture(5.599999)).toBe("f/5.6");
    expect(formatFocalLength(18.3)).toBe("18.3 mm");
    expect(formatFocalLength(28)).toBe("28 mm");
  });

  it("explains focal-length crops, with the article the number is said with", () => {
    expect(focalCropTip(50, 28)).toBe("Frame as a 50 mm lens would (from 28 mm)");
    expect(focalCropTip(85, 28)).toBe("Frame as an 85 mm lens would (from 28 mm)");
    expect(focalCropTip(135, 42.5)).toBe("Frame as a 135 mm lens would (from 42.5 mm)");
    expect(focalCropTip(18, 12)).toBe("Frame as an 18 mm lens would (from 12 mm)");
    expect(focalCropTip(11, 8)).toBe("Frame as an 11 mm lens would (from 8 mm)");
    expect(focalCropTip(180, 50)).toBe("Frame as a 180 mm lens would (from 50 mm)");
    expect(focalCropTip(800, 400)).toBe("Frame as an 800 mm lens would (from 400 mm)");
  });

  it("shows shutter speeds in seconds", () => {
    expect(formatShutter("1/250")).toBe("1/250 s");
    expect(formatShutter('2.5"')).toBe("2.5 s");
    expect(formatShutter("30″")).toBe("30 s");
    expect(formatShutter("0.5")).toBe("0.5 s");
    expect(formatShutter("Bulb")).toBe("Bulb");
  });

  it("formats ISO and exposure compensation", () => {
    expect(formatIso(3200)).toBe("ISO 3200");
    expect(formatExposureBias(0)).toBe("0 EV");
    expect(formatExposureBias(0.02)).toBe("0 EV");
    expect(formatExposureBias(0.6666)).toBe("+0.7 EV");
    expect(formatExposureBias(-1.3333)).toBe("−1.3 EV");
  });

  it("names the camera once", () => {
    expect(cameraName("Example Imaging", "Example Camera X1")).toBe("Example Camera X1");
    expect(cameraName("EXAMPLE IMAGING CO., LTD.", "EXAMPLE X1")).toBe("EXAMPLE X1");
    expect(cameraName("Example Imaging", "X1")).toBe("Example Imaging X1");
    expect(cameraName(null, "Camera X1")).toBe("Camera X1");
    expect(cameraName("Example Imaging", null)).toBe("Example Imaging");
    expect(cameraName(null, null)).toBeNull();
  });
});

describe("files", () => {
  it("reads extensions", () => {
    expect(extensionOf("IMG_1234.JPG")).toBe("JPG");
    expect(extensionOf("archive.tar.gz")).toBe("GZ");
    expect(extensionOf("README")).toBe("");
    expect(extensionOf(".hidden")).toBe("");
  });

  it("labels file types", () => {
    expect(fileTypeLabel({ format: "jpeg", filename: "IMG_1234.JPG" })).toBe("JPEG");
    expect(fileTypeLabel({ format: "dng", filename: "IMG_1234.DNG" })).toBe("DNG");
    expect(fileTypeLabel({ format: "raw", filename: "IMGP0001.PEF" })).toBe("PEF");
    expect(fileTypeLabel({ format: "video", filename: "IMG_1235.MOV" })).toBe("MOV");
    expect(fileTypeLabel({ format: "video", filename: "clip" })).toBe("Video");
    expect(fileTypeLabel({ format: "other", filename: "notes" })).toBe("File");
  });

  it("lists names in a sentence", () => {
    expect(listNames([])).toBe("");
    expect(listNames(["A.JPG"])).toBe("A.JPG");
    expect(listNames(["A.JPG", "A.DNG"])).toBe("A.JPG and A.DNG");
    expect(listNames(["A", "B", "C"])).toBe("A, B and C");
  });
});

describe("asApiError", () => {
  it("keeps an ApiError", () => {
    expect(asApiError({ kind: "busy", message: "The camera is busy.", detail: "PTP 0x2019" }, "Fallback.")).toEqual({
      kind: "busy",
      message: "The camera is busy.",
      detail: "PTP 0x2019",
    });
  });

  it("uses the fallback sentence for anything else", () => {
    expect(asApiError(new Error(""), "Couldn't save the crop.")).toEqual({
      kind: "internal",
      message: "Couldn't save the crop.",
      detail: null,
    });
    expect(asApiError("boom", "Couldn't save the crop.")).toEqual({
      kind: "internal",
      message: "Couldn't save the crop.",
      detail: "boom",
    });
    expect(asApiError(undefined, "Fallback.").detail).toBeNull();
  });
});
