// Platform detection from the user agent. Tauri uses WKWebView on macOS and WebKitGTK on
// Linux, and both report the host OS in navigator.userAgent.

export type Platform = "macos" | "linux" | "other";

export function detectPlatform(userAgent: string = typeof navigator === "undefined" ? "" : navigator.userAgent): Platform {
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "macos";
  if (/Linux|X11|CrOS/i.test(userAgent) && !/Android/i.test(userAgent)) return "linux";
  return "other";
}

export const platform: Platform = detectPlatform();
export const isMac = platform === "macos";
export const isLinux = platform === "linux";

/** Label of the modifier key for shortcuts: "⌘" on macOS, "Ctrl" elsewhere. */
export const modKeyLabel = isMac ? "⌘" : "Ctrl";

/** Shortcut text such as "⌘R" or "Ctrl+R". */
export function shortcutLabel(key: string, withMod = true): string {
  if (!withMod) return key;
  return isMac ? `${modKeyLabel}${key}` : `${modKeyLabel}+${key}`;
}

/** The button that shows a saved file or folder. */
export const revealLabel = isMac ? "Show in Finder" : "Open folder";

/** True when the platform's primary modifier (Cmd on macOS, Ctrl elsewhere) is held. */
export function hasPrimaryModifier(e: { metaKey: boolean; ctrlKey: boolean }): boolean {
  return isMac ? e.metaKey : e.ctrlKey;
}
