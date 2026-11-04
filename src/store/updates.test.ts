import { describe, expect, it, vi } from "vitest";

import { createMockBackend, type MockBackend, type MockSwitch } from "../lib/backend/mock";
import { MOCK_APP_VERSION, nextMinorVersion } from "../lib/backend/mockUpdater";
import type { Backend } from "../lib/backend/types";
import { apiError } from "../lib/errors";
import { memoryStorage } from "../test/fixtures";
import { UPDATING_MESSAGE, createAppStore } from "./appStore";
import { UPDATE_CHECK_INTERVAL_MS, UPDATE_CHECK_KEY } from "./logic/updates";
import type { UpdateInstallStatus } from "./types";
import { selectView } from "./view";

const NOW = Date.UTC(2026, 10, 20, 9, 0);
const NEXT = nextMinorVersion(MOCK_APP_VERSION);

function setup(switches: MockSwitch[] = [], storage = memoryStorage(), wrap?: (base: MockBackend) => Backend) {
  const mock = createMockBackend({ switches, latencyScale: 0, platform: "macos" });
  const backend = wrap ? wrap(mock) : mock;
  const store = createAppStore(backend, { storage, settingsDebounceMs: 0, updateCheckDelayMs: 0, now: () => NOW });
  const state = () => store.getState();
  const a = () => store.getState().actions;
  return { mock, store, state, a, storage };
}

/** A store whose daily check already ran today, so only checks from Settings happen. */
function checkedToday(switches: MockSwitch[] = [], wrap?: (base: MockBackend) => Backend) {
  return setup(switches, memoryStorage({ [UPDATE_CHECK_KEY]: String(NOW - 60_000) }), wrap);
}

const toastMessages = (ctx: ReturnType<typeof setup>) => ctx.state().toasts.map((t) => t.message);

describe("the daily check at launch", () => {
  it("finds a newer version quietly and brings up the prompt", async () => {
    const ctx = setup(["update"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    const u = ctx.state().update;
    expect(u.info).toEqual({ version: MOCK_APP_VERSION, package: "appimage", updatesOff: null });
    expect(u.available?.version).toBe(NEXT);
    expect(u.available?.notes).toMatch(/Thumbnails load faster/);
    expect(u.check).toBe("idle");
    expect(ctx.mock.controls.updateChecks()).toBe(1);
    expect(ctx.storage.data.get(UPDATE_CHECK_KEY)).toBe(String(NOW));
    expect(ctx.state().toasts).toEqual([]);
  });

  it("checks at most once a day", async () => {
    const recent = checkedToday(["update"]);
    await recent.a().init();
    await vi.waitFor(() => expect(recent.state().update.info).not.toBeNull());
    await new Promise((r) => setTimeout(r, 20));
    expect(recent.mock.controls.updateChecks()).toBe(0);
    expect(recent.state().update.prompt).toBe(false);

    const yesterday = setup(["update"], memoryStorage({ [UPDATE_CHECK_KEY]: String(NOW - UPDATE_CHECK_INTERVAL_MS) }));
    await yesterday.a().init();
    await vi.waitFor(() => expect(yesterday.state().update.prompt).toBe(true));
    expect(yesterday.mock.controls.updateChecks()).toBe(1);
  });

  it("says nothing when this is the newest version", async () => {
    const ctx = setup();
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.mock.controls.updateChecks()).toBe(1));
    await vi.waitFor(() => expect(ctx.state().update.check).toBe("idle"));
    expect(ctx.state().update.available).toBeNull();
    expect(ctx.state().update.prompt).toBe(false);
    expect(ctx.state().toasts).toEqual([]);
  });

  it("keeps a failed check to the log", async () => {
    const ctx = setup(["updateerror"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.mock.controls.loggedUpdateProblems()).toHaveLength(1));
    const u = ctx.state().update;
    expect(u.check).toBe("idle");
    expect(u.checkError).toBeNull();
    expect(u.prompt).toBe(false);
    expect(ctx.state().toasts).toEqual([]);
    expect(ctx.mock.controls.loggedUpdateProblems()[0]).toMatch(/^check: Couldn't check for updates\. error sending request/);
  });

  it("never checks in a copy that doesn't update itself", async () => {
    const ctx = setup(["flatpak", "update"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.info?.updatesOff).toBe("flatpak"));
    await ctx.a().checkForUpdates(true);
    await new Promise((r) => setTimeout(r, 20));
    expect(ctx.mock.controls.updateChecks()).toBe(0);
    expect(ctx.state().update.check).toBe("idle");
  });
});

describe("checking from Settings", () => {
  it("says when OpenPTP is up to date", async () => {
    const ctx = checkedToday();
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.info).not.toBeNull());
    const checking = ctx.a().checkForUpdates(true);
    expect(ctx.state().update.check).toBe("checking");
    await checking;
    expect(ctx.state().update.check).toBe("upToDate");
    expect(ctx.storage.data.get(UPDATE_CHECK_KEY)).toBe(String(NOW));
  });

  it("shows what went wrong, and logs it", async () => {
    const ctx = checkedToday(["updateerror"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.info).not.toBeNull());
    await ctx.a().checkForUpdates(true);
    const u = ctx.state().update;
    expect(u.check).toBe("failed");
    expect(u.checkError?.message).toBe("Couldn't check for updates.");
    expect(u.checkError?.detail).toMatch(/latest\.json/);
    expect(ctx.mock.controls.loggedUpdateProblems()).toHaveLength(1);

    // Trying again starts afresh.
    const again = ctx.a().checkForUpdates(true);
    expect(ctx.state().update.checkError).toBeNull();
    await again;
  });

  it("offers a newer version in Settings without bringing up the prompt", async () => {
    const ctx = checkedToday(["update"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.info).not.toBeNull());
    await ctx.a().checkForUpdates(true);
    expect(ctx.state().update.available?.version).toBe(NEXT);
    expect(ctx.state().update.prompt).toBe(false);
  });
});

describe("installing", () => {
  it("downloads with progress, installs, then restarts OpenPTP", async () => {
    const ctx = setup(["update"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    const seen: UpdateInstallStatus[] = [];
    const progress: number[] = [];
    ctx.store.subscribe((s) => {
      if (seen.at(-1) !== s.update.install) seen.push(s.update.install);
      if (s.update.install === "downloading" && progress.at(-1) !== s.update.downloaded) progress.push(s.update.downloaded);
    });
    await ctx.a().installUpdate();
    expect(seen).toEqual(["downloading", "installing", "restarting"]);
    expect(progress).toEqual([0, 4e6, 8e6, 12e6, 16e6, 20e6, 24e6]);
    expect(ctx.state().update.total).toBe(24e6);
    expect(ctx.mock.controls.relaunchCount()).toBe(1);
    expect(ctx.state().update.prompt).toBe(true);
  });

  it("waits for a running transfer, and starts no transfer or delete while it installs", async () => {
    const ctx = setup(["update"]);
    ctx.a().attachBackendEvents();
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().catalog.status).toBe("ready"));
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    const [first, second] = selectView(ctx.state()).visible.filter((i) => !i.protected);

    const transferring = ctx.a().startTransfer("copy", [first.id]);
    await ctx.a().installUpdate();
    expect(ctx.state().update.install).toBe("idle");
    expect(toastMessages(ctx)).toContain("Wait for the transfer to finish, then update.");
    await transferring;
    await vi.waitFor(() => expect(ctx.state().transfer?.status).toBe("finished"));

    const installing = ctx.a().installUpdate();
    expect(ctx.state().update.install).toBe("downloading");
    await ctx.a().startTransfer("move", [second.id]);
    expect(ctx.state().transfer?.mode).toBe("copy");
    ctx.a().requestDelete([second.id]);
    expect(ctx.state().pendingDelete).toBeNull();
    expect(toastMessages(ctx).filter((m) => m === UPDATING_MESSAGE)).toHaveLength(2);
    await installing;
    expect(ctx.mock.controls.relaunchCount()).toBe(1);
  });

  it("drops a delete that was waiting for confirmation when the update started", async () => {
    const ctx = setup(["update"]);
    ctx.a().attachBackendEvents();
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().catalog.status).toBe("ready"));
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    const target = selectView(ctx.state()).visible.find((i) => !i.protected)!;
    ctx.a().requestDelete([target.id]);
    expect(ctx.state().pendingDelete).not.toBeNull();
    const installing = ctx.a().installUpdate();
    await ctx.a().confirmDelete(false);
    expect(ctx.state().deleting).toBe(false);
    expect(ctx.mock.controls.fileNames()).toContain(target.files[0].filename);
    await installing;
  });

  it("explains a failed install and lets it be tried again or put off", async () => {
    const ctx = setup(["installerror"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    await ctx.a().installUpdate();
    let u = ctx.state().update;
    expect(u.install).toBe("failed");
    expect(u.installError).toEqual(apiError("io", "Couldn't install the update.", "The signature verification failed"));
    expect(ctx.mock.controls.relaunchCount()).toBe(0);
    expect(ctx.mock.controls.loggedUpdateProblems()).toEqual(["install: Couldn't install the update. The signature verification failed"]);

    const retry = ctx.a().installUpdate();
    expect(ctx.state().update.install).toBe("downloading");
    expect(ctx.state().update.installError).toBeNull();
    await retry;

    ctx.a().dismissUpdate();
    u = ctx.state().update;
    expect(u.prompt).toBe(false);
    expect(u.available?.version).toBe(NEXT);
  });

  it("keeps an installed update ready to restart into when the restart fails", async () => {
    let refuse = true;
    const ctx = setup(["update"], memoryStorage(), (base) => ({
      ...base,
      relaunch: async () => {
        if (refuse) throw apiError("io", "Couldn't restart OpenPTP.", "restart refused");
        return base.relaunch();
      },
    }));
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    await ctx.a().installUpdate();
    expect(ctx.state().update.install).toBe("installed");
    expect(ctx.state().update.installError?.message).toBe("Couldn't restart OpenPTP.");

    // Neither a new check nor a second install: only the restart is left to do.
    await ctx.a().checkForUpdates(true);
    expect(ctx.mock.controls.updateChecks()).toBe(1);
    await ctx.a().installUpdate();
    expect(ctx.state().update.install).toBe("installed");

    refuse = false;
    await ctx.a().restartForUpdate();
    expect(ctx.state().update.install).toBe("restarting");
    expect(ctx.mock.controls.relaunchCount()).toBe(1);
  });

  it("can't be put off while it downloads, installs or restarts", async () => {
    const ctx = setup(["update"]);
    await ctx.a().init();
    await vi.waitFor(() => expect(ctx.state().update.prompt).toBe(true));
    const installing = ctx.a().installUpdate();
    ctx.a().dismissUpdate();
    expect(ctx.state().update.prompt).toBe(true);
    await installing;
  });
});
