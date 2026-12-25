// Wording for transfer progress and results.

import { formatNumber, plural } from "../../lib/format";
import { baseName } from "../../lib/paths";
import type { ConflictPolicy, FileStatus, TransferMode, TransferOutcome } from "../../lib/types";

export type SummaryTone = "success" | "warning" | "error";

export interface TransferSummary {
  title: string;
  details: string[];
  tone: SummaryTone;
}

/** What a file's fileDone event said that the outcome's counts and failures don't. */
export interface TransferNote {
  filename: string;
  /** The numbered name the file was saved under ("IMG_0001-1.JPG"), or null. */
  renamedTo: string | null;
  /** The event's message, such as a note on a copy. */
  message: string | null;
}

/** What the summary needs to know beyond the outcome. */
export interface SummaryContext {
  /** The number of files the job started with, when known. */
  fileCount?: number | null;
  /** The conflict policy the job ran with. */
  conflict?: ConflictPolicy;
  notes?: readonly TransferNote[];
}

/**
 * The note worth keeping from a fileDone event, or null: a file saved under a numbered name,
 * or a message on a copied or moved file. Failed and copiedNotDeleted files have their
 * message in the outcome's failures, and the summary counts skipped ones.
 */
export function noteFrom(e: { filename: string; status: FileStatus; path: string | null; message: string | null }): TransferNote | null {
  if (e.status === "failed" || e.status === "skipped") return null;
  const renamedTo = numberedName(e.filename, e.path);
  const message = e.status === "copiedNotDeleted" ? null : e.message || null;
  if (renamedTo === null && message === null) return null;
  return { filename: e.filename, renamedTo, message };
}

/**
 * The name at the end of `path` when it is `filename` with a number added, the way the
 * backend names a file whose own name is taken ("IMG_0001-1.JPG" for IMG_0001.JPG); else null.
 */
export function numberedName(filename: string, path: string | null): string | null {
  if (!path) return null;
  const saved = baseName(path);
  const dot = filename.lastIndexOf(".");
  const hasExtension = dot > 0 && dot < filename.length - 1;
  const stem = hasExtension ? filename.slice(0, dot) : filename;
  const extension = hasExtension ? filename.slice(dot) : "";
  if (!saved.startsWith(`${stem}-`) || !saved.endsWith(extension)) return null;
  const n = saved.slice(stem.length + 1, saved.length - extension.length);
  return /^[1-9]\d*$/.test(n) ? saved : null;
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

/** Headline and detail lines for a finished job. `destination` is already shortened for display. */
export function summariseTransfer(outcome: TransferOutcome, destination: string, context: SummaryContext = {}): TransferSummary {
  const { fileCount = null, conflict = "skipIdentical", notes = [] } = context;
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
  const renamed = notes.flatMap((n) => (n.renamedTo === null ? [] : [n.renamedTo]));
  if (renamed.length > 0) details.push(renamedLine(renamed, conflict));
  details.push(...noteLines(notes));
  if (outcome.mode === "move" && outcome.notDeleted > 0) {
    details.push(
      `${plural(outcome.notDeleted, "file")} copied but not deleted from the camera${keptBecause(outcome)}`,
    );
  }
  if (outcome.failed > 0) details.push(`${plural(outcome.failed, "file")} failed${failedBecause(outcome)}`);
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
 * "2 files had the same name as different ones already in the folder, so they were saved as
 * IMG_0001-1.JPG and IMG_0002-1.JPG". "Skip it if it's the same file" and "Replace it" only
 * number a file when what is in its way is different; "Keep both" numbers it whatever is there.
 */
function renamedLine(names: readonly string[], conflict: ConflictPolicy): string {
  const one = names.length === 1;
  const others = conflict === "rename" ? (one ? "another" : "others") : one ? "a different one" : "different ones";
  return `${plural(names.length, "file")} had the same name as ${others} already in the folder, so ${one ? "it was" : "they were"} saved as ${listNames(names)}`;
}

/**
 * One line per message the copied and moved files carried, naming the files that share it:
 * "MVI_0003.MOV: The camera didn't report the file's size, …". A numbered file's message that
 * names its new name only says what the renamed line says.
 */
function noteLines(notes: readonly TransferNote[]): string[] {
  const byMessage = new Map<string, string[]>();
  for (const { filename, renamedTo, message } of notes) {
    if (!message || (renamedTo !== null && message.includes(renamedTo))) continue;
    byMessage.set(message, [...(byMessage.get(message) ?? []), filename]);
  }
  return [...byMessage].map(([message, names]) => `${listNames(names)}: ${message.replace(/\.$/, "")}`);
}

/** "A", "A and B", "A, B and C", "A, B, C and 2 more". */
function listNames(names: readonly string[], shown = 3): string {
  if (names.length <= 1) return names[0] ?? "";
  if (names.length <= shown) return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
  return `${names.slice(0, shown).join(", ")} and ${formatNumber(names.length - shown)} more`;
}

/** Why files failed, when it was the same for all of them and the summary can say it in a few words. */
function failedBecause(outcome: TransferOutcome): string {
  return outcome.failures.filter((f) => f.kind === "diskFull").length === outcome.failed ? ", because the disk is full" : "";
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
