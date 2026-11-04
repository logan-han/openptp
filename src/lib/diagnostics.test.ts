import { describe, expect, it } from "vitest";

import { cameraDetails } from "../test/fixtures";
import { diagnosticsText, storageLine } from "./diagnostics";

describe("diagnostics text", () => {
  it("describes the app, the camera and the log", () => {
    const text = diagnosticsText({
      appVersion: "0.1.0",
      os: "macOS 26.1",
      arch: "aarch64",
      logPath: "/Users/sam/Library/Logs/openptp.log",
      cacheDir: null,
      camera: cameraDetails(),
      recentLog: ["line one", "line two"],
    });
    expect(text).toContain("OpenPTP 0.1.0");
    expect(text).toContain("OS: macOS 26.1 (aarch64)");
    expect(text).toContain("Camera: RICOH GR IV (RICOH IMAGING COMPANY, LTD.)");
    expect(text).toContain("USB id: 25fb:2123, usb-1");
    expect(text).toContain("Firmware: 1.11");
    expect(text).toContain("Capabilities: delete yes, partial reads yes, thumbnails yes, upload no");
    expect(text).toContain("Operations: 0x100B");
    expect(text).toContain("  Internal memory (0x00000001): 40 GB free of 53 GB; internal, media");
    expect(text).toContain("Cache folder: none");
    expect(text.endsWith("  line one\n  line two")).toBe(true);
  });

  it("says when no camera is connected", () => {
    const text = diagnosticsText({ appVersion: "0.1.0", os: "Linux", arch: "x86_64", logPath: null, cacheDir: null, camera: null, recentLog: [] });
    expect(text).toContain("Camera: not connected");
  });

  it("flags hidden and read-only storages", () => {
    expect(
      storageLine({ id: 0x20001, label: "Software License", kind: "other", capacityBytes: 4_000_000, freeBytes: 0, readOnly: true, isMedia: false }),
    ).toBe("Software License (0x00020001): 0 bytes free of 4 MB; other, not media, read-only");
  });
});
