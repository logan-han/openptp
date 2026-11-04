import { formatBytes } from "../../lib/format";
import { availableTitle, downloadFraction, plainNotes } from "../../store/logic/updates";
import type { UpdateState } from "../../store/types";

/** Why Update (or Restart, once the update is installed) waits. */
export function blockerHint(blocker: "transfer" | "delete", update: UpdateState): string {
  return `You can ${update.install === "installed" ? "restart" : "update"} once the ${blocker} has finished.`;
}

/** The headline for the update while it is offered, downloading, installing or restarting. */
export function updateTitle(update: UpdateState): string {
  const version = update.available?.version ?? "";
  switch (update.install) {
    case "downloading":
      return `Downloading OpenPTP ${version}…`;
    case "installing":
      return `Installing OpenPTP ${version}…`;
    case "restarting":
      return "Restarting OpenPTP…";
    case "installed":
      return `OpenPTP ${version} is installed`;
    case "failed":
      return update.installError?.message ?? "Couldn't install the update.";
    case "idle":
      return update.available ? availableTitle(update.available) : "";
  }
}

/** A line under the headline, or null. */
export function updateHint(update: UpdateState): string | null {
  if (update.install === "installing" && (update.info?.package === "deb" || update.info?.package === "rpm")) {
    return "Your system asks for your password to install it.";
  }
  if (update.install === "installed") return "Restart OpenPTP to start using it.";
  return null;
}

/** The download's progress bar and how much has arrived. */
export function UpdateProgress({ update }: { update: UpdateState }) {
  const fraction = downloadFraction(update.downloaded, update.total);
  const done = update.install !== "downloading" ? 1 : (fraction ?? 0);
  return (
    <div className="update-progress">
      <div
        className="progress"
        role="progressbar"
        aria-label="Update download"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={fraction === null && update.install === "downloading" ? undefined : Math.round(done * 100)}
      >
        <div className="progress-fill" style={{ transform: `scaleX(${done})` }} />
      </div>
      {update.install === "downloading" ? (
        <span className="update-meta tabular">
          {update.total !== null
            ? `${formatBytes(update.downloaded)} of ${formatBytes(update.total)}`
            : `${formatBytes(update.downloaded)} so far`}
        </span>
      ) : null}
    </div>
  );
}

/** The release notes as plain text. */
export function UpdateNotes({ notes }: { notes: string | null }) {
  const text = plainNotes(notes);
  if (!text) return null;
  return (
    <div className="update-notes selectable" tabIndex={0} aria-label="What's new" data-testid="update-notes">
      {text}
    </div>
  );
}
