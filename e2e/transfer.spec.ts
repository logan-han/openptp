import { expect, test } from "@playwright/test";

import { mockState, open, snap, tile, tileNames, waitForGrid } from "./helpers";

test.beforeEach(async ({ page }) => {
  await open(page);
  await waitForGrid(page);
});

test("move shows progress, then a summary, and drops the moved photos", async ({ page }, testInfo) => {
  const names = await tileNames(page);
  const moving = names.slice(1, 4);
  await tile(page, moving[0]).click();
  await tile(page, moving[2]).click({ modifiers: ["Shift"] });
  await expect(page.getByTestId("destination-chip")).toContainText("~/Pictures/OpenPTP");
  await expect(page.getByTestId("destination-chip")).toContainText("By date");
  await page.getByTestId("move-button").click();

  const panel = page.getByTestId("transfer-panel");
  await expect(panel).toBeVisible();
  await expect(page.getByTestId("transfer-title")).toContainText(/Moving \d+ of \d+ · IMG_\d{4}\.(JPG|DNG)/);
  await expect(panel.getByRole("progressbar")).toBeVisible();
  await expect(page.getByTestId("move-button")).toHaveAttribute("aria-disabled", "true");
  await snap(page, testInfo, "transfer-progress");

  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Moved \d+ files to ~\/Pictures\/OpenPTP$/, { timeout: 15_000 });
  await snap(page, testInfo, "transfer-summary");
  for (const n of moving) await expect(tile(page, n)).toHaveCount(0);
  await expect(page.getByTestId("item-count")).toHaveText("147 items");

  const saved = await mockState<string[]>(page, "savedPaths");
  expect(saved.some((p) => p.endsWith(`/Pictures/OpenPTP/2026-11-04/${moving[0]}.JPG`) || p.endsWith(`/Pictures/OpenPTP/2026-11-04/${moving[0]}.DNG`))).toBe(true);

  await panel.getByRole("button", { name: /Show in Finder|Open folder/ }).click();
  await expect.poll(() => mockState<string[]>(page, "revealedPaths")).toEqual([expect.stringMatching(/\/Pictures\/OpenPTP$/)]);
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(panel).toBeHidden();
});

test("moving a protected photo copies it, keeps it on the camera and says why", async ({ page }) => {
  await page.getByTestId("storage-65537").click();
  await tile(page, "IMG_0083").click();
  await page.getByTestId("move-button").click();
  const panel = page.getByTestId("transfer-panel");
  await expect(page.getByTestId("transfer-summary")).toHaveText("Copied 1 file to ~/Pictures/OpenPTP");
  await expect(panel).toContainText("1 file copied but not deleted from the camera, because it's protected");
  await panel.getByRole("button", { name: "Show the problem" }).click();
  const problem = page.getByTestId("failure-list").locator("li");
  await expect(problem).toHaveAttribute("data-kind", "writeProtected");
  await expect(problem).toContainText("IMG_0083.JPG");
  await expect(problem).toContainText("Copied, but the camera didn't delete it: This file is protected on the camera.");
  await expect(problem.locator(".failure-detail")).toContainText("ObjectWriteProtected (0x200D)");
  await expect(tile(page, "IMG_0083")).toBeVisible();
});

test("copy keeps the photos, and a second copy skips them", async ({ page }) => {
  const [first] = await tileNames(page);
  await tile(page, first).click();
  await page.getByRole("button", { name: "Copy", exact: true }).click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to ~\/Pictures\/OpenPTP$/);
  await expect(tile(page, first)).toBeVisible();
  await page.getByTestId("transfer-panel").getByRole("button", { name: "Done" }).click();

  await page.getByRole("button", { name: "Copy", exact: true }).click();
  await expect(page.getByTestId("transfer-summary")).toHaveText("Nothing new to copy");
  await expect(page.getByTestId("transfer-panel")).toContainText("already in ~/Pictures/OpenPTP");
});

test("a disk without enough room is found out before anything is copied", async ({ page }) => {
  await open(page, "diskfull");
  await waitForGrid(page);
  await page.getByTestId("group-header").first().getByRole("checkbox").check();
  await page.getByTestId("copy-button").click();
  const panel = page.getByTestId("transfer-panel");
  await expect(panel).toContainText("Couldn't start the copy");
  await expect(panel).toContainText(/this needs [\d.]+ (MB|GB), and 60 MB is free/);
  expect(await mockState<string[]>(page, "savedPaths")).toEqual([]);

  await page.getByTestId("transfer-anyway").click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to ~\/Pictures\/OpenPTP$/, { timeout: 20_000 });
  await expect(panel).toContainText(/\d+ files failed, because the disk is full/);
});

test("cancel stops the transfer", async ({ page }) => {
  await page.getByTestId("group-header").first().getByRole("checkbox").check();
  await page.getByRole("button", { name: "Copy", exact: true }).click();
  const panel = page.getByTestId("transfer-panel");
  await expect(page.getByTestId("transfer-title")).toContainText("Copying");
  await panel.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByTestId("transfer-summary")).toBeVisible();
  await expect(panel).toContainText(/Cancelled/);
});

test("photos selected in the viewer move together", async ({ page }) => {
  const names = await tileNames(page);
  await tile(page, names[0]).dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  await expect(viewer.locator(".pv-title-name")).toHaveText(names[0]);
  await page.keyboard.press("s");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("s");
  await expect(viewer.getByTestId("viewer-selected-count")).toHaveText("2 selected");
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("selection-summary")).toContainText("2 photos selected");
  await page.getByTestId("move-button").click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Moved \d+ files to ~\/Pictures\/OpenPTP$/, { timeout: 15_000 });
  await expect(tile(page, names[0])).toHaveCount(0);
  await expect(tile(page, names[1])).toBeVisible();
  await expect(tile(page, names[2])).toHaveCount(0);
});
