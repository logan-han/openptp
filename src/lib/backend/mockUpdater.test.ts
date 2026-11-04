import { describe, expect, it } from "vitest";

import { version as packageVersion } from "../../../package.json";
import { createMockBackend, parseMockSwitches } from "./mock";
import { MOCK_APP_VERSION, nextMinorVersion } from "./mockUpdater";
import type { UpdateDownloadEvent } from "./types";

describe("the mock's fake updater", () => {
  it("reports this checkout's version, and offers the next minor one", () => {
    expect(MOCK_APP_VERSION).toBe(packageVersion);
    expect(nextMinorVersion("0.1.0")).toBe("0.2.0");
    expect(nextMinorVersion("1.9.4")).toBe("1.10.0");
    expect(nextMinorVersion("2.0.0-beta.1")).toBe("2.1.0");
    expect(nextMinorVersion("weird")).toBe("99.0.0");
  });

  it("is switched by the page's query string", () => {
    expect([...parseMockSwitches("?mock=update,updateerror&mock=installerror,flatpak")].sort()).toEqual([
      "flatpak",
      "installerror",
      "update",
      "updateerror",
    ]);
  });

  it("has nothing newer by default", async () => {
    const backend = createMockBackend({ switches: [], latencyScale: 0 });
    expect(await backend.appInfo()).toEqual({ version: MOCK_APP_VERSION, package: "appimage", updatesOff: null });
    expect(await backend.checkForUpdate()).toBeNull();
    expect(backend.controls.updateChecks()).toBe(1);
    await expect(backend.installUpdate(() => undefined)).rejects.toMatchObject({ message: "Check for updates first." });
  });

  it("offers a newer version that downloads in steps, installs and restarts", async () => {
    const backend = createMockBackend({ switches: ["update"], latencyScale: 0 });
    const found = await backend.checkForUpdate();
    expect(found).toMatchObject({ version: nextMinorVersion(MOCK_APP_VERSION), currentVersion: MOCK_APP_VERSION });
    const events: UpdateDownloadEvent[] = [];
    await backend.installUpdate((e) => events.push(e));
    expect(events[0]).toEqual({ event: "started", contentLength: 24_000_000 });
    expect(events.at(-1)).toEqual({ event: "finished" });
    const downloaded = events.reduce((n, e) => n + (e.event === "progress" ? e.chunkLength : 0), 0);
    expect(downloaded).toBe(24_000_000);
    await backend.relaunch();
    expect(backend.controls.relaunchCount()).toBe(1);
  });

  it("fails checks or installs on request, as the real updater words it", async () => {
    const offline = createMockBackend({ switches: ["updateerror"], latencyScale: 0 });
    await expect(offline.checkForUpdate()).rejects.toMatchObject({ kind: "io", message: "Couldn't check for updates." });

    const broken = createMockBackend({ switches: ["installerror"], latencyScale: 0 });
    expect(await broken.checkForUpdate()).not.toBeNull();
    await expect(broken.installUpdate(() => undefined)).rejects.toEqual({
      kind: "io",
      message: "Couldn't install the update.",
      detail: "The signature verification failed",
    });

    await broken.logUpdateProblem("install", "Couldn't install the update.");
    expect(broken.controls.loggedUpdateProblems()).toEqual(["install: Couldn't install the update."]);
  });

  it("leaves updates to Flatpak when asked to be a Flatpak", async () => {
    const backend = createMockBackend({ switches: ["flatpak"], latencyScale: 0 });
    expect(await backend.appInfo()).toEqual({ version: MOCK_APP_VERSION, package: null, updatesOff: "flatpak" });
  });
});
