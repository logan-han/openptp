import { describe, expect, it } from "vitest";

import { cameraDetails } from "../test/fixtures";
import { diagnosticsText, hideSerial, storageLine } from "./diagnostics";
import type { Diagnostics } from "./types";

const EMPTY: Diagnostics = { appVersion: "0.1.0", os: "Linux", arch: "x86_64", logPath: null, cacheDir: null, camera: null, recentLog: [] };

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
    expect(text).toContain("Camera: Example Camera X1 (Example Imaging)");
    expect(text).toContain("USB id: 1209:0001, usb-1");
    expect(text).toContain("Firmware: 1.11");
    expect(text).toContain("Capabilities: delete yes, partial reads yes, thumbnails yes, upload no");
    expect(text).toContain("Operations: 0x100B");
    expect(text).toContain("  Internal memory (0x00000001): 40 GB free of 53 GB; internal, media");
    expect(text).toContain("Cache folder: none");
    expect(text.endsWith("  line one\n  line two")).toBe(true);
  });

  it("never holds the camera's serial number, in the log lines either", () => {
    const camera = cameraDetails();
    const serial = "AB 12-3456";
    const text = diagnosticsText({
      appVersion: "0.1.0",
      os: "Linux",
      arch: "x86_64",
      logPath: "/home/sam/.local/share/openptp/logs/openptp.log",
      cacheDir: "/home/sam/.cache/openptp",
      camera: { ...camera, summary: { ...camera.summary, serial } },
      recentLog: [
        "WARN couldn't read a cache entry path=/home/sam/.cache/openptp/media/1209-0001-AB_12-3456~0a1b/00010001/1-2.thumb.jpg",
        "INFO unmounted mtp://Example_Camera_AB 12-3456/",
      ],
    });
    expect(text).toContain("Serial: reported (hidden here)");
    expect(text).not.toContain(serial);
    expect(text).not.toContain("AB_12-3456");
    expect(text).toContain("media/1209-0001-<serial>~0a1b/00010001");
    const without = diagnosticsText({ ...EMPTY, camera: { ...camera, summary: { ...camera.summary, serial: null } } });
    expect(without).toContain("Serial: none");
  });

  it("leaves text alone when the serial is missing or too short to tell apart", () => {
    expect(hideSerial("handle 1 of 100", null)).toBe("handle 1 of 100");
    expect(hideSerial("handle 1 of 100", "1")).toBe("handle 1 of 100");
  });

  it("says when no camera is connected", () => {
    expect(diagnosticsText(EMPTY)).toContain("Camera: not connected");
  });

  it("flags hidden and read-only storages", () => {
    expect(
      storageLine({ id: 0x20001, label: "Software License", kind: "other", capacityBytes: 4_000_000, freeBytes: 0, readOnly: true, isMedia: false }),
    ).toBe("Software License (0x00020001): 0 bytes free of 4 MB; other, not media, read-only");
  });
});
