import { AlertTriangle, Check, Copy, RotateCw, ShieldAlert, Unlock } from "lucide-react";
import { useState } from "react";

import { copyText } from "../../lib/clipboard";
import { isLinux, isMac } from "../../lib/platform";
import type { ApiError } from "../../lib/types";
import { actions, useApp } from "../../store";
import { TechnicalDetails } from "../common/controls";

interface Props {
  cameraId: string;
  cameraName: string;
  error: ApiError;
}

/** What went wrong connecting, and the one thing to do about it. */
export function ConnectError({ cameraId, cameraName, error }: Props) {
  if (error.kind === "exclusiveAccess") return <ExclusiveAccess cameraId={cameraId} error={error} />;
  if (error.kind === "permissionDenied") return <PermissionDenied cameraId={cameraId} error={error} />;
  return (
    <div className="connect-error" role="alert" data-testid="connect-error">
      <div className="connect-error-head">
        <AlertTriangle size={16} aria-hidden />
        <h3>Couldn't connect to {cameraName}</h3>
      </div>
      <p>{error.message}</p>
      {error.detail ? <TechnicalDetails detail={error.detail} /> : null}
      <div className="connect-error-actions">
        <button type="button" className="btn" onClick={() => void actions.connect(cameraId)}>
          <RotateCw size={14} aria-hidden />
          Retry
        </button>
      </div>
    </div>
  );
}

function ExclusiveAccess({ cameraId, error }: { cameraId: string; error: ApiError }) {
  const auto = useApp((s) => s.settings.autoReleaseSystemHold);
  const connecting = useApp((s) => s.connectingId === cameraId);
  return (
    <div className="connect-error" role="alert" data-testid="connect-error-exclusive">
      <div className="connect-error-head">
        <Unlock size={16} aria-hidden />
        <h3>{isLinux ? "Your file manager has the camera open" : "Another app is using the camera"}</h3>
      </div>
      {isMac ? (
        <p>
          macOS's Image Capture service (ptpcamerad) took the camera as soon as it was plugged in. Photos and Image Capture
          do the same while they're open. OpenPTP can stop the service and connect straight away; macOS restarts it later,
          and that doesn't affect OpenPTP.
        </p>
      ) : isLinux ? (
        <p>
          Desktops mount cameras automatically (gvfs or KIO), which stops other apps from using them. OpenPTP can unmount it
          and connect, or you can eject the camera in the file manager and try again.
        </p>
      ) : (
        <p>Another program is holding the camera. OpenPTP can try to free it and connect.</p>
      )}
      <div className="connect-error-actions">
        <button
          type="button"
          className="btn btn-primary"
          disabled={connecting}
          onClick={() => void actions.connect(cameraId, { release: true })}
        >
          {connecting ? "Releasing…" : "Release camera and connect"}
        </button>
        <label className="check-row inline">
          <input
            type="checkbox"
            checked={auto}
            onChange={(e) => void actions.updateSettings({ autoReleaseSystemHold: e.target.checked })}
          />
          <span>Do this automatically</span>
        </label>
      </div>
      {error.detail ? <TechnicalDetails detail={error.detail} /> : null}
    </div>
  );
}

function PermissionDenied({ cameraId, error }: { cameraId: string; error: ApiError }) {
  const [copied, setCopied] = useState(false);
  const detail = error.detail ?? "";
  return (
    <div className="connect-error" role="alert" data-testid="connect-error-permission">
      <div className="connect-error-head">
        <ShieldAlert size={16} aria-hidden />
        <h3>{error.message}</h3>
      </div>
      <p>
        {isLinux
          ? "Linux only lets apps use USB cameras once a udev rule allows it. Run this in a terminal, then unplug the camera and plug it back in:"
          : "The system refused access to the camera. Run this in a terminal, then unplug the camera and plug it back in:"}
      </p>
      {detail ? (
        <div className="code-with-copy">
          <pre className="code-block" data-testid="permission-help">
            {detail}
          </pre>
          <button
            type="button"
            className="btn btn-ghost copy-btn"
            onClick={() =>
              void copyText(detail).then((ok) => {
                setCopied(ok);
                if (ok) window.setTimeout(() => setCopied(false), 2000);
              })
            }
          >
            {copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
            {copied ? "Copied" : "Copy"}
          </button>
        </div>
      ) : null}
      <div className="connect-error-actions">
        <button type="button" className="btn" onClick={() => void actions.connect(cameraId)}>
          <RotateCw size={14} aria-hidden />
          Try again
        </button>
      </div>
    </div>
  );
}
