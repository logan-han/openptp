// Plain-text diagnostics report for bug reports ("Copy diagnostics").

import { formatBytes } from "./format";
import type { Diagnostics, StorageSummary } from "./types";

const yesNo = (b: boolean) => (b ? "yes" : "no");

export function storageLine(s: StorageSummary): string {
  const id = `0x${s.id.toString(16).padStart(8, "0")}`;
  const flags = [s.kind, s.isMedia ? "media" : "not media", s.readOnly ? "read-only" : null].filter(Boolean).join(", ");
  return `${s.label} (${id}): ${formatBytes(s.freeBytes)} free of ${formatBytes(s.capacityBytes)}; ${flags}`;
}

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
    lines.push(`Serial: ${s.serial ?? "unknown"}`);
    lines.push(`Firmware: ${cam.firmware ?? "unknown"}`);
    lines.push(`Battery: ${cam.batteryPercent === null ? "unknown" : `${cam.batteryPercent}%`}`);
    lines.push(`USB link: ${s.usbSpeed ?? "unknown"}${s.slowLink ? " (slow)" : ""}`);
    lines.push(`Known model: ${yesNo(s.knownModel)}`);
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
  return lines.join("\n");
}
