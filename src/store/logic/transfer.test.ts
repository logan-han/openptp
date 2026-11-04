import { describe, expect, it } from "vitest";

import type { TransferOutcome } from "../../lib/types";
import { estimateSpeed, progressTitle, summariseTransfer } from "./transfer";

const base: TransferOutcome = {
  jobId: "j1",
  mode: "move",
  copied: 0,
  moved: 0,
  skipped: 0,
  notDeleted: 0,
  failed: 0,
  bytesTransferred: 0,
  cancelled: false,
  destinationDir: "/Users/sam/Pictures/OpenPTP",
  failures: [],
  removedHandles: [],
  savedPaths: [],
};

const dest = "~/Pictures/OpenPTP";

describe("progress title", () => {
  it("counts from one and names the file", () => {
    expect(progressTitle("move", 2, 12, "R0001234.DNG")).toBe("Moving 3 of 12 · R0001234.DNG");
    expect(progressTitle("copy", 0, 1, null)).toBe("Copying 1 of 1");
    expect(progressTitle("copy", 0, 0, null)).toBe("Copying…");
    expect(progressTitle("move", 40, 12, null)).toBe("Moving 12 of 12");
  });
});

describe("summaries", () => {
  it("reports a clean move", () => {
    expect(summariseTransfer({ ...base, moved: 12 }, dest)).toEqual({
      title: "Moved 12 files to ~/Pictures/OpenPTP",
      details: [],
      tone: "success",
    });
  });

  it("reports a copy with skips", () => {
    const s = summariseTransfer({ ...base, mode: "copy", copied: 10, skipped: 2 }, dest);
    expect(s.title).toBe("Copied 10 files to ~/Pictures/OpenPTP");
    expect(s.details).toEqual(["2 files were already in ~/Pictures/OpenPTP, so they were skipped"]);
    expect(s.tone).toBe("success");
  });

  it("warns about files the camera wouldn't delete and failures", () => {
    const s = summariseTransfer({ ...base, moved: 9, notDeleted: 1, failed: 2 }, dest);
    expect(s.title).toBe("Moved 9 files to ~/Pictures/OpenPTP");
    expect(s.details).toEqual(["1 file copied but not deleted from the camera", "2 files failed"]);
    expect(s.tone).toBe("warning");
  });

  it("says why copied files stayed on the camera when the kinds agree", () => {
    const kept = (kind: "writeProtected" | "unsupported" | "disconnected", handle: number) => ({
      handle,
      filename: `R000000${handle}.JPG`,
      kind,
      message: "Copied, but the camera didn't delete it.",
      detail: null,
    });
    const protectedOnes = summariseTransfer({ ...base, moved: 3, notDeleted: 2, failures: [kept("writeProtected", 1), kept("writeProtected", 2)] }, dest);
    expect(protectedOnes.details).toEqual(["2 files copied but not deleted from the camera, because they're protected"]);
    const cantDelete = summariseTransfer({ ...base, notDeleted: 1, failures: [kept("unsupported", 1)] }, dest);
    expect(cantDelete.details).toEqual(["1 file copied but not deleted from the camera, because the camera can't delete over USB"]);
    const mixed = summariseTransfer({ ...base, notDeleted: 2, failures: [kept("writeProtected", 1), kept("disconnected", 2)] }, dest);
    expect(mixed.details).toEqual(["2 files copied but not deleted from the camera"]);
  });

  it("says copied when nothing could be deleted", () => {
    const s = summariseTransfer({ ...base, notDeleted: 1 }, dest);
    expect(s.title).toBe("Copied 1 file to ~/Pictures/OpenPTP");
    expect(s.tone).toBe("warning");
  });

  it("explains when everything was already there", () => {
    const s = summariseTransfer({ ...base, mode: "copy", skipped: 3 }, dest);
    expect(s.title).toBe("Nothing new to copy");
    expect(s.details[0]).toBe("3 files were already in ~/Pictures/OpenPTP, so they were skipped");
  });

  it("reports total failure as an error", () => {
    const s = summariseTransfer({ ...base, mode: "copy", failed: 4 }, dest);
    expect(s.title).toBe("Couldn't copy the files");
    expect(s.tone).toBe("error");
  });

  it("counts what a cancel left behind", () => {
    const s = summariseTransfer({ ...base, moved: 3, cancelled: true }, dest, 12);
    expect(s.title).toBe("Moved 3 files to ~/Pictures/OpenPTP");
    expect(s.details).toEqual(["Cancelled with 9 files not transferred"]);
    expect(s.tone).toBe("warning");
    expect(summariseTransfer({ ...base, cancelled: true }, dest, 2).title).toBe("Move cancelled");
  });
});

describe("speed", () => {
  it("needs a quarter of a second of samples", () => {
    expect(estimateSpeed([])).toBe(0);
    expect(estimateSpeed([{ t: 0, bytes: 0 }, { t: 100, bytes: 1_000_000 }])).toBe(0);
  });

  it("averages over the window", () => {
    expect(
      estimateSpeed([
        { t: 0, bytes: 0 },
        { t: 500, bytes: 20_000_000 },
        { t: 1000, bytes: 40_000_000 },
      ]),
    ).toBe(40_000_000);
  });
});
