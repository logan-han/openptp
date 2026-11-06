import {
  AlertTriangle,
  Battery,
  BatteryFull,
  BatteryLow,
  BatteryMedium,
  Lock,
  RefreshCw,
  Settings as SettingsIcon,
  Unplug,
  Usb,
} from "lucide-react";

import { formatBytes } from "../../lib/format";
import { shortcutLabel } from "../../lib/platform";
import type { StorageSummary } from "../../lib/types";
import { actions, isTransferRunning, useAppShallow } from "../../store";
import { Segmented, type SegmentOption } from "../common/controls";
import { SLOW_LINK_WARNING } from "../connect/ConnectScreen";
import { CopyOnlyBadge } from "./CopyOnly";

/** "USB 2.0 (480 Mbit/s)" -> "USB 2.0" */
function shortUsb(speed: string): string {
  return speed.replace(/\s*\(.*\)\s*$/, "");
}

function BatteryIcon({ percent }: { percent: number }) {
  if (percent >= 80) return <BatteryFull size={15} aria-hidden />;
  if (percent >= 45) return <BatteryMedium size={15} aria-hidden />;
  if (percent >= 15) return <BatteryLow size={15} aria-hidden />;
  return <Battery size={15} aria-hidden />;
}

/** The window's title bar: camera, storage switcher and the session buttons. */
export function TitleBar() {
  const { camera, busy, loading } = useAppShallow((s) => ({
    camera: s.camera,
    busy: isTransferRunning(s.transfer) || s.deleting,
    loading: s.catalog.status === "loading",
  }));
  if (!camera) return null;
  const { summary, firmware, batteryPercent } = camera;
  const lowBattery = batteryPercent !== null && batteryPercent < 15;
  const copyOnly = !camera.capabilities.canDelete;
  return (
    <header className="titlebar" data-tauri-drag-region data-testid="titlebar">
      <div className={`titlebar-camera${copyOnly ? " is-copy-only" : ""}`} data-tauri-drag-region>
        <span className="titlebar-name" data-tauri-drag-region data-testid="camera-name">
          {summary.model}
        </span>
        {summary.isDemo ? (
          <span className="pill" data-tauri-drag-region>
            Demo
          </span>
        ) : null}
        {copyOnly ? <CopyOnlyBadge /> : null}
        <span className="titlebar-meta" data-tauri-drag-region>
          {firmware ? (
            <span className="meta-firmware" data-tauri-drag-region title="Firmware version">
              Firmware {firmware}
            </span>
          ) : null}
          {batteryPercent !== null ? (
            <span
              className={`meta-item${lowBattery ? " is-low" : ""}`}
              data-tauri-drag-region
              title={lowBattery ? "Battery low: charge the camera before a long transfer" : "Battery"}
            >
              <BatteryIcon percent={batteryPercent} />
              <span className="tabular" data-tauri-drag-region>
                {batteryPercent}%
              </span>
            </span>
          ) : null}
          {summary.usbSpeed ? (
            <span
              className={`meta-item${summary.slowLink ? " is-warning" : ""}`}
              data-tauri-drag-region
              title={summary.slowLink ? `${summary.usbSpeed}. ${SLOW_LINK_WARNING}` : summary.usbSpeed}
            >
              {summary.slowLink ? <AlertTriangle size={14} aria-hidden /> : <Usb size={14} aria-hidden />}
              <span className="meta-usb-text" data-tauri-drag-region>
                {shortUsb(summary.usbSpeed)}
              </span>
            </span>
          ) : null}
        </span>
      </div>

      <StorageSwitcher />

      <div className="titlebar-actions">
        <button
          type="button"
          className="icon-btn"
          aria-label="Refresh"
          title={`Refresh (${shortcutLabel("R")})`}
          disabled={busy || loading}
          onClick={() => void actions.refresh()}
        >
          <RefreshCw size={16} className={loading ? "spinner" : undefined} />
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
        <button
          type="button"
          className="icon-btn"
          aria-label="Disconnect"
          title={busy ? "Wait for the transfer to finish before disconnecting" : "Disconnect"}
          disabled={busy}
          onClick={() => void actions.disconnect()}
        >
          <Unplug size={16} />
        </button>
      </div>
    </header>
  );
}

function storageTitle(s: StorageSummary): string {
  const parts = [`${formatBytes(s.freeBytes)} free of ${formatBytes(s.capacityBytes)}`];
  if (s.readOnly) parts.push("read-only");
  if (!s.isMedia) parts.push("not a photo storage");
  return `${s.label}: ${parts.join(", ")}`;
}

function StorageSwitcher() {
  const { storages, scope, showHidden } = useAppShallow((s) => ({
    storages: s.camera?.storages ?? [],
    scope: s.storageScope,
    showHidden: s.settings.showHiddenStorages,
  }));
  const shown = storages.filter((s) => s.isMedia || showHidden);
  const media = shown.filter((s) => s.isMedia);
  if (shown.length === 0) return <div className="titlebar-storage" data-tauri-drag-region />;
  if (shown.length === 1) {
    const s = shown[0];
    return (
      <div className="titlebar-storage" data-tauri-drag-region>
        <span className="storage-static" title={storageTitle(s)} data-tauri-drag-region>
          <span data-tauri-drag-region>{s.label}</span>
          <span className="free" data-tauri-drag-region>
            {formatBytes(s.freeBytes)} free
          </span>
        </span>
      </div>
    );
  }
  const options: SegmentOption<number | "all">[] = [];
  if (media.length > 1) options.push({ value: "all", label: "All", name: "All storages", testId: "storage-all" });
  for (const s of shown) {
    options.push({
      value: s.id,
      name: `${s.label}, ${formatBytes(s.freeBytes)} free`,
      title: storageTitle(s),
      testId: `storage-${s.id}`,
      label: (
        <>
          {s.readOnly ? <Lock size={11} aria-hidden /> : null}
          <span>{s.label}</span>
          <span className="free tabular">{s.isMedia ? `${formatBytes(s.freeBytes)} free` : "hidden"}</span>
        </>
      ),
    });
  }
  return (
    <div className="titlebar-storage" data-tauri-drag-region>
      <Segmented label="Storage" options={options} value={scope} onChange={actions.setStorageScope} className="storage-switch" />
    </div>
  );
}
