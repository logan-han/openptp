import { expect, test } from "@playwright/test";

import { LINUX_USER_AGENT, MAC_USER_AGENT, mock, open, snap, tile, waitForGrid, waitForTiles } from "./helpers";

test.describe("connecting", () => {
  test("auto-connects to the only camera and shows the catalogue grouped by day", async ({ page }, testInfo) => {
    await open(page);
    await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
    await waitForGrid(page);
    await expect(page.getByTestId("titlebar")).toContainText("Firmware 1.11");
    await expect(page.getByTestId("titlebar")).toContainText("76%");
    await expect(page.getByTestId("titlebar")).toContainText("USB 2.0");
    await expect(page.getByTestId("storage-all")).toHaveAttribute("aria-pressed", "true");
    await expect(page.getByTestId("item-count")).toHaveText("150 items");
    const firstHeader = page.getByTestId("group-header").first();
    await expect(firstHeader).toContainText("Wednesday 4 November 2026");
    await expect(firstHeader).toContainText("photos");
    await expect(page.getByTestId("actionbar-hint")).toContainText("Select photos, or press Space to preview");
    await snap(page, testInfo, "main-grid");
  });

  test("shows the photos as the camera is read, with how far it has got", async ({ page }, testInfo) => {
    await open(page, "slow");
    await waitForTiles(page);
    const line = page.getByTestId("catalog-progress-text");
    await expect(line).toHaveText(/^Reading camera… [\d,]+ of [\d,]+$/);
    // No placeholders once there are photos to show.
    await expect(page.getByTestId("catalog-loading")).toHaveCount(0);
    await snap(page, testInfo, "catalogue-loading");
    // Newest first, so what is shown stays put as older photos arrive.
    await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0220");
  });

  test("exclusive access: release the camera and connect", async ({ page }, testInfo) => {
    await open(page, "exclusive");
    const panel = page.getByTestId("connect-error-exclusive");
    await expect(panel).toBeVisible();
    await expect(page.getByRole("heading", { name: "Couldn't connect to Example Camera X1" })).toBeVisible();
    await expect(panel.getByRole("checkbox", { name: "Do this automatically" })).not.toBeChecked();
    await snap(page, testInfo, "connect-exclusive-access");
    await panel.getByRole("button", { name: "Release camera and connect" }).click();
    await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
    await waitForGrid(page);
  });

  test.describe("permission denied on Linux", () => {
    test.use({ userAgent: LINUX_USER_AGENT });

    test("explains in words and offers exactly the commands to paste", async ({ page }, testInfo) => {
      await open(page, "permission");
      const panel = page.getByTestId("connect-error-permission");
      await expect(panel).toBeVisible();
      await expect(panel.getByRole("heading", { name: "OpenPTP isn't allowed to use the camera" })).toBeVisible();
      await expect(panel).toContainText("Linux needs a udev rule for this camera's maker");
      const help = page.getByTestId("permission-help");
      await expect(help).toContainText("udevadm control --reload-rules");
      // One line that runs as it is in a terminal: no explanation, no error text.
      const text = (await help.textContent()) ?? "";
      expect(text).not.toContain("\n");
      for (const command of text.split(" && ")) expect(command).toMatch(/^(echo|sudo) /);
      await expect(panel.getByRole("button", { name: "Copy" })).toBeVisible();
      await expect(panel.getByRole("button", { name: "Try again" })).toBeVisible();
      await snap(page, testInfo, "connect-permission");
    });
  });

  test.describe("permission denied on macOS", () => {
    test.use({ userAgent: MAC_USER_AGENT });

    test("keeps the technical detail out of a block to run", async ({ page }) => {
      await open(page, "permission");
      const panel = page.getByTestId("connect-error-permission");
      await expect(panel).toContainText("Your user isn't allowed to access the camera over USB.");
      await expect(page.getByTestId("permission-help")).toHaveCount(0);
      await expect(panel.getByRole("button", { name: "Copy" })).toHaveCount(0);
      await panel.getByRole("button", { name: "Details" }).click();
      await expect(panel).toContainText("USB error: Access denied");
    });
  });

  test("no camera: checklist, demo camera, then auto-connect on plug-in", async ({ page }, testInfo) => {
    await open(page, "nocamera");
    const help = page.getByTestId("no-camera");
    await expect(help).toBeVisible();
    await expect(help).toContainText("The camera is switched on.");
    await expect(help).toContainText("Charge-only cables don't work.");
    await expect(help).toContainText("If your camera has a USB mode setting, choose MTP or PTP");
    await snap(page, testInfo, "connect-no-camera");

    await page.getByRole("button", { name: "Try the demo camera" }).click();
    await expect(page.getByTestId("camera-name")).toHaveText("OpenPTP Demo Camera");
    await waitForGrid(page);

    await page.getByRole("button", { name: "Disconnect" }).click();
    await expect(page.getByTestId("connect-screen")).toBeVisible();

    await mock(page, "plug");
    await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
    await waitForGrid(page);
  });

  test("does not reconnect on its own after a manual disconnect", async ({ page }, testInfo) => {
    await open(page);
    await waitForGrid(page);
    await page.getByRole("button", { name: "Disconnect" }).click();
    const card = page.getByTestId("camera-card");
    await expect(card).toContainText("Example Camera X1");
    await expect(card).toContainText("Serial 0128763 · USB 2.0 (480 Mbit/s)");
    await page.waitForTimeout(800);
    await expect(page.getByTestId("connect-screen")).toBeVisible();
    await snap(page, testInfo, "connect-camera-card");
    await card.getByRole("button", { name: "Connect to Example Camera X1" }).click();
    await waitForGrid(page);
  });

  test("warns about a slow USB link", async ({ page }) => {
    await open(page, "slowlink");
    await waitForGrid(page);
    await page.getByRole("button", { name: "Disconnect" }).click();
    await expect(page.getByTestId("slow-link-warning")).toHaveText(
      "Slow USB connection. Use a data cable plugged straight into the computer.",
    );
  });

  test("an unplugged camera goes back to the connect screen, and connects again when it's back", async ({ page }) => {
    await open(page);
    await waitForGrid(page);
    // Past the moments after connecting, when a camera that goes away is waited for instead.
    await page.waitForTimeout(3_000);
    await mock(page, "unplug");
    const toast = page.getByTestId("toast").filter({ hasText: "Camera disconnected" });
    await expect(toast).toBeVisible();
    await expect(toast).toContainText("The camera was unplugged.");
    await expect(page.getByTestId("connect-screen")).toBeVisible();
    await expect(page.getByTestId("waiting-for-camera")).toHaveCount(0);

    await mock(page, "plug");
    await waitForGrid(page);
    await expect(tile(page, "IMG_0219")).toBeVisible();
  });

  test("a camera that drops off straight after connecting is waited for, then connected again", async ({ page }, testInfo) => {
    // As some cameras do while they get ready: gone 150 ms after the first connect, back 2 s later.
    await open(page, "dropoff");
    const waiting = page.getByTestId("waiting-for-camera");
    await expect(waiting).toBeVisible();
    await expect(page.getByRole("heading", { name: "Waiting for the camera…" })).toBeVisible();
    await expect(page.getByTestId("connect-screen")).toContainText("Example Camera X1 disconnected straight after connecting");
    await expect(page.getByTestId("no-camera")).toHaveCount(0);
    await snap(page, testInfo, "connect-waiting");

    await waitForGrid(page);
    await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
    await expect(page.getByTestId("item-count")).toHaveText("150 items");
    await expect(page.getByTestId("toast").filter({ hasText: "Camera disconnected" })).toHaveCount(0);
  });

  test("waiting for a camera that went away can be stopped", async ({ page }) => {
    await open(page);
    await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
    await mock(page, "unplug");
    await page.getByRole("button", { name: "Stop waiting" }).click();
    await expect(page.getByRole("heading", { name: "Plug in your camera" })).toBeVisible();
    await expect(page.getByTestId("no-camera")).toBeVisible();
    // It connects by itself when plugged in again, as any only camera does.
    await mock(page, "plug");
    await waitForGrid(page);
  });

  test("a camera with nothing on it says so", async ({ page }) => {
    await open(page, "empty");
    await expect(page.getByTestId("empty-catalog")).toContainText("No photos on the camera");
  });
});
