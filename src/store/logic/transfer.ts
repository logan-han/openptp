// Wording for transfer progress and results.

import { plural } from "../../lib/format";
import type { TransferMode, TransferOutcome } from "../../lib/types";

export type SummaryTone = "success" | "warning" | "error";

export interface TransferSummary {
  title: string;
  details: string[];
  tone: SummaryTone;
}

export function verbFor(mode: TransferMode): { present: string; past: string } {
  return mode === "move" ? { present: "Moving", past: "Moved" } : { present: "Copying", past: "Copied" };
}

/** "Moving 3 of 12 · IMG_1234.DNG" (fileIndex is 0-based). */
export function progressTitle(mode: TransferMode, fileIndex: number, fileCount: number, currentFile: string | null): string {
  const { present } = verbFor(mode);
  if (fileCount <= 0) return `${present}…`;
  const n = Math.min(fileCount, Math.max(1, fileIndex + 1));
  const head = `${present} ${n} of ${fileCount}`;
  return currentFile ? `${head} · ${currentFile}` : head;
}

/**
 * Headline and detail lines for a finished job. `destination` is already shortened for
 * display; `fileCount` is the number of files the job started with, when known.
 */
export function summariseTransfer(
  outcome: TransferOutcome,
  destination: string,
  fileCount: number | null = null,
): TransferSummary {
  const { past } = verbFor(outcome.mode);
  const done = outcome.mode === "move" ? outcome.moved : outcome.copied;
  // A Move can also report plain copies (the camera refused the delete) as notDeleted.
  const landed = done + (outcome.mode === "move" ? outcome.notDeleted : 0);
  const details: string[] = [];

  let title: string;
  if (done > 0) {
    title = `${past} ${plural(done, "file")} to ${destination}`;
  } else if (landed > 0) {
    title = `Copied ${plural(landed, "file")} to ${destination}`;
  } else if (outcome.skipped > 0 && outcome.failed === 0) {
    title = outcome.mode === "move" ? "Nothing was moved" : "Nothing new to copy";
  } else if (outcome.cancelled) {
    title = outcome.mode === "move" ? "Move cancelled" : "Copy cancelled";
  } else if (outcome.failed > 0) {
    title = outcome.mode === "move" ? "Couldn't move the files" : "Couldn't copy the files";
  } else {
    title = "Nothing to transfer";
  }

  if (outcome.skipped > 0) {
    details.push(
      `${plural(outcome.skipped, "file")} ${outcome.skipped === 1 ? "was" : "were"} already in ${destination}, so ${outcome.skipped === 1 ? "it was" : "they were"} skipped`,
    );
  }
  if (outcome.mode === "move" && outcome.notDeleted > 0) {
    details.push(
      `${plural(outcome.notDeleted, "file")} copied but not deleted from the camera${keptBecause(outcome)}`,
    );
  }
  if (outcome.failed > 0) details.push(`${plural(outcome.failed, "file")} failed`);
  if (outcome.cancelled) {
    const handled = done + outcome.skipped + outcome.failed + (outcome.mode === "move" ? outcome.notDeleted : 0);
    const left = fileCount !== null ? Math.max(0, fileCount - handled) : 0;
    details.push(left > 0 ? `Cancelled with ${plural(left, "file")} not transferred` : "Cancelled");
  }

  let tone: SummaryTone = "success";
  if (outcome.failed > 0 || outcome.notDeleted > 0 || outcome.cancelled) {
    tone = done + landed + outcome.skipped > 0 || outcome.cancelled ? "warning" : "error";
  }
  return { title, details, tone };
}

/**
 * Why the files a move copied stayed on the camera, when their failures share a reason.
 * `failures` lists failed files too, so this only speaks when none failed.
 */
function keptBecause(outcome: TransferOutcome): string {
  const kept = outcome.failures;
  if (outcome.failed > 0 || kept.length === 0) return "";
  if (kept.every((f) => f.kind === "writeProtected")) {
    return outcome.notDeleted === 1 ? ", because it's protected" : ", because they're protected";
  }
  if (kept.every((f) => f.kind === "unsupported")) return ", because the camera can't delete over USB";
  return "";
}

/** Bytes per second from recent (time ms, bytes) samples; 0 until there is enough data. */
export function estimateSpeed(samples: readonly { t: number; bytes: number }[]): number {
  if (samples.length < 2) return 0;
  const first = samples[0];
  const last = samples[samples.length - 1];
  const dt = (last.t - first.t) / 1000;
  if (dt < 0.25) return 0;
  return Math.max(0, (last.bytes - first.bytes) / dt);
}
