import { afterEach, describe, expect, it, vi } from "vitest";

import type { UpdateDownloadEvent } from "./types";

const invoke = vi.hoisted(() => vi.fn());
const check = vi.hoisted(() => vi.fn());
const relaunch = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch }));

const { tauriBackend } = await import("./tauri");

/** What the updater plugin's `check` resolves with: an `Update` resource. */
function fakeUpdate(version: string, body?: string) {
  return {
    version,
    currentVersion: "0.1.0",
    body,
    date: "2026-11-20T09:30:00Z",
    close: vi.fn(async () => undefined),
    downloadAndInstall: vi.fn(async (onEvent: (e: unknown) => void) => {
      onEvent({ event: "Started", data: { contentLength: 300 } });
      onEvent({ event: "Progress", data: { chunkLength: 100 } });
      onEvent({ event: "Progress", data: { chunkLength: 200 } });
      onEvent({ event: "Finished" });
    }),
  };
}

afterEach(() => {
  invoke.mockReset();
  check.mockReset();
  relaunch.mockReset();
});

describe("the Tauri backend's updates", () => {
  it("asks app_info for the version and logs update problems through OpenPTP's own commands", async () => {
    invoke.mockResolvedValueOnce({ version: "0.1.0", package: "app", updatesOff: null });
    expect(await tauriBackend.appInfo()).toEqual({ version: "0.1.0", package: "app", updatesOff: null });
    expect(invoke).toHaveBeenLastCalledWith("app_info", undefined);

    invoke.mockResolvedValueOnce(null);
    await tauriBackend.logUpdateProblem("check", "Couldn't check for updates. offline");
    expect(invoke).toHaveBeenLastCalledWith("log_update_problem", { stage: "check", problem: "Couldn't check for updates. offline" });
  });

  it("describes the update a check found, and lets go of the one before", async () => {
    const first = fakeUpdate("0.2.0", "  - Faster thumbnails\n");
    check.mockResolvedValueOnce(first);
    expect(await tauriBackend.checkForUpdate()).toEqual({
      version: "0.2.0",
      currentVersion: "0.1.0",
      notes: "- Faster thumbnails",
      date: "2026-11-20T09:30:00Z",
    });
    expect(check).toHaveBeenCalledWith({ timeout: 30_000 });

    const second = fakeUpdate("0.3.0", "");
    check.mockResolvedValueOnce(second);
    expect((await tauriBackend.checkForUpdate())?.notes).toBeNull();
    expect(first.close).toHaveBeenCalledOnce();

    check.mockResolvedValueOnce(null);
    expect(await tauriBackend.checkForUpdate()).toBeNull();
    expect(second.close).toHaveBeenCalledOnce();
  });

  it("installs the update the last check found, passing on its progress", async () => {
    const update = fakeUpdate("0.2.0");
    check.mockResolvedValueOnce(update);
    await tauriBackend.checkForUpdate();
    const events: UpdateDownloadEvent[] = [];
    await tauriBackend.installUpdate((e) => events.push(e));
    expect(events).toEqual([
      { event: "started", contentLength: 300 },
      { event: "progress", chunkLength: 100 },
      { event: "progress", chunkLength: 200 },
      { event: "finished" },
    ]);
    expect(update.downloadAndInstall).toHaveBeenCalledWith(expect.any(Function), { timeout: 15 * 60_000 });
  });

  it("gives the updater's plain-text errors a sentence, keeping the text as detail", async () => {
    check.mockRejectedValueOnce("Could not fetch a valid release JSON from the remote");
    await expect(tauriBackend.checkForUpdate()).rejects.toEqual({
      kind: "io",
      message: "Couldn't check for updates.",
      detail: "Could not fetch a valid release JSON from the remote",
    });

    const update = fakeUpdate("0.2.0");
    update.downloadAndInstall.mockRejectedValueOnce("The signature verification failed");
    check.mockResolvedValueOnce(update);
    await tauriBackend.checkForUpdate();
    await expect(tauriBackend.installUpdate(() => undefined)).rejects.toEqual({
      kind: "io",
      message: "Couldn't install the update.",
      detail: "The signature verification failed",
    });

    relaunch.mockRejectedValueOnce(new Error("restart refused"));
    await expect(tauriBackend.relaunch()).rejects.toEqual({ kind: "io", message: "Couldn't restart OpenPTP.", detail: "restart refused" });
  });

  it("won't install before a check has found something", async () => {
    check.mockResolvedValueOnce(null);
    await tauriBackend.checkForUpdate();
    await expect(tauriBackend.installUpdate(() => undefined)).rejects.toMatchObject({ kind: "invalidInput", message: "Check for updates first." });
  });
});
