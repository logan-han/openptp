import { AlertTriangle, CheckCircle2, ChevronRight, FolderOpen, Loader2, X, XCircle } from "lucide-react";
import { useState } from "react";

import { formatBytes, formatSpeed, formatTimeLeft } from "../../lib/format";
import { shortenPath } from "../../lib/paths";
import { revealLabel } from "../../lib/platform";
import { actions, useApp } from "../../store";
import { estimateSpeed, progressTitle, summariseTransfer } from "../../store/logic/transfer";
import type { TransferState } from "../../store/types";

/** Bottom-right card for the one transfer that can run at a time. */
export function TransferPanel() {
  const transfer = useApp((s) => s.transfer);
  const overViewer = useApp((s) => s.viewer !== null);
  if (!transfer) return null;
  return (
    <aside className={`transfer-panel${overViewer ? " over-viewer" : ""}`} aria-label="Transfer" data-testid="transfer-panel">
      {transfer.status === "finished" && transfer.outcome ? (
        <FinishedTransfer transfer={transfer} />
      ) : transfer.status === "failed" ? (
        <FailedTransfer transfer={transfer} />
      ) : (
        <RunningTransfer transfer={transfer} />
      )}
    </aside>
  );
}

function RunningTransfer({ transfer }: { transfer: TransferState }) {
  const fraction = transfer.bytesTotal > 0 ? Math.min(1, transfer.bytesDone / transfer.bytesTotal) : 0;
  const speed = estimateSpeed(transfer.samples);
  const left = speed > 0 ? (transfer.bytesTotal - transfer.bytesDone) / speed : Number.NaN;
  const starting = transfer.status === "starting" || transfer.jobId === null;
  const cancelling = transfer.status === "cancelling";
  const title = starting && transfer.bytesDone === 0
    ? `${transfer.mode === "move" ? "Moving" : "Copying"} ${transfer.fileCount} ${transfer.fileCount === 1 ? "file" : "files"}…`
    : progressTitle(transfer.mode, transfer.fileIndex, transfer.fileCount, transfer.currentFile);
  return (
    <div className="transfer-body">
      <div className="transfer-head">
        <Loader2 size={16} className="spinner transfer-icon" aria-hidden />
        <span className="transfer-title" data-testid="transfer-title">
          {cancelling ? "Cancelling…" : title}
        </span>
      </div>
      <div
        className="progress"
        role="progressbar"
        aria-label="Transfer progress"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(fraction * 100)}
      >
        <div className="progress-fill" style={{ transform: `scaleX(${fraction})` }} />
      </div>
      <div className="transfer-meta tabular">
        <span>
          {formatBytes(transfer.bytesDone)} of {formatBytes(transfer.bytesTotal)}
          {speed > 0 ? ` · ${formatSpeed(speed)}` : ""}
        </span>
        {speed > 0 && !cancelling ? <span className="transfer-eta">{formatTimeLeft(left)}</span> : null}
      </div>
      <div className="transfer-actions">
        <button type="button" className="btn" disabled={cancelling} onClick={() => void actions.cancelTransfer()}>
          {cancelling ? "Cancelling…" : "Cancel"}
        </button>
      </div>
    </div>
  );
}

function FinishedTransfer({ transfer }: { transfer: TransferState }) {
  const outcome = transfer.outcome!;
  const [open, setOpen] = useState(false);
  const destination = shortenPath(outcome.destinationDir);
  const summary = summariseTransfer(outcome, destination, {
    fileCount: transfer.fileCount,
    conflict: transfer.conflict,
    notes: transfer.notes,
  });
  const Icon = summary.tone === "success" ? CheckCircle2 : summary.tone === "warning" ? AlertTriangle : XCircle;
  const canReveal = outcome.copied + outcome.moved + outcome.skipped + outcome.notDeleted > 0;
  return (
    <div className="transfer-body" role="status">
      <div className="transfer-head">
        <Icon size={16} className={`transfer-icon tone-${summary.tone}`} aria-hidden />
        <span className="transfer-title" data-testid="transfer-summary">
          {summary.title}
        </span>
        <button type="button" className="icon-btn transfer-close" aria-label="Dismiss" title="Dismiss" onClick={actions.dismissTransfer}>
          <X size={14} />
        </button>
      </div>
      {summary.details.length ? (
        <ul className="transfer-details">
          {summary.details.map((d) => (
            <li key={d}>{d}</li>
          ))}
        </ul>
      ) : null}
      {outcome.failures.length ? (
        <div className="transfer-failures">
          <button type="button" className="details-toggle" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
            <ChevronRight size={14} aria-hidden />
            {outcome.failures.length === 1
              ? `${open ? "Hide" : "Show"} the problem`
              : open
                ? "Hide the problems"
                : `Show the ${outcome.failures.length} problems`}
          </button>
          {open ? (
            <ul className="failure-list selectable" data-testid="failure-list">
              {outcome.failures.map((f) => (
                <li key={`${f.handle}-${f.filename}`} data-kind={f.kind}>
                  <span className="failure-name">{f.filename}</span>
                  <span className="failure-message">{f.message}</span>
                  {f.detail ? <span className="failure-detail">{f.detail}</span> : null}
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}
      <div className="transfer-actions">
        {canReveal ? (
          <button type="button" className="btn" onClick={() => void actions.revealPath(outcome.destinationDir)}>
            <FolderOpen size={14} aria-hidden />
            {revealLabel}
          </button>
        ) : null}
        <button type="button" className="btn btn-ghost" onClick={actions.dismissTransfer}>
          Done
        </button>
      </div>
    </div>
  );
}

function FailedTransfer({ transfer }: { transfer: TransferState }) {
  const error = transfer.error;
  const move = transfer.mode === "move";
  return (
    <div className="transfer-body" role="alert">
      <div className="transfer-head">
        <XCircle size={16} className="transfer-icon tone-error" aria-hidden />
        <span className="transfer-title">{move ? "Couldn't start the move" : "Couldn't start the copy"}</span>
        <button type="button" className="icon-btn transfer-close" aria-label="Dismiss" title="Dismiss" onClick={actions.dismissTransfer}>
          <X size={14} />
        </button>
      </div>
      {error ? <p className="transfer-error">{error.message}</p> : null}
      {error?.detail ? <pre className="code-block transfer-error-detail">{error.detail}</pre> : null}
      {error?.kind === "diskFull" ? (
        // The room left is an estimate: the system may free some up as it runs out.
        <div className="transfer-actions">
          <button type="button" className="btn" data-testid="transfer-anyway" onClick={() => void actions.transferAnyway()}>
            {move ? "Move anyway" : "Copy anyway"}
          </button>
        </div>
      ) : null}
    </div>
  );
}
