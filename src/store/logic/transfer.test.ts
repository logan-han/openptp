import { describe, expect, it } from "vitest";

import type { FileStatus, TransferOutcome } from "../../lib/types";
import { estimateSpeed, noteFrom, numberedName, progressTitle, summariseTransfer } from "./transfer";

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
    expect(progressTitle("move", 2, 12, "IMG_1234.DNG")).toBe("Moving 3 of 12 · IMG_1234.DNG");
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
      filename: `IMG_000${handle}.JPG`,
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
    const s = summariseTransfer({ ...base, moved: 3, cancelled: true }, dest, { fileCount: 12 });
    expect(s.title).toBe("Moved 3 files to ~/Pictures/OpenPTP");
    expect(s.details).toEqual(["Cancelled with 9 files not transferred"]);
    expect(s.tone).toBe("warning");
    expect(summariseTransfer({ ...base, cancelled: true }, dest, { fileCount: 2 }).title).toBe("Move cancelled");
  });
});

describe("notes from fileDone events", () => {
  const event = (filename: string, status: FileStatus, saved: string | null, message: string | null = null) => ({
    filename,
    status,
    path: saved === null ? null : `/Users/sam/Pictures/OpenPTP/2026-11-04/${saved}`,
    message,
  });
  const keptBoth = (saved: string) => `A different file with the same name and size is already there, so this one was saved as ${saved}.`;
  const notChecked = "The camera didn't report the file's size, so OpenPTP couldn't check that the copy is complete.";
  const notesOf = (...events: ReturnType<typeof event>[]) => events.map(noteFrom).filter((n) => n !== null);

  it("keeps numbered names and messages the outcome doesn't carry", () => {
    expect(noteFrom(event("IMG_0001.JPG", "copied", "IMG_0001.JPG"))).toBeNull();
    expect(noteFrom(event("IMG_0001.JPG", "copied", "IMG_0001-1.JPG", keptBoth("IMG_0001-1.JPG")))).toEqual({
      filename: "IMG_0001.JPG",
      renamedTo: "IMG_0001-1.JPG",
      message: keptBoth("IMG_0001-1.JPG"),
    });
    expect(noteFrom(event("MVI_0003.MOV", "copied", "MVI_0003.MOV", notChecked))).toEqual({
      filename: "MVI_0003.MOV",
      renamedTo: null,
      message: notChecked,
    });
    // A file kept on the camera has its message in the failures, but its new name counts.
    expect(noteFrom(event("IMG_0002.JPG", "copiedNotDeleted", "IMG_0002-1.JPG", "Kept on the camera."))).toEqual({
      filename: "IMG_0002.JPG",
      renamedTo: "IMG_0002-1.JPG",
      message: null,
    });
    expect(noteFrom(event("IMG_0003.JPG", "copiedNotDeleted", "IMG_0003.JPG", "It's protected."))).toBeNull();
    // A skipped file can be an earlier numbered copy; nothing new was saved.
    expect(noteFrom(event("IMG_0004.JPG", "skipped", "IMG_0004-1.JPG", "Already there."))).toBeNull();
    expect(noteFrom(event("IMG_0005.JPG", "failed", null, "The camera was disconnected."))).toBeNull();
  });

  it("recognises the backend's numbered names", () => {
    const at = (name: string) => `/out/${name}`;
    expect(numberedName("IMG_0001.JPG", at("IMG_0001-1.JPG"))).toBe("IMG_0001-1.JPG");
    expect(numberedName("IMG_0001.JPG", at("IMG_0001-12.JPG"))).toBe("IMG_0001-12.JPG");
    expect(numberedName("a.b.JPG", at("a.b-2.JPG"))).toBe("a.b-2.JPG");
    expect(numberedName("README", at("README-1"))).toBe("README-1");
    expect(numberedName(".profile", at(".profile-1"))).toBe(".profile-1");
    for (const saved of ["IMG_0001.JPG", "IMG_0001-0.JPG", "IMG_0001-01.JPG", "IMG_0001-.JPG", "IMG_0001-1.jpg", "IMG_0002-1.JPG", "IMG_0001-1"]) {
      expect(numberedName("IMG_0001.JPG", at(saved)), saved).toBeNull();
    }
    expect(numberedName("IMG_0001.JPG", null)).toBeNull();
  });

  it("says which files were saved under a numbered name, and why", () => {
    const notes = notesOf(
      event("IMG_0001.JPG", "copied", "IMG_0001-1.JPG", keptBoth("IMG_0001-1.JPG")),
      event("IMG_0002.JPG", "copied", "IMG_0002.JPG"),
      // A different size needs no note from the backend; the name says enough.
      event("IMG_0003.JPG", "copied", "IMG_0003-1.JPG"),
    );
    const s = summariseTransfer({ ...base, mode: "copy", copied: 3 }, dest, { notes, conflict: "skipIdentical" });
    expect(s.title).toBe("Copied 3 files to ~/Pictures/OpenPTP");
    expect(s.details).toEqual([
      "2 files had the same name as different ones already in the folder, so they were saved as IMG_0001-1.JPG and IMG_0003-1.JPG",
    ]);
    expect(s.tone).toBe("success");

    const one = summariseTransfer({ ...base, mode: "copy", copied: 1 }, dest, { notes: notes.slice(0, 1) });
    expect(one.details).toEqual(["1 file had the same name as a different one already in the folder, so it was saved as IMG_0001-1.JPG"]);
    // "Keep both" numbers a file whatever is in its way.
    const kept = summariseTransfer({ ...base, mode: "copy", copied: 3 }, dest, { notes, conflict: "rename" });
    expect(kept.details).toEqual(["2 files had the same name as others already in the folder, so they were saved as IMG_0001-1.JPG and IMG_0003-1.JPG"]);
    expect(notes).toHaveLength(2);
    const single = summariseTransfer({ ...base, mode: "copy", copied: 1 }, dest, { notes: notes.slice(1), conflict: "rename" });
    expect(single.details).toEqual(["1 file had the same name as another already in the folder, so it was saved as IMG_0003-1.JPG"]);
  });

  it("lists a few numbered names, then counts the rest", () => {
    const notes = notesOf(...[1, 2, 3, 4, 5].map((n) => event(`IMG_000${n}.JPG`, "copied", `IMG_000${n}-1.JPG`)));
    const s = summariseTransfer({ ...base, mode: "copy", copied: 5 }, dest, { notes });
    expect(s.details).toEqual([
      "5 files had the same name as different ones already in the folder, so they were saved as IMG_0001-1.JPG, IMG_0002-1.JPG, IMG_0003-1.JPG and 2 more",
    ]);
  });

  it("explains a move that kept a different photo's namesake on the camera", () => {
    const notes = notesOf(event("IMG_0001.JPG", "copiedNotDeleted", "IMG_0001-1.JPG", `${keptBoth("IMG_0001-1.JPG")} and kept on the camera.`));
    const failure = { handle: 1, filename: "IMG_0001.JPG", kind: "io" as const, message: "Kept on the camera.", detail: null };
    const s = summariseTransfer({ ...base, moved: 4, notDeleted: 1, failures: [failure] }, dest, { notes });
    expect(s.details).toEqual([
      "1 file had the same name as a different one already in the folder, so it was saved as IMG_0001-1.JPG",
      "1 file copied but not deleted from the camera",
    ]);
  });

  it("shows other notes on copies, one line per note", () => {
    const notes = notesOf(
      event("MVI_0003.MOV", "copied", "MVI_0003.MOV", notChecked),
      event("MVI_0004.MOV", "copied", "MVI_0004.MOV", notChecked),
      // A numbered file can carry a note of its own too.
      event("MVI_0005.MOV", "copied", "MVI_0005-1.MOV", notChecked),
      event("IMG_0001.JPG", "copied", "IMG_0001-1.JPG", keptBoth("IMG_0001-1.JPG")),
    );
    const s = summariseTransfer({ ...base, mode: "copy", copied: 4 }, dest, { notes });
    expect(s.details).toEqual([
      "2 files had the same name as different ones already in the folder, so they were saved as MVI_0005-1.MOV and IMG_0001-1.JPG",
      "MVI_0003.MOV, MVI_0004.MOV and MVI_0005.MOV: The camera didn't report the file's size, so OpenPTP couldn't check that the copy is complete",
    ]);
    expect(s.tone).toBe("success");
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
