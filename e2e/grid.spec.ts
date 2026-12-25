import { expect, test } from "@playwright/test";

import { open, primaryModifier, snap, tile, tileNames, waitForGrid } from "./helpers";

test.beforeEach(async ({ page }) => {
  await open(page);
  await waitForGrid(page);
});

test("filters by kind, with counts, and offers no marks besides the selection", async ({ page }) => {
  const video = page.getByTestId("kind-video");
  await expect(video).toContainText("Video3");
  await video.click();
  await expect(video).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByTestId("item-count")).toHaveText("3 of 150");
  await expect(page.getByTestId("tile")).toHaveCount(3);
  for (const name of await tileNames(page)) expect(["IMG_0203", "IMG_0142", "IMG_0090"]).toContain(name);

  const raw = page.getByTestId("kind-raw");
  const rawCount = Number((await raw.locator(".count").textContent()) ?? "0");
  await raw.click();
  await expect(page.getByTestId("item-count")).toHaveText(`${rawCount} of 150`);
  await expect(page.locator('[data-testid="tile"] .badge').first()).toHaveText("DNG");

  await page.getByTestId("kind-all").click();
  await expect(page.getByTestId("item-count")).toHaveText("150 items");
  // One way to choose photos: the tick.
  await expect(page.getByRole("group", { name: "Show marks" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^(Picked|Rejected|Unmarked)/ })).toHaveCount(0);
  await tile(page, "IMG_0220").click();
  for (const key of ["p", "x", "u"]) await page.keyboard.press(key);
  await expect(page.locator("[data-mark]")).toHaveCount(0);
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");
});

test("Shift+click selects a range in grid order, Cmd/Ctrl+click toggles", async ({ page }, testInfo) => {
  const names = await tileNames(page);
  await tile(page, names[1]).click();
  await tile(page, names[5]).click({ modifiers: ["Shift"] });
  const summary = page.getByTestId("selection-summary");
  await expect(summary).toContainText("5 photos selected");
  for (const n of names.slice(1, 6)) await expect(tile(page, n)).toHaveAttribute("aria-selected", "true");
  await expect(tile(page, names[0])).toHaveAttribute("aria-selected", "false");

  await tile(page, names[8]).click({ modifiers: [await primaryModifier(page)] });
  await expect(summary).toContainText("6 photos selected");
  await snap(page, testInfo, "selection");

  await page.getByRole("button", { name: "Clear" }).click();
  await expect(page.getByTestId("actionbar-hint")).toBeVisible();
});

test("selects a whole day from its header", async ({ page }) => {
  const header = page.getByTestId("group-header").first();
  await header.getByRole("checkbox").check();
  await expect(page.getByTestId("selection-summary")).toContainText(/\d+ photos and 1 video selected/);
  await expect(header).toContainText("selected");
  await header.getByRole("checkbox").uncheck();
  await expect(page.getByTestId("actionbar-hint")).toBeVisible();
});

test("keyboard: arrows move the selection, Shift extends, Esc clears", async ({ page }) => {
  const names = await tileNames(page);
  await tile(page, names[0]).click();
  await page.keyboard.press("ArrowRight");
  await expect(tile(page, names[1])).toHaveAttribute("aria-selected", "true");
  await expect(tile(page, names[1])).toBeFocused();
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Shift+ArrowRight");
  await expect(page.getByTestId("selection-summary")).toContainText("3 photos selected");
  for (const n of names.slice(1, 4)) await expect(tile(page, n)).toHaveAttribute("aria-selected", "true");

  await page.keyboard.press("ArrowDown");
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");

  await page.keyboard.press(`${await primaryModifier(page)}+a`);
  await expect(page.getByTestId("selection-summary")).toContainText("147 photos and 3 videos selected");
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("actionbar-hint")).toBeVisible();
});

test("tick photos, then delete them with a confirmation", async ({ page }, testInfo) => {
  const names = await tileNames(page);
  const victims = [names[0], names[2], names[5]];
  // The tick on each tile adds it to the selection.
  for (const n of victims) {
    await tile(page, n).hover();
    await tile(page, n).locator(".tile-check").click();
  }
  for (const n of victims) await expect(tile(page, n)).toHaveAttribute("aria-selected", "true");
  await expect(tile(page, names[1])).toHaveAttribute("aria-selected", "false");
  await expect(page.getByTestId("selection-summary")).toContainText("3 photos selected");

  await page.getByTestId("delete-button").click();
  const dialog = page.getByTestId("confirm-delete");
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading")).toHaveText(/^Delete 3 photos( \(\d+ files\))? from the camera\?$/);
  await expect(dialog).toContainText("This can't be undone.");
  await snap(page, testInfo, "delete-confirmation");
  await dialog.getByRole("button", { name: "Delete", exact: true }).click();

  await expect(page.getByTestId("toast").filter({ hasText: "Deleted 3 photos from the camera" })).toBeVisible();
  await expect(page.getByTestId("item-count")).toHaveText("147 items");
  for (const n of victims) await expect(tile(page, n)).toHaveCount(0);
  await expect(tile(page, names[1])).toBeVisible();
});

test("cancelling the confirmation keeps the photos", async ({ page }) => {
  const [first] = await tileNames(page);
  await tile(page, first).click();
  await page.keyboard.press("Delete");
  const dialog = page.getByTestId("confirm-delete");
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(tile(page, first)).toBeVisible();
  await expect(page.getByTestId("item-count")).toHaveText("150 items");
});

test("deleting a protected photo explains why it stayed", async ({ page }) => {
  await page.getByTestId("storage-65537").click();
  await expect(page.getByTestId("item-count")).toHaveText("30 items");
  await tile(page, "IMG_0083").click();
  await expect(tile(page, "IMG_0083").locator(".tile-lock")).toBeVisible();
  await page.getByTestId("delete-button").click();
  const dialog = page.getByTestId("confirm-delete");
  await expect(dialog).toContainText("protected on the camera");
  await dialog.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByTestId("toast").filter({ hasText: "Couldn't delete 1 file." })).toContainText("IMG_0083.JPG is protected on the camera.");
  await expect(tile(page, "IMG_0083")).toBeVisible();
});

test("copied photos are marked, and New shows only the others", async ({ page }, testInfo) => {
  await open(page, "copied");
  await waitForGrid(page);
  const newOnly = page.getByTestId("new-only");
  const [first, second] = await tileNames(page);
  await expect(tile(page, first).getByTestId("tile-copied")).toHaveCount(0);
  await newOnly.click();
  await expect(page.getByTestId("item-count")).toHaveText("30 of 150");
  await expect(page.getByTestId("tile-copied")).toHaveCount(0);

  await tile(page, first).click();
  await page.getByTestId("copy-button").click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to/);
  await expect(tile(page, first)).toHaveCount(0);
  await expect(page.getByTestId("item-count")).toHaveText("29 of 150");
  await expect(tile(page, second)).toHaveAttribute("aria-selected", "true");

  await newOnly.click();
  await expect(tile(page, first).getByTestId("tile-copied")).toBeVisible();
  await expect(tile(page, first)).toHaveAttribute("aria-label", /, copied$/);
  await expect(tile(page, second).getByTestId("tile-copied")).toHaveCount(0);
  await snap(page, testInfo, "copied-marks");
});

test("sorting and thumbnail size", async ({ page }) => {
  await page.getByRole("combobox", { name: "Sort order" }).selectOption("oldestFirst");
  await expect(page.getByTestId("group-header").first()).toContainText("Saturday 24 October 2026");
  await page.getByRole("combobox", { name: "Sort order" }).selectOption("name");
  await expect(page.getByTestId("group-header").first()).toContainText("Internal memory · DCIM/100MEDIA");

  const before = await tile(page, "IMG_0101").boundingBox();
  const slider = page.getByRole("slider", { name: "Thumbnail size" });
  await slider.focus();
  await page.keyboard.press("End");
  await expect(slider).toHaveValue("400");
  await expect.poll(async () => (await tile(page, "IMG_0101").boundingBox())?.width ?? 0).toBeGreaterThan((before?.width ?? 0) * 1.4);
});

test("stays fast and virtualised with 3,000 photos", async ({ page }) => {
  await open(page, "big");
  await waitForGrid(page);
  await expect(page.getByTestId("item-count")).toHaveText("3,000 items");
  expect(await page.getByTestId("tile").count()).toBeLessThan(250);
  await page.getByTestId("photo-grid").evaluate((el) => el.scrollTo({ top: el.scrollHeight }));
  await expect(page.getByTestId("group-header").filter({ hasText: "Friday 25 September 2026" })).toBeVisible();
  await expect(tile(page, "IMG_0101")).toBeVisible();
});
