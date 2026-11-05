import { expect, test } from "@playwright/test";

import { open, snap, tile, waitForGrid, waitForTiles } from "./helpers";

// Reading the camera: photos show as they are read, and can be worked on straight away.

test("photos can be looked at, selected and deleted while the camera is still being read", async ({ page }) => {
  test.slow();
  // About ten seconds to read the whole camera.
  await open(page, "slow");
  await waitForTiles(page);
  const line = page.getByTestId("catalog-progress-text");
  await expect(line).toHaveText(/^Reading camera… [\d,]+ of [\d,]+$/);
  const newest = tile(page, "IMG_0220");
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0220");

  // Look at it, select it there, close the viewer.
  await newest.dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  await expect(viewer.locator(".pv-title-name")).toHaveText("IMG_0220");
  await page.keyboard.press("s");
  await expect(viewer.getByTestId("viewer-selected-badge")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(viewer).toBeHidden();
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");

  // Delete it while the rest is read.
  await expect(page.getByTestId("catalog-progress-line")).toBeVisible();
  await page.getByTestId("delete-button").click();
  await page.getByTestId("confirm-delete").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByTestId("toast").filter({ hasText: "Deleted 1 photo from the camera" })).toBeVisible({ timeout: 10_000 });
  await expect(newest).toHaveCount(0);

  // Once the camera has been read, everything else is there and the deleted photo stays gone.
  await waitForGrid(page);
  await expect(page.getByTestId("item-count")).toHaveText("149 items");
  await expect(newest).toHaveCount(0);
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0219");
});

test("a camera that hasn't changed since last time shows everything at once, ready to work on", async ({ page }, testInfo) => {
  test.slow();
  // OpenPTP saved this camera's listings on an earlier connection, and nothing has changed since.
  // Read shot by shot, it would take about ten seconds.
  await open(page, "cached,slow");
  await waitForTiles(page);
  await expect(page.getByTestId("catalog-progress-line")).toHaveCount(0, { timeout: 5_000 });
  await expect(page.getByTestId("item-count")).toHaveText("150 items");
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0220");
  await snap(page, testInfo, "catalogue-from-saved-listing");

  // The photos can be worked on straight away.
  await tile(page, "IMG_0220").click();
  await expect(page.getByTestId("delete-button")).toHaveAttribute("aria-disabled", "false");
  await page.getByTestId("delete-button").click();
  await page.getByTestId("confirm-delete").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByTestId("toast").filter({ hasText: "Deleted 1 photo from the camera" })).toBeVisible({ timeout: 10_000 });

  // A refresh reads the camera again, shot by shot.
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByTestId("catalog-progress-text")).toHaveText(/^Reading camera… [\d,]+ of [\d,]+$/);
  await waitForGrid(page);
  await expect(page.getByTestId("item-count")).toHaveText("149 items");
  await expect(tile(page, "IMG_0220")).toHaveCount(0);
});
