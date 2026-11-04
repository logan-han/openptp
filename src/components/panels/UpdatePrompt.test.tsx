import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AvailableUpdate } from "../../lib/backend/types";
import { apiError } from "../../lib/errors";
import { appStore } from "../../store";
import type { TransferState, UpdateState } from "../../store/types";
import { AboutSection } from "../dialogs/AboutSection";
import { UpdatePrompt } from "./UpdatePrompt";

const initial = appStore.getState();
const available: AvailableUpdate = {
  version: "0.2.0",
  currentVersion: "0.1.0",
  notes: "## What's new\n\n* **Faster** thumbnails",
  date: null,
};
const base: UpdateState = {
  ...initial.update,
  info: { version: "0.1.0", package: "appimage", updatesOff: null },
};

function withUpdate(update: Partial<UpdateState>, extra: Partial<ReturnType<typeof appStore.getState>> = {}) {
  appStore.setState({ update: { ...base, ...update }, ...extra });
}

const runningTransfer = { status: "running" } as TransferState;

beforeEach(() => appStore.setState(initial, true));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  appStore.setState(initial, true);
});

describe("UpdatePrompt", () => {
  it("stays hidden until the daily check finds something", () => {
    withUpdate({ available, prompt: false });
    render(<UpdatePrompt />);
    expect(screen.queryByTestId("update-prompt")).toBeNull();
  });

  it("offers the new version with its notes, Update and Later", () => {
    withUpdate({ available, prompt: true });
    const install = vi.spyOn(initial.actions, "installUpdate").mockResolvedValue();
    const later = vi.spyOn(initial.actions, "dismissUpdate").mockReturnValue();
    render(<UpdatePrompt />);
    expect(screen.getByTestId("update-title").textContent).toBe("OpenPTP 0.2.0 is available");
    expect(screen.getByTestId("update-notes").textContent).toBe("What's new\n\n- Faster thumbnails");
    fireEvent.click(screen.getByRole("button", { name: "Update" }));
    fireEvent.click(screen.getByRole("button", { name: "Later" }));
    expect(install).toHaveBeenCalledOnce();
    expect(later).toHaveBeenCalledOnce();
  });

  it("waits for a transfer before it lets the update start", () => {
    withUpdate({ available, prompt: true }, { transfer: runningTransfer });
    render(<UpdatePrompt />);
    expect((screen.getByRole("button", { name: "Update" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("You can update once the transfer has finished.")).toBeTruthy();
  });

  it("shows the download's progress, with no way to put it off", () => {
    withUpdate({ available, prompt: true, install: "downloading", downloaded: 6_000_000, total: 24_000_000 });
    render(<UpdatePrompt />);
    expect(screen.getByTestId("update-title").textContent).toBe("Downloading OpenPTP 0.2.0…");
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("25");
    expect(screen.getByText("6 MB of 24 MB")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("warns about the password prompt when a .deb or .rpm installs", () => {
    withUpdate({ info: { version: "0.1.0", package: "deb", updatesOff: null }, available, prompt: true, install: "installing" });
    render(<UpdatePrompt />);
    expect(screen.getByTestId("update-title").textContent).toBe("Installing OpenPTP 0.2.0…");
    expect(screen.getByText("Your system asks for your password to install it.")).toBeTruthy();
  });

  it("explains a failed install and offers to try again", () => {
    withUpdate({
      available,
      prompt: true,
      install: "failed",
      installError: apiError("io", "Couldn't install the update.", "The signature verification failed"),
    });
    render(<UpdatePrompt />);
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.getByTestId("update-title").textContent).toBe("Couldn't install the update.");
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText("The signature verification failed")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
  });

  it("offers a restart when the update is installed but the restart failed", () => {
    withUpdate({ available, prompt: true, install: "installed", installError: apiError("io", "Couldn't restart OpenPTP.") });
    const restart = vi.spyOn(initial.actions, "restartForUpdate").mockResolvedValue();
    render(<UpdatePrompt />);
    expect(screen.getByTestId("update-title").textContent).toBe("OpenPTP 0.2.0 is installed");
    expect(screen.getByText("Restart OpenPTP to start using it.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Restart" }));
    expect(restart).toHaveBeenCalledOnce();
  });
});

describe("AboutSection", () => {
  it("shows the version and checks for updates on request", () => {
    withUpdate({});
    const check = vi.spyOn(initial.actions, "checkForUpdates").mockResolvedValue();
    render(<AboutSection />);
    expect(screen.getByTestId("about-version").textContent).toBe("OpenPTP 0.1.0");
    expect(screen.getByText("OpenPTP checks for a new version once a day, when it starts.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(check).toHaveBeenCalledWith(true);
  });

  it("reports the result of a check", () => {
    withUpdate({ check: "upToDate" });
    render(<AboutSection />);
    expect(screen.getByRole("status").textContent).toBe("OpenPTP is up to date.");
    cleanup();

    withUpdate({ check: "failed", checkError: apiError("io", "Couldn't check for updates.", "error sending request") });
    render(<AboutSection />);
    expect(screen.getByRole("alert").textContent).toMatch(/^Couldn't check for updates\./);
    cleanup();

    withUpdate({ check: "checking" });
    render(<AboutSection />);
    expect((screen.getByRole("button", { name: "Checking…" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("offers a newer version the check found", () => {
    withUpdate({ available });
    render(<AboutSection />);
    expect(screen.getByTestId("update-title").textContent).toBe("OpenPTP 0.2.0 is available");
    expect(screen.getByRole("button", { name: "Update" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Check for updates" })).toBeTruthy();
  });

  it("says why a copy doesn't update itself, and offers no check", () => {
    withUpdate({ info: { version: "0.1.0", package: null, updatesOff: "flatpak" } });
    render(<AboutSection />);
    expect(screen.getByTestId("update-status").textContent).toMatch(/^Flatpak keeps this copy of OpenPTP up to date/);
    expect(screen.queryByRole("button")).toBeNull();
  });
});
