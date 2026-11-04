// Local path helpers for display. The webview never learns $HOME, so home folders are
// recognised by shape: /Users/<name> on macOS, /home/<name> on Linux, and /root.

import type { FolderLayout } from "./types";

const HOME_PREFIX = /^(\/Users\/[^/]+|\/home\/[^/]+|\/var\/home\/[^/]+|\/root)(?=\/|$)/;

/** "/Users/sam/Pictures/OpenPTP" -> "~/Pictures/OpenPTP". Other paths are returned unchanged. */
export function shortenPath(path: string): string {
  if (!path) return path;
  const trimmed = path.length > 1 ? path.replace(/\/+$/, "") : path;
  const m = HOME_PREFIX.exec(trimmed);
  if (!m) return trimmed;
  const rest = trimmed.slice(m[0].length);
  return rest ? `~${rest}` : "~";
}

/** Join path segments with "/", ignoring empty ones and doubled separators. */
export function joinPath(...parts: string[]): string {
  const segments = parts.filter((p) => p.length > 0);
  if (segments.length === 0) return "";
  const joined = segments.join("/").replace(/\/{2,}/g, "/");
  return joined.length > 1 ? joined.replace(/\/$/, "") : joined;
}

/** Last path segment: "/a/b/IMG_1234.JPG" -> "IMG_1234.JPG". */
export function baseName(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  const i = trimmed.lastIndexOf("/");
  return i >= 0 ? trimmed.slice(i + 1) : trimmed;
}

/** Folder of a path: "/a/b/IMG_1234.JPG" -> "/a/b". */
export function dirName(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  const i = trimmed.lastIndexOf("/");
  if (i < 0) return "";
  return i === 0 ? "/" : trimmed.slice(0, i);
}

export const FOLDER_LAYOUT_LABELS: Record<FolderLayout, string> = {
  flat: "All in one folder",
  byDate: "By date",
  byYearThenDate: "By year, then date",
  cameraFolders: "Same folders as the camera",
};

/** Sub-folder (relative, no leading slash) a file lands in for `layout`. */
export function layoutSubfolder(layout: FolderLayout, dayKey: string, cameraFolder: string): string {
  switch (layout) {
    case "flat":
      return "";
    case "byDate":
      return dayKey;
    case "byYearThenDate":
      return `${dayKey.slice(0, 4)}/${dayKey}`;
    case "cameraFolders": {
      const last = cameraFolder.split("/").filter(Boolean).pop();
      return last ?? "";
    }
  }
}

/** Example destination for the settings screen: "~/Pictures/OpenPTP/2026-11-04/IMG_1234.JPG". */
export function exampleDestination(
  destinationDir: string,
  layout: FolderLayout,
  dayKey: string,
  cameraFolder = "DCIM/100MEDIA",
  filename = "IMG_1234.JPG",
): string {
  return shortenPath(joinPath(destinationDir, layoutSubfolder(layout, dayKey, cameraFolder), filename));
}
