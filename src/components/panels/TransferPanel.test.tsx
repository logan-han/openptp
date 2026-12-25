import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { actions, appStore } from "../../store";
import type { TransferState } from "../../store/types";
import { TransferPanel } from "./TransferPanel";

const initial = appStore.getState();

function finished(overrides: Partial<TransferState> = {}): TransferState {
  return {
    token: 1,
    jobId: "job-1",
    mode: "copy",
    status: "finished",
    itemIds: ["1:1", "1:2", "1:3"],
    itemCount: 3,
    fileCount: 3,
    bytesTotal: 30_000_000,
    bytesDone: 30_000_000,
    fileIndex: 2,
    currentFile: null,
    startedAt: 0,
    samples: [],
    done: { copied: 3, moved: 0, skipped: 0, copiedNotDeleted: 0, failed: 0 },
    conflict: "skipIdentical",
    notes: [],
    onComputer: [],
    cancelRequested: false,
    outcome: {
      jobId: "job-1",
      mode: "copy",
      copied: 3,
      moved: 0,
      skipped: 0,
      notDeleted: 0,
      failed: 0,
      bytesTransferred: 30_000_000,
      cancelled: false,
      destinationDir: "/Users/sam/Pictures/OpenPTP",
      failures: [],
      removedHandles: [],
      savedPaths: [],
    },
    error: null,
    ...overrides,
  };
}

beforeEach(() => appStore.setState(initial, true));
afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
});

describe("TransferPanel", () => {
  it("says which files got a numbered name and shows the notes on copies", () => {
    appStore.setState({
      transfer: finished({
        notes: [
          {
            filename: "IMG_0001.JPG",
            renamedTo: "IMG_0001-1.JPG",
            message: "A different file with the same name and size is already there, so this one was saved as IMG_0001-1.JPG.",
          },
          {
            filename: "MVI_0003.MOV",
            renamedTo: null,
            message: "The camera didn't report the file's size, so OpenPTP couldn't check that the copy is complete.",
          },
        ],
      }),
    });
    render(<TransferPanel />);
    const panel = screen.getByTestId("transfer-panel");
    expect(screen.getByTestId("transfer-summary").textContent).toBe("Copied 3 files to ~/Pictures/OpenPTP");
    expect(within(panel).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "1 file had the same name as a different one already in the folder, so it was saved as IMG_0001-1.JPG",
      "MVI_0003.MOV: The camera didn't report the file's size, so OpenPTP couldn't check that the copy is complete",
    ]);
  });

  it("offers to start anyway when the disk doesn't seem to have room", () => {
    const anyway = vi.spyOn(actions, "transferAnyway").mockResolvedValue();
    const held = { status: "failed" as const, outcome: null };
    appStore.setState({
      transfer: finished({ ...held, mode: "move", error: { kind: "diskFull", message: "There isn't enough room on the disk.", detail: null } }),
    });
    const { rerender } = render(<TransferPanel />);
    expect(screen.getByRole("alert").textContent).toContain("There isn't enough room on the disk.");
    const button = screen.getByTestId("transfer-anyway");
    expect(button.textContent).toBe("Move anyway");
    button.click();
    expect(anyway).toHaveBeenCalledOnce();
    // Nothing else that stops a transfer from starting can be waved through.
    appStore.setState({ transfer: finished({ ...held, error: { kind: "io", message: "The destination disk is read-only.", detail: null } }) });
    rerender(<TransferPanel />);
    expect(screen.queryByTestId("transfer-anyway")).toBeNull();
    anyway.mockRestore();
  });

  it("words numbered names by the policy the job ran with", () => {
    appStore.setState({
      transfer: finished({ conflict: "rename", notes: [{ filename: "IMG_0001.JPG", renamedTo: "IMG_0001-1.JPG", message: null }] }),
    });
    render(<TransferPanel />);
    expect(within(screen.getByTestId("transfer-panel")).getByRole("listitem").textContent).toBe(
      "1 file had the same name as another already in the folder, so it was saved as IMG_0001-1.JPG",
    );
  });
});
