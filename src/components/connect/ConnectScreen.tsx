import { AlertTriangle, Camera, Circle, Loader2, Settings as SettingsIcon, Stethoscope } from "lucide-react";

import { isMac, shortcutLabel } from "../../lib/platform";
import { DEMO_CAMERA_ID, type ApiError, type CameraSummary } from "../../lib/types";
import { actions, useAppShallow } from "../../store";
import { CameraIllustration } from "./CameraIllustration";
import { ConnectError } from "./ConnectError";
import "./connect.css";

export const SLOW_LINK_WARNING = "Slow USB connection. Use a data cable plugged straight into the computer.";

export function ConnectScreen() {
  const { cameras, camerasLoaded, connectingId, connectError, waitingFor } = useAppShallow((s) => ({
    cameras: s.cameras,
    camerasLoaded: s.camerasLoaded,
    connectingId: s.connectingId,
    connectError: s.connectError,
    waitingFor: s.waitingFor,
  }));
  const sorted = [...cameras].sort((a, b) => a.model.localeCompare(b.model) || a.id.localeCompare(b.id));
  const connectingName =
    connectingId === DEMO_CAMERA_ID ? "the demo camera" : (cameras.find((c) => c.id === connectingId)?.model ?? null);
  const waiting = waitingFor !== null && !connectingName;

  let heading = "Plug in your camera";
  let lede = "OpenPTP finds it as soon as it's connected over USB.";
  if (!camerasLoaded) {
    heading = "Looking for cameras…";
    lede = "";
  } else if (connectingName) {
    heading = `Connecting to ${connectingName}…`;
    lede = "Reading what the camera can do.";
  } else if (waitingFor) {
    heading = "Waiting for the camera…";
    lede = `${waitingFor.model} disconnected straight after connecting, as some cameras do while they get ready. OpenPTP connects again as soon as it's back.`;
  } else if (connectError && sorted.some((c) => c.id === connectError.cameraId)) {
    const failed = sorted.find((c) => c.id === connectError.cameraId)!;
    heading = `Couldn't connect to ${failed.model}`;
    lede = connectError.error.kind === "exclusiveAccess" ? "Another app got to it first." : "Here's what to try.";
  } else if (sorted.length > 0) {
    heading = sorted.length === 1 ? "Your camera is ready" : "Choose a camera";
    lede = "Connect to see what's on it.";
  }

  const illustration = connectingId || waiting ? "connecting" : sorted.length ? "found" : "idle";

  return (
    <div className="connect-screen" data-testid="connect-screen">
      <header className="window-bar" data-tauri-drag-region>
        <span className="window-bar-title" data-tauri-drag-region>
          OpenPTP
        </span>
        <div className="window-bar-actions">
          <button
            type="button"
            className="icon-btn"
            aria-label="Diagnostics"
            title="Diagnostics"
            onClick={() => actions.openDialog("diagnostics")}
          >
            <Stethoscope size={16} />
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label="Settings"
            title={`Settings (${shortcutLabel(",")})`}
            onClick={() => actions.openDialog("settings")}
          >
            <SettingsIcon size={16} />
          </button>
        </div>
      </header>

      <main className="connect-main">
        <div className="connect-column">
          <CameraIllustration state={illustration} />
          <h1 className="connect-heading" aria-live="polite">
            {heading}
          </h1>
          {lede ? <p className="connect-lede">{lede}</p> : null}

          {waiting && waitingFor ? (
            <div className="connect-waiting" data-testid="waiting-for-camera" data-camera={waitingFor.cameraId}>
              <button type="button" className="btn" onClick={actions.stopWaiting}>
                Stop waiting
              </button>
            </div>
          ) : null}

          {sorted.length > 0 ? (
            <ul className="camera-list" aria-label="Cameras">
              {sorted.map((c) => (
                <CameraCard
                  key={c.id}
                  camera={c}
                  connecting={connectingId === c.id}
                  busy={connectingId !== null}
                  error={connectError?.cameraId === c.id ? connectError.error : null}
                />
              ))}
            </ul>
          ) : camerasLoaded && !waiting ? (
            <NoCameraHelp />
          ) : null}

          {connectError?.cameraId === DEMO_CAMERA_ID ? (
            <ConnectError cameraId={DEMO_CAMERA_ID} cameraName="the demo camera" error={connectError.error} />
          ) : null}

          <div className="connect-demo">
            <button
              type="button"
              className="btn btn-ghost"
              disabled={connectingId !== null}
              onClick={() => void actions.connectDemo()}
            >
              {connectingId === DEMO_CAMERA_ID ? <Loader2 size={14} className="spinner" aria-hidden /> : null}
              Try the demo camera
            </button>
          </div>
        </div>
      </main>
    </div>
  );
}

function CameraCard({
  camera,
  connecting,
  busy,
  error,
}: {
  camera: CameraSummary;
  connecting: boolean;
  busy: boolean;
  error: ApiError | null;
}) {
  const meta = [camera.serial ? `Serial ${camera.serial}` : null, camera.usbSpeed].filter(Boolean).join(" · ");
  return (
    <li className="camera-card" data-testid="camera-card">
      <div className="camera-card-row">
        <span className="camera-card-icon" aria-hidden>
          <Camera size={18} />
        </span>
        <div className="camera-card-text">
          <span className="camera-card-name">{camera.model}</span>
          {meta ? <span className="camera-card-meta">{meta}</span> : null}
        </div>
        <button
          type="button"
          className={`btn${error ? "" : " btn-primary"}`}
          disabled={busy}
          aria-label={`Connect to ${camera.model}`}
          onClick={() => void actions.connect(camera.id)}
        >
          {connecting ? <Loader2 size={14} className="spinner" aria-hidden /> : null}
          {connecting ? "Connecting…" : "Connect"}
        </button>
      </div>
      {camera.slowLink ? (
        <p className="camera-card-note warning" data-testid="slow-link-warning">
          <AlertTriangle size={14} aria-hidden />
          {SLOW_LINK_WARNING}
        </p>
      ) : null}
      {error ? <ConnectError cameraId={camera.id} cameraName={camera.model} error={error} /> : null}
    </li>
  );
}

function NoCameraHelp() {
  const items = [
    "The camera is switched on.",
    "It's plugged in with a USB cable that carries data. Charge-only cables don't work.",
    "If your camera has a USB mode setting, choose MTP or PTP (some cameras call it PC connection or image transfer), not mass storage or charging.",
  ];
  if (!isMac) items.push("On Linux, OpenPTP has permission to use USB cameras (the .deb and .rpm packages add a udev rule for this).");
  return (
    <div className="no-camera" data-testid="no-camera">
      <p className="no-camera-intro">No camera found yet. Check that:</p>
      <ul className="checklist">
        {items.map((text) => (
          <li key={text}>
            <Circle size={9} strokeWidth={2.5} aria-hidden />
            <span>{text}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
