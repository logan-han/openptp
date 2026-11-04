// The in-browser mock's fake of in-app updates (src/lib/backend/mock.ts): what `app_info` and the
// updater plugin answer, with the same sentences as src/lib/backend/tauri.ts.

import { version as packageVersion } from "../../../package.json";
import { apiError } from "../errors";
import type { AppInfo, AvailableUpdate, UpdateDownloadEvent } from "./types";

/** What the fake update server holds. */
export type MockUpdates =
  /** This is the newest version (the default). */
  | "none"
  /** A newer version with release notes. */
  | "available"
  /** Checking fails, as it does offline. */
  | "checkFails"
  /** A newer version whose download fails its signature check. */
  | "installFails";

export interface MockUpdaterOptions {
  updates: MockUpdates;
  /** Running in a Flatpak, which updates the app itself. */
  flatpak: boolean;
  sleep: (ms: number) => Promise<void>;
}

export interface MockUpdater {
  appInfo(): Promise<AppInfo>;
  checkForUpdate(): Promise<AvailableUpdate | null>;
  installUpdate(onEvent: (e: UpdateDownloadEvent) => void): Promise<void>;
  relaunch(): Promise<void>;
  logUpdateProblem(stage: string, problem: string): Promise<void>;
  /** Checks so far, from the app or from Settings. */
  checks(): number;
  /** Restarts asked for so far. */
  relaunches(): number;
  /** Problems the app wrote to the log. */
  loggedProblems(): string[];
}

/** The version of this checkout, as the real app reports it. */
export const MOCK_APP_VERSION: string = packageVersion;

/** The next minor version: what the fake update server offers. */
export function nextMinorVersion(version: string): string {
  const [major, minor] = version.split(/[.+-]/).map(Number);
  if (!Number.isInteger(major) || !Number.isInteger(minor)) return "99.0.0";
  return `${major}.${minor + 1}.0`;
}

export const MOCK_UPDATE_NOTES = [
  "- Thumbnails load faster on cards with thousands of photos",
  "- The crop editor remembers the last shape you picked",
  "- Fixes a transfer that could stop when the camera went to sleep",
].join("\n");

/** About an AppImage's size, downloaded in 4 MB steps. */
const DOWNLOAD_BYTES = 24 * 1_000_000;
const CHUNK_BYTES = 4 * 1_000_000;
const CHUNK_MS = 100;

export function createMockUpdater(options: MockUpdaterOptions): MockUpdater {
  const { updates, flatpak, sleep } = options;
  let checks = 0;
  let relaunches = 0;
  let found: AvailableUpdate | null = null;
  const logged: string[] = [];

  return {
    async appInfo() {
      await sleep(20);
      return flatpak
        ? { version: MOCK_APP_VERSION, package: null, updatesOff: "flatpak" }
        : { version: MOCK_APP_VERSION, package: "appimage", updatesOff: null };
    },

    async checkForUpdate() {
      checks += 1;
      await sleep(400);
      if (flatpak) throw apiError("invalidInput", "Flatpak keeps this copy of OpenPTP up to date.");
      if (updates === "checkFails") {
        throw apiError(
          "io",
          "Couldn't check for updates.",
          "error sending request for url (https://github.com/logan-han/openptp/releases/latest/download/latest.json)",
        );
      }
      found =
        updates === "none"
          ? null
          : {
              version: nextMinorVersion(MOCK_APP_VERSION),
              currentVersion: MOCK_APP_VERSION,
              notes: MOCK_UPDATE_NOTES,
              date: "2026-11-20T09:30:00Z",
            };
      return found;
    },

    async installUpdate(onEvent) {
      if (!found) throw apiError("invalidInput", "Check for updates first.");
      await sleep(150);
      onEvent({ event: "started", contentLength: DOWNLOAD_BYTES });
      for (let done = 0; done < DOWNLOAD_BYTES; done += CHUNK_BYTES) {
        await sleep(CHUNK_MS);
        onEvent({ event: "progress", chunkLength: Math.min(CHUNK_BYTES, DOWNLOAD_BYTES - done) });
      }
      onEvent({ event: "finished" });
      if (updates === "installFails") {
        throw apiError("io", "Couldn't install the update.", "The signature verification failed");
      }
      await sleep(300);
    },

    async relaunch() {
      relaunches += 1;
    },

    async logUpdateProblem(stage, problem) {
      logged.push(`${stage}: ${problem}`);
    },

    checks: () => checks,
    relaunches: () => relaunches,
    loggedProblems: () => [...logged],
  };
}
