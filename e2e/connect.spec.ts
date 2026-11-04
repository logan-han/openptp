import { expect, test } from "@playwright/test";

import { mock, open, snap, tile, waitForGrid } from "./helpers";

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

  test("shows the catalogue loading with progress", async ({ page }, testInfo) => {
    await open(page, "slow");
    await expect(page.getByTestId("catalog-loading")).toBeVisible();
    await expect(page.getByTestId("catalog-progress")).toContainText(/Reading camera… [\d,]+ items?, DCIM\/10\dMEDIA/);
    await snap(page, testInfo, "catalogue-loading");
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

  test("permission denied shows the fix as a copyable block", async ({ page }, testInfo) => {
    await open(page, "permission");
    const panel = page.getByTestId("connect-error-permission");
    await expect(panel).toBeVisible();
    await expect(panel).toContainText("OpenPTP doesn't have permission to use the camera.");
    await expect(page.getByTestId("permission-help")).toContainText("udevadm control --reload-rules");
    await expect(panel.getByRole("button", { name: "Copy" })).toBeVisible();
    await expect(panel.getByRole("button", { name: "Try again" })).toBeVisible();
    await snap(page, testInfo, "connect-permission");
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

  test("an unplugged camera goes back to the connect screen and keeps its marks", async ({ page }) => {
    await open(page);
    await waitForGrid(page);
    await tile(page, "IMG_0219").click();
    await page.keyboard.press("x");
    await expect(tile(page, "IMG_0219")).toHaveAttribute("data-mark", "reject");

    await mock(page, "unplug");
    await expect(page.getByTestId("toast").filter({ hasText: "Camera disconnected" })).toBeVisible();
    await expect(page.getByTestId("connect-screen")).toBeVisible();

    await mock(page, "plug");
    await waitForGrid(page);
    await expect(tile(page, "IMG_0219")).toHaveAttribute("data-mark", "reject");
  });

  test("a camera with nothing on it says so", async ({ page }) => {
    await open(page, "empty");
    await expect(page.getByTestId("empty-catalog")).toContainText("No photos on the camera");
  });
});
