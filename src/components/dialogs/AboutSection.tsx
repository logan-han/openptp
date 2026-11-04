import { CheckCircle2, Loader2, RefreshCw } from "lucide-react";

import { actions, isUpdating, updateBlocker, useApp } from "../../store";
import { updatesOffText } from "../../store/logic/updates";
import type { UpdateState } from "../../store/types";
import { TechnicalDetails } from "../common/controls";
import { UpdateNotes, UpdateProgress, blockerHint, updateHint, updateTitle } from "../common/updates";

/** The last section of Settings: the version, and checking for and installing updates. */
export function AboutSection() {
  const update = useApp((s) => s.update);
  const info = update.info;
  return (
    <section className="settings-section" data-testid="about-section">
      <h3 className="settings-section-title">About</h3>
      <div className="settings-row">
        <span className="settings-label">Version</span>
        <div className="settings-control">
          <span className="settings-option selectable" data-testid="about-version">
            {info ? `OpenPTP ${info.version}` : "OpenPTP"}
          </span>
        </div>
      </div>
      {info ? (
        <div className="settings-row">
          <span className="settings-label">Updates</span>
          <div className="settings-control" data-testid="update-status">
            {info.updatesOff ? <p className="settings-hint">{updatesOffText(info.updatesOff)}</p> : <Updates update={update} />}
          </div>
        </div>
      ) : null}
    </section>
  );
}

function Updates({ update }: { update: UpdateState }) {
  const blocker = useApp(updateBlocker);
  const working = isUpdating(update);
  const checking = update.check === "checking";
  const installed = update.install === "installed";
  const available = update.available;
  const hint = updateHint(update);
  return (
    <>
      {available ? (
        <div className="update-offer">
          <span className="settings-option" data-testid="update-title">
            {working ? <Loader2 size={14} className="spinner" aria-hidden /> : null}
            {updateTitle(update)}
          </span>
          {hint ? <span className="settings-hint">{hint}</span> : null}
          {update.install === "idle" ? <UpdateNotes notes={available.notes} /> : null}
          {update.install === "downloading" || update.install === "installing" ? <UpdateProgress update={update} /> : null}
          {(update.install === "failed" || installed) && update.installError?.detail ? (
            <TechnicalDetails detail={update.installError.detail} />
          ) : null}
        </div>
      ) : (
        <CheckStatus update={update} />
      )}
      {working ? null : (
        <div className="settings-inline">
          {available && installed ? (
            <button type="button" className="btn btn-primary" disabled={blocker !== null} onClick={() => void actions.restartForUpdate()}>
              Restart
            </button>
          ) : available ? (
            <button type="button" className="btn btn-primary" disabled={blocker !== null || checking} onClick={() => void actions.installUpdate()}>
              {update.install === "failed" ? "Try again" : "Update"}
            </button>
          ) : null}
          {installed ? null : (
            <button type="button" className="btn" disabled={checking} onClick={() => void actions.checkForUpdates(true)}>
              {checking ? <Loader2 size={14} className="spinner" aria-hidden /> : <RefreshCw size={14} aria-hidden />}
              {checking ? "Checking…" : "Check for updates"}
            </button>
          )}
        </div>
      )}
      {available && blocker && !working ? <p className="settings-hint">{blockerHint(blocker, update)}</p> : null}
    </>
  );
}

function CheckStatus({ update }: { update: UpdateState }) {
  switch (update.check) {
    case "upToDate":
      return (
        <p className="update-ok" role="status">
          <CheckCircle2 size={14} aria-hidden />
          OpenPTP is up to date.
        </p>
      );
    case "failed":
      return (
        <div className="update-problem" role="alert">
          <p className="settings-error">{update.checkError?.message ?? "Couldn't check for updates."}</p>
          {update.checkError?.detail ? <TechnicalDetails detail={update.checkError.detail} /> : null}
        </div>
      );
    case "checking":
    case "idle":
      return <p className="settings-hint">OpenPTP checks for a new version once a day, when it starts.</p>;
  }
}
