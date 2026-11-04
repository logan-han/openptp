/** Right-hand panel with the photo's camera details and files (toggled with I). */
import { Lock, RefreshCw, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";

import type { Mark, PhotoItem } from "../../lib/types";
import type { Size } from "./cropMath";
import {
  cameraName,
  fileTypeLabel,
  formatAperture,
  formatBytes,
  formatCaptureDate,
  formatDimensions,
  formatExposureBias,
  formatFocalLength,
  formatIso,
  formatMegapixels,
  formatShutter,
} from "./format";
import type { MetadataState } from "./hooks";
import { fullResolutionSize } from "./media";
import { Spinner } from "./ui";

export interface InfoPanelProps {
  item: PhotoItem;
  mark: Mark | null;
  metadata: MetadataState;
  /** Natural size of the loaded preview, to orient the dimensions. */
  previewSize: Size | null;
}

function Row({ label, children, secondary }: { label: string; children: ReactNode; secondary?: ReactNode }) {
  return (
    <div className="pv-dl-row">
      <dt>{label}</dt>
      <dd>
        {children}
        {secondary ? <span className="pv-dl-secondary">{secondary}</span> : null}
      </dd>
    </div>
  );
}

export function InfoPanel({ item, mark, metadata, previewSize }: InfoPanelProps) {
  const exif = metadata.data?.exif ?? null;
  const size = fullResolutionSize(item, metadata.data, previewSize);
  const captured = formatCaptureDate(exif?.capturedAt ?? item.capturedAt, "long");
  const camera = cameraName(exif?.make, exif?.model);
  const focal = exif?.focalLengthMm ?? null;
  const focal35 = exif?.focalLength35mm ?? null;

  const exposure: Array<{ label: string; value: string }> = [];
  if (exif?.fNumber != null) exposure.push({ label: "Aperture", value: formatAperture(exif.fNumber) });
  if (exif?.exposureTime) exposure.push({ label: "Shutter", value: formatShutter(exif.exposureTime) });
  if (exif?.iso != null) exposure.push({ label: "ISO", value: formatIso(exif.iso) });
  if (exif?.exposureBias != null) exposure.push({ label: "Exposure compensation", value: formatExposureBias(exif.exposureBias) });

  return (
    <aside className="pv-info" aria-label="Photo details">
      <h2 className="pv-info-heading">Details</h2>

      {metadata.status === "loading" ? (
        <p className="pv-info-status" role="status">
          <Spinner size={14} />
          Reading details from the camera…
        </p>
      ) : null}

      {metadata.status === "error" && metadata.error ? (
        <div className="pv-inline-error" role="alert">
          <TriangleAlert size={16} aria-hidden="true" />
          <div>
            <p>{metadata.error.message}</p>
            {metadata.error.detail ? (
              <details>
                <summary>Technical details</summary>
                <code>{metadata.error.detail}</code>
              </details>
            ) : null}
            <button type="button" className="pv-btn pv-btn--small" onClick={metadata.retry}>
              <RefreshCw size={14} aria-hidden="true" />
              Retry
            </button>
          </div>
        </div>
      ) : null}

      {exposure.length > 0 ? (
        <ul className="pv-exposure" aria-label="Exposure">
          {exposure.map((e) => (
            <li key={e.label} className="pv-exposure-cell" title={e.label}>
              <span className="pv-sr-only">{e.label}: </span>
              {e.value}
            </li>
          ))}
        </ul>
      ) : null}

      {metadata.status === "ready" && !exif ? <p className="pv-info-status">No camera details in this file.</p> : null}

      <dl className="pv-dl">
        {camera ? <Row label="Camera">{camera}</Row> : null}
        {exif?.lens ? <Row label="Lens">{exif.lens}</Row> : null}
        {focal != null || focal35 != null ? (
          <Row
            label="Focal length"
            secondary={focal != null && focal35 != null ? `${focal35} mm equivalent` : undefined}
          >
            {focal != null ? formatFocalLength(focal) : `${focal35} mm equivalent`}
          </Row>
        ) : null}
        {size ? (
          <Row label="Dimensions" secondary={formatMegapixels(size.width, size.height)}>
            {formatDimensions(size.width, size.height)}
          </Row>
        ) : null}
        {captured ? <Row label="Captured">{captured}</Row> : null}
        <Row label="Folder">{item.folder || "Top level"}</Row>
        <Row label="Protected">
          {item.protected ? (
            <span className="pv-protected">
              <Lock size={13} aria-hidden="true" />
              Protected on the camera
            </span>
          ) : (
            "No"
          )}
        </Row>
        <Row label="Mark" secondary="P picks, X rejects, U clears">
          <span className="pv-mark-text" data-mark={mark ?? undefined}>
            {mark === "pick" ? "Pick" : mark === "reject" ? "Reject" : "None"}
          </span>
        </Row>
      </dl>

      <h3 className="pv-info-subheading">{item.files.length === 1 ? "File" : `Files (${item.files.length})`}</h3>
      <ul className="pv-files">
        {item.files.map((file) => (
          <li key={file.handle} className="pv-file">
            <span className="pv-file-name" title={file.filename}>
              {file.filename}
            </span>
            <span className="pv-file-meta">
              <span className="pv-file-type">{fileTypeLabel(file)}</span>
              {formatBytes(file.size)}
              {file.protected ? <Lock size={12} role="img" aria-label="Protected" /> : null}
            </span>
          </li>
        ))}
      </ul>
    </aside>
  );
}
