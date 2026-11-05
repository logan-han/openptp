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

test("photos remembered from before show at once, view-only until the camera has been checked", async ({ page }, testInfo) => {
  test.slow();
  // OpenPTP has seen this camera before: three photos were taken since, and one was deleted.
  await open(page, "cached,slow");
  await waitForTiles(page);
  const line = page.getByTestId("catalog-progress-text");
  await expect(line).toHaveText("Checking for changes…");
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0217");

  // Selecting works; acting on a photo waits until the camera has confirmed it.
  await tile(page, "IMG_0217").click();
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");
  await expect(page.getByTestId("delete-button")).toHaveAttribute("aria-disabled", "true");
  await expect(page.getByTestId("delete-button")).toHaveAttribute("title", /still checking the camera for changes/);
  await snap(page, testInfo, "catalogue-checking");

  // The camera's answer has the last word: the new photos come, the deleted one goes.
  await waitForGrid(page);
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0220");
  await expect(page.getByTestId("item-count")).toHaveText("150 items");
  await expect(page.getByTestId("delete-button")).toHaveAttribute("aria-disabled", "false");
  await page.getByRole("combobox", { name: "Sort order" }).selectOption("name");
  await expect(page.getByTestId("tile").first()).toHaveAttribute("data-name", "IMG_0101");
  await expect(tile(page, "IMG_0050")).toHaveCount(0);
});
