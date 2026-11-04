import { AlertCircle, CircleArrowUp, Loader2 } from "lucide-react";

import { actions, isUpdating, updateBlocker, useApp } from "../../store";
import { TechnicalDetails } from "../common/controls";
import { UpdateNotes, UpdateProgress, blockerHint, updateHint, updateTitle } from "../common/updates";

/**
 * Over the app, with the toasts: the newer version the daily check found ("Update" or "Later"),
 * then its download, install and restart. It stays until the user answers it.
 */
export function UpdatePrompt() {
  const update = useApp((s) => s.update);
  const blocker = useApp(updateBlocker);
  if (!update.prompt || !update.available) return null;

  const working = isUpdating(update);
  const problem = update.install === "failed" || update.install === "installed";
  const hint = updateHint(update);
  const Icon = working ? Loader2 : problem ? AlertCircle : CircleArrowUp;
  return (
    <div
      className={`toast update-prompt${problem ? " tone-error" : ""}`}
      role={problem ? "alert" : "status"}
      aria-label="Update"
      data-testid="update-prompt"
    >
      <Icon size={16} className={`toast-icon${working ? " spinner" : ""}`} aria-hidden />
      <div className="update-prompt-body">
        <span className="toast-message" data-testid="update-title">
          {updateTitle(update)}
        </span>
        {hint ? <span className="toast-description">{hint}</span> : null}
        {update.install === "idle" ? <UpdateNotes notes={update.available.notes} /> : null}
        {update.install === "downloading" || update.install === "installing" ? <UpdateProgress update={update} /> : null}
        {problem && update.installError?.detail ? <TechnicalDetails detail={update.installError.detail} /> : null}
        {!working && blocker ? <span className="toast-description">{blockerHint(blocker, update)}</span> : null}
        {working ? null : (
          <div className="update-actions">
            <button type="button" className="btn btn-ghost" onClick={actions.dismissUpdate}>
              Later
            </button>
            {update.install === "installed" ? (
              <button type="button" className="btn btn-primary" disabled={blocker !== null} onClick={() => void actions.restartForUpdate()}>
                Restart
              </button>
            ) : (
              <button type="button" className="btn btn-primary" disabled={blocker !== null} onClick={() => void actions.installUpdate()}>
                {update.install === "failed" ? "Try again" : "Update"}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
