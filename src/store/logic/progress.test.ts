import { describe, expect, it } from "vitest";

import { NO_PROGRESS, readFraction, readingText, summariseProgress } from "./progress";

describe("catalogue progress", () => {
  it("adds up the storages being read", () => {
    expect(
      summariseProgress([
        { scanned: 1354, total: 1356, currentFolder: null },
        { scanned: 40, total: 120, currentFolder: "DCIM/101MEDIA" },
      ]),
    ).toEqual({ scanned: 1394, total: 1476, currentFolder: "DCIM/101MEDIA" });
  });

  it("knows no total until every storage has one, and never counts past it", () => {
    expect(
      summariseProgress([
        { scanned: 10, total: 100, currentFolder: null },
        { scanned: 3, total: null, currentFolder: null },
      ]).total,
    ).toBeNull();
    expect(summariseProgress([{ scanned: 130, total: 120, currentFolder: null }]).scanned).toBe(120);
    expect(summariseProgress([])).toEqual(NO_PROGRESS);
  });

  it("reads as how far it has got", () => {
    expect(readingText({ scanned: 400, total: 1354, currentFolder: null })).toBe("Reading camera… 400 of 1,354");
    expect(readingText({ scanned: 1, total: null, currentFolder: null })).toBe("Reading camera… 1 item");
    expect(readingText({ scanned: 1204, total: null, currentFolder: null })).toBe("Reading camera… 1,204 items");
    expect(readingText(NO_PROGRESS)).toBe("Reading camera…");
    expect(readingText(null)).toBe("Reading camera…");
  });

  it("gives the fraction read only once the total is known", () => {
    expect(readFraction({ scanned: 677, total: 1354, currentFolder: null })).toBe(0.5);
    expect(readFraction({ scanned: 3, total: null, currentFolder: null })).toBeNull();
    expect(readFraction({ scanned: 0, total: 0, currentFolder: null })).toBeNull();
    expect(readFraction(null)).toBeNull();
  });
});
