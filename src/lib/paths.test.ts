import { describe, expect, it } from "vitest";

import { baseName, dirName, exampleDestination, joinPath, layoutSubfolder, shortenPath } from "./paths";

describe("shortenPath", () => {
  it("replaces macOS and Linux home folders with ~", () => {
    expect(shortenPath("/Users/sam/Pictures/OpenPTP")).toBe("~/Pictures/OpenPTP");
    expect(shortenPath("/home/sam/Pictures/OpenPTP/")).toBe("~/Pictures/OpenPTP");
    expect(shortenPath("/var/home/sam/Pictures")).toBe("~/Pictures");
    expect(shortenPath("/root/photos")).toBe("~/photos");
    expect(shortenPath("/Users/sam")).toBe("~");
  });

  it("leaves other paths alone", () => {
    expect(shortenPath("/Volumes/Photos/OpenPTP")).toBe("/Volumes/Photos/OpenPTP");
    expect(shortenPath("/Users")).toBe("/Users");
    expect(shortenPath("/home")).toBe("/home");
    expect(shortenPath("/")).toBe("/");
    expect(shortenPath("")).toBe("");
  });
});

describe("path pieces", () => {
  it("joins without doubled separators", () => {
    expect(joinPath("/Users/sam/Pictures/OpenPTP", "", "R0001234.JPG")).toBe("/Users/sam/Pictures/OpenPTP/R0001234.JPG");
    expect(joinPath("/a/", "/b", "c")).toBe("/a/b/c");
    expect(joinPath("/", "x")).toBe("/x");
    expect(joinPath()).toBe("");
  });

  it("splits names and folders", () => {
    expect(baseName("/a/b/R0001234.JPG")).toBe("R0001234.JPG");
    expect(baseName("R0001234.JPG")).toBe("R0001234.JPG");
    expect(dirName("/a/b/R0001234.JPG")).toBe("/a/b");
    expect(dirName("/R0001234.JPG")).toBe("/");
    expect(dirName("R0001234.JPG")).toBe("");
  });
});

describe("folder layouts", () => {
  it("matches the Rust naming rules", () => {
    expect(layoutSubfolder("flat", "2026-11-04", "DCIM/102RICOH")).toBe("");
    expect(layoutSubfolder("byDate", "2026-11-04", "DCIM/102RICOH")).toBe("2026-11-04");
    expect(layoutSubfolder("byYearThenDate", "2026-11-04", "DCIM/102RICOH")).toBe("2026/2026-11-04");
    expect(layoutSubfolder("cameraFolders", "2026-11-04", "DCIM/102RICOH")).toBe("102RICOH");
  });

  it("builds example paths for settings", () => {
    expect(exampleDestination("/Users/sam/Pictures/OpenPTP", "byDate", "2026-11-04")).toBe(
      "~/Pictures/OpenPTP/2026-11-04/R0001234.JPG",
    );
    expect(exampleDestination("/Users/sam/Pictures/OpenPTP", "flat", "2026-11-04")).toBe("~/Pictures/OpenPTP/R0001234.JPG");
    expect(exampleDestination("/mnt/photos", "cameraFolders", "2026-11-04")).toBe("/mnt/photos/100RICOH/R0001234.JPG");
  });
});
