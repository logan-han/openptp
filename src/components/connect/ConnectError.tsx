import { AlertTriangle, Check, Copy, RotateCw, ShieldAlert, Unlock } from "lucide-react";
import { useState } from "react";

import { copyText } from "../../lib/clipboard";
import { isLinux, isMac, platform as thisPlatform, type Platform } from "../../lib/platform";
import type { ApiError } from "../../lib/types";
import { actions, useApp } from "../../store";
import { TechnicalDetails } from "../common/controls";

interface Props {
  cameraId: string;
  cameraName: string;
  error: ApiError;
  /** The system whose advice to give: the one OpenPTP runs on, unless a test picks another. */
  platform?: Platform;
}

/**
 * How the core words an exclusive-access error when an app holds the camera, rather than the
 * system's camera service or the file manager (`exclusive_access_by` in camera/ptp/errors.rs).
 * OpenPTP never stops another app, so releasing the camera can't help.
 */
const APP_HOLDS_CAMERA = / is using the camera\. Quit it, then connect again\.$/;

/** A detail made only of shell commands, as the core gives for a Linux permission error. */
const COMMANDS = /^(echo|sudo) /;

/** What went wrong connecting, and the one thing to do about it. */
export function ConnectError({ cameraId, cameraName, error, platform = thisPlatform }: Props) {
  if (error.kind === "exclusiveAccess") {
    return APP_HOLDS_CAMERA.test(error.message) ? (
      <HeldByApp cameraId={cameraId} error={error} />
    ) : (
      <ExclusiveAccess cameraId={cameraId} error={error} />
    );
  }
  if (error.kind === "permissionDenied") return <PermissionDenied cameraId={cameraId} error={error} platform={platform} />;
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

/** An app holds the camera: the core names it, and only quitting it frees the camera. */
function HeldByApp({ cameraId, error }: { cameraId: string; error: ApiError }) {
  return (
    <div className="connect-error" role="alert" data-testid="connect-error-app">
      <div className="connect-error-head">
        <Unlock size={16} aria-hidden />
        <h3>Another app is using the camera</h3>
      </div>
      <p>{error.message}</p>
      <div className="connect-error-actions">
        <button type="button" className="btn" onClick={() => void actions.connect(cameraId)}>
          <RotateCw size={14} aria-hidden />
          Try again
        </button>
      </div>
      {error.detail ? <TechnicalDetails detail={error.detail} /> : null}
    </div>
  );
}

/**
 * The core explains a permission error in its message. On Linux the detail is exactly the
 * commands that add a udev rule, ready to paste into a terminal, so it is shown that way; on
 * other systems, or when it isn't commands, the detail is the technical error, which is
 * nothing to run.
 */
function PermissionDenied({ cameraId, error, platform }: { cameraId: string; error: ApiError; platform: Platform }) {
  const [copied, setCopied] = useState(false);
  const detail = error.detail?.trim() ?? "";
  const commands = platform === "linux" && COMMANDS.test(detail) ? detail : "";
  return (
    <div className="connect-error" role="alert" data-testid="connect-error-permission">
      <div className="connect-error-head">
        <ShieldAlert size={16} aria-hidden />
        <h3>OpenPTP isn't allowed to use the camera</h3>
      </div>
      <p>{error.message}</p>
      {commands ? (
        <div className="code-with-copy">
          <pre className="code-block" data-testid="permission-help" aria-label="Commands to run in a terminal">
            {commands}
          </pre>
          <button
            type="button"
            className="btn btn-ghost copy-btn"
            onClick={() =>
              void copyText(commands).then((ok) => {
                setCopied(ok);
                if (ok) window.setTimeout(() => setCopied(false), 2000);
              })
            }
          >
            {copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
            {copied ? "Copied" : "Copy"}
          </button>
        </div>
      ) : detail ? (
        <TechnicalDetails detail={detail} />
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
