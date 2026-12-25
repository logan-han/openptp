// Plain-text diagnostics report for bug reports ("Copy diagnostics").

import { formatBytes } from "./format";
import type { Diagnostics, StorageSummary } from "./types";

const yesNo = (b: boolean) => (b ? "yes" : "no");

/** Shorter than this, a serial number could turn up in the text by chance. */
const MIN_SERIAL_LENGTH = 4;

/**
 * `text` without the camera's serial number. Log lines can carry it in the name of a cache folder
 * or a mounted device, where characters that don't suit a file name became underscores.
 */
export function hideSerial(text: string, serial: string | null): string {
  if (!serial || serial.length < MIN_SERIAL_LENGTH) return text;
  return [serial, serial.replace(/[^A-Za-z0-9._-]/g, "_")].reduce((out, s) => out.replaceAll(s, "<serial>"), text);
}

export function storageLine(s: StorageSummary): string {
  const id = `0x${s.id.toString(16).padStart(8, "0")}`;
  const flags = [s.kind, s.isMedia ? "media" : "not media", s.readOnly ? "read-only" : null].filter(Boolean).join(", ");
  return `${s.label} (${id}): ${formatBytes(s.freeBytes)} free of ${formatBytes(s.capacityBytes)}; ${flags}`;
}

/** The whole report. It gets pasted into public issues, so it never holds the camera's serial number. */
export function diagnosticsText(d: Diagnostics): string {
  const lines: string[] = [];
  lines.push(`OpenPTP ${d.appVersion}`);
  lines.push(`OS: ${d.os} (${d.arch})`);
  lines.push(`Log file: ${d.logPath ?? "none"}`);
  lines.push(`Cache folder: ${d.cacheDir ?? "none"}`);
  lines.push("");
  const cam = d.camera;
  if (!cam) {
    lines.push("Camera: not connected");
  } else {
    const s = cam.summary;
    lines.push(`Camera: ${s.model}${s.manufacturer ? ` (${s.manufacturer})` : ""}${s.isDemo ? " [demo]" : ""}`);
    lines.push(`USB id: ${s.vendorId.toString(16).padStart(4, "0")}:${s.productId.toString(16).padStart(4, "0")}, ${s.id}`);
    lines.push(`Serial: ${s.serial ? "reported (hidden here)" : "none"}`);
    lines.push(`Firmware: ${cam.firmware ?? "unknown"}`);
    lines.push(`Battery: ${cam.batteryPercent === null ? "unknown" : `${cam.batteryPercent}%`}`);
    lines.push(`USB link: ${s.usbSpeed ?? "unknown"}${s.slowLink ? " (slow)" : ""}`);
    const c = cam.capabilities;
    lines.push(
      `Capabilities: delete ${yesNo(c.canDelete)}, partial reads ${yesNo(c.canPartialRead)}, thumbnails ${yesNo(c.canThumbnail)}, upload ${yesNo(c.canUpload)}`,
    );
    lines.push(`Vendor extension: ${c.vendorExtension ?? "none"}`);
    lines.push(`Operations: ${c.supportedOperations.length ? c.supportedOperations.join(" ") : "none reported"}`);
    lines.push("Storages:");
    for (const st of cam.storages) lines.push(`  ${storageLine(st)}`);
  }
  lines.push("");
  lines.push("Recent log:");
  for (const l of d.recentLog) lines.push(`  ${l}`);
  return hideSerial(lines.join("\n"), cam?.summary.serial ?? null);
}
