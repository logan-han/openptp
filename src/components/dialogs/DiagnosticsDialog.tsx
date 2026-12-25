import { Check, Copy, Loader2, RotateCw } from "lucide-react";
import { useCallback, useEffect, useState, type ReactNode } from "react";

import { api } from "../../lib/api";
import { copyText } from "../../lib/clipboard";
import { diagnosticsText, storageLine } from "../../lib/diagnostics";
import { asApiError } from "../../lib/errors";
import type { ApiError, Diagnostics } from "../../lib/types";
import { actions } from "../../store";
import { Dialog } from "../common/Dialog";
import { TechnicalDetails } from "../common/controls";

type State = { status: "loading" } | { status: "ready"; data: Diagnostics } | { status: "error"; error: ApiError };

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt>{label}</dt>
      <dd className="selectable">{children}</dd>
    </>
  );
}

export function DiagnosticsDialog() {
  const [state, setState] = useState<State>({ status: "loading" });
  const [copied, setCopied] = useState(false);

  const load = useCallback(() => {
    setState({ status: "loading" });
    api.diagnostics().then(
      (data) => setState({ status: "ready", data }),
      (err) => setState({ status: "error", error: asApiError(err) }),
    );
  }, []);

  useEffect(load, [load]);

  const copy = async () => {
    if (state.status !== "ready") return;
    const ok = await copyText(diagnosticsText(state.data));
    if (ok) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } else {
      actions.toast({ tone: "error", message: "Couldn't copy to the clipboard." });
    }
  };

  return (
    <Dialog
      title="Diagnostics"
      wide
      focusPanel
      onClose={actions.closeDialog}
      testId="diagnostics-dialog"
      footer={
        <>
          <span className="spacer" />
          <button type="button" className="btn" onClick={actions.closeDialog}>
            Done
          </button>
          <button type="button" className="btn btn-primary" disabled={state.status !== "ready"} onClick={() => void copy()}>
            {copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
            {copied ? "Copied" : "Copy diagnostics"}
          </button>
        </>
      }
    >
      {state.status === "loading" ? (
        <p className="diag-loading">
          <Loader2 size={14} className="spinner" aria-hidden /> Collecting details…
        </p>
      ) : state.status === "error" ? (
        <div className="diag-error" role="alert">
          <p>{state.error.message}</p>
          {state.error.detail ? <TechnicalDetails detail={state.error.detail} /> : null}
          <button type="button" className="btn" onClick={load}>
            <RotateCw size={14} aria-hidden />
            Try again
          </button>
        </div>
      ) : (
        <DiagnosticsBody data={state.data} />
      )}
    </Dialog>
  );
}

function DiagnosticsBody({ data }: { data: Diagnostics }) {
  const cam = data.camera;
  return (
    <div className="diag">
      <dl className="diag-fields">
        <Field label="OpenPTP">{data.appVersion}</Field>
        <Field label="System">
          {data.os} ({data.arch})
        </Field>
        <Field label="Log file">{data.logPath ?? "None"}</Field>
        <Field label="Cache folder">{data.cacheDir ?? "None"}</Field>
      </dl>

      <h3 className="diag-heading">Camera</h3>
      {cam ? (
        <dl className="diag-fields">
          <Field label="Model">
            {cam.summary.model}
            {cam.summary.manufacturer ? ` (${cam.summary.manufacturer})` : ""}
          </Field>
          <Field label="Firmware">{cam.firmware ?? "Unknown"}</Field>
          <Field label="Serial">{cam.summary.serial ? `${cam.summary.serial} (left out when you copy)` : "Unknown"}</Field>
          <Field label="USB">
            {cam.summary.vendorId.toString(16).padStart(4, "0")}:{cam.summary.productId.toString(16).padStart(4, "0")}
            {cam.summary.usbSpeed ? `, ${cam.summary.usbSpeed}` : ""}
            {cam.summary.slowLink ? " (slow link)" : ""}
          </Field>
          <Field label="Can delete">{cam.capabilities.canDelete ? "Yes" : "No"}</Field>
          <Field label="Partial reads">{cam.capabilities.canPartialRead ? "Yes" : "No"}</Field>
          <Field label="Thumbnails">{cam.capabilities.canThumbnail ? "Yes" : "No"}</Field>
          <Field label="Upload">{cam.capabilities.canUpload ? "Yes" : "No"}</Field>
          <Field label="Vendor extension">{cam.capabilities.vendorExtension ?? "None"}</Field>
          <Field label="Operations">
            <span className="mono diag-ops">{cam.capabilities.supportedOperations.join(" ") || "None reported"}</span>
          </Field>
          <Field label="Storages">
            <ul className="diag-list">
              {cam.storages.map((s) => (
                <li key={s.id}>{storageLine(s)}</li>
              ))}
            </ul>
          </Field>
        </dl>
      ) : (
        <p className="diag-none">No camera connected.</p>
      )}

      <h3 className="diag-heading">Recent log</h3>
      <pre className="code-block diag-log" tabIndex={0} aria-label="Recent log lines" data-testid="diag-log">
        {data.recentLog.length ? data.recentLog.join("\n") : "The log is empty."}
      </pre>
    </div>
  );
}
