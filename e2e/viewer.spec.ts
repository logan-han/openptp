import { expect, test, type Page } from "@playwright/test";

import { focusedElement, mockState, open, tile, tileNames, waitForGrid } from "./helpers";

test.beforeEach(async ({ page }) => {
  await open(page);
  await waitForGrid(page);
});

test("the viewer steps through photos, crops one and saves the crop", async ({ page }) => {
  const [first, second] = await tileNames(page);
  await tile(page, first).dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  await expect(viewer).toBeVisible();
  await expect(viewer.locator(".pv-title-name")).toHaveText(first);
  await page.keyboard.press("ArrowRight");
  await expect(viewer.locator(".pv-title-name")).toHaveText(second);

  await page.keyboard.press("c");
  const editor = page.getByRole("dialog", { name: `Crop ${second}` });
  await expect(editor).toBeVisible();
  // The readout comes from the size the backend crops from.
  await expect(editor.locator(".pv-crop-size")).toHaveText(/^\d{1,2},\d{3} x \d{1,2},\d{3} px$/);
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("toast").filter({ hasText: `Saved ${second}_crop.jpg` })).toBeVisible();
  await expect
    .poll(() => mockState<string[]>(page, "savedPaths"))
    .toContainEqual(expect.stringMatching(new RegExp(`/${second}_crop\\.jpg$`)));

  // Back in the viewer after saving; Esc closes it and the grid selects the photo shown.
  await expect(viewer).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(viewer).toBeHidden();
  await expect(tile(page, second)).toHaveAttribute("aria-selected", "true");
});

test("zooming shows every pixel of the photo", async ({ page }) => {
  const [first] = await tileNames(page);
  await tile(page, first).dblclick();
  const zoom = page.getByTestId("viewer-zoom");
  await expect(zoom).toBeEnabled();
  await expect(page.getByTestId("viewer-full")).toHaveCount(0);
  await zoom.click();

  const full = page.getByTestId("viewer-full");
  await expect(full).toHaveAttribute("data-shown");
  const shown = await full.evaluate((img: HTMLImageElement) => ({
    photo: img.naturalWidth,
    screen: img.getBoundingClientRect().width * window.devicePixelRatio,
  }));
  expect(shown.photo).toBeGreaterThan(3200);
  expect(Math.round(shown.screen)).toBe(shown.photo);
  await zoom.click();
  await expect(full).not.toHaveAttribute("data-shown");
});

test("select the bad shots while flicking through, close the viewer and delete them together", async ({ page }) => {
  const names = await tileNames(page);
  await tile(page, names[0]).dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  const select = viewer.getByRole("button", { name: "Select", exact: true });
  await expect(viewer.locator(".pv-title-name")).toHaveText(names[0]);
  // The photo double-clicked to open the viewer isn't selected just for that.
  await expect(select).toHaveAttribute("aria-pressed", "false");

  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("s");
  await expect(select).toHaveAttribute("aria-pressed", "true");
  await expect(viewer.getByTestId("viewer-selected-badge")).toHaveText("Selected");
  await expect(viewer.getByTestId("viewer-selected-count")).toHaveText("1 selected");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(select).toHaveAttribute("aria-pressed", "false");
  await expect(viewer.getByTestId("viewer-selected-badge")).toHaveCount(0);
  await select.click();
  await expect(viewer.getByTestId("viewer-selected-count")).toHaveText("2 selected");
  // A change of mind: S again takes it out, and back in.
  await page.keyboard.press("s");
  await expect(viewer.getByTestId("viewer-selected-count")).toHaveText("1 selected");
  await page.keyboard.press("s");
  await page.keyboard.press("ArrowRight");
  await expect(viewer.locator(".pv-title-name")).toHaveText(names[4]);

  // Closed, the grid shows what was selected and keeps the place.
  await page.keyboard.press("Escape");
  await expect(viewer).toBeHidden();
  await expect(page.getByTestId("selection-summary")).toContainText("2 photos selected");
  for (const n of [names[1], names[3]]) await expect(tile(page, n)).toHaveAttribute("aria-selected", "true");
  for (const n of [names[0], names[2], names[4]]) await expect(tile(page, n)).toHaveAttribute("aria-selected", "false");
  await expect(tile(page, names[4])).toBeFocused();

  await page.keyboard.press("Delete");
  const dialog = page.getByTestId("confirm-delete");
  await expect(dialog.getByRole("heading")).toHaveText(/^Delete 2 photos( \(\d+ files\))? from the camera\?$/);
  await dialog.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByTestId("toast").filter({ hasText: "Deleted 2 photos from the camera" })).toBeVisible();
  for (const n of [names[1], names[3]]) await expect(tile(page, n)).toHaveCount(0);
  for (const n of [names[0], names[2], names[4]]) await expect(tile(page, n)).toBeVisible();
});

test("focal-length crops scale from the photo's own focal length", async ({ page }) => {
  // The second photo was taken at 28 mm (35 mm equivalent), 6,000 x 4,000 px.
  const [, second] = await tileNames(page);
  await tile(page, second).dblclick();
  await expect(page.getByRole("dialog", { name: "Photo viewer" })).toBeVisible();
  await page.keyboard.press("c");
  const editor = page.getByRole("dialog", { name: `Crop ${second}` });
  const presets = editor.getByRole("group", { name: "Aspect ratio" });
  // Longer than 28 mm and at most four times it, so no 135 mm. (A browser counts the tooltip
  // in a button's name, so the names only start with the label.)
  await expect(presets.getByRole("button", { name: /^\d+ mm\b/ })).toHaveText(["35 mm", "50 mm", "85 mm"]);
  const fifty = presets.getByRole("button", { name: /^50 mm\b/ });
  await expect(fifty).toHaveAttribute("data-tip", "Frame as a 50 mm lens would (from 28 mm)");
  await fifty.click();
  await expect(fifty).toHaveAttribute("aria-pressed", "true");
  // 28 / 50 of each side.
  await expect(editor.locator(".pv-crop-size")).toHaveText("3,360 x 2,240 px");
});

test.describe("Space in the viewer", () => {
  const viewerOf = (page: Page) => page.getByRole("dialog", { name: "Photo viewer" });

  test("after a click on Delete, Space closes the viewer instead of deleting the next photo", async ({ page }) => {
    const before = (await mockState<string[]>(page, "fileNames")).length;
    const [first, second, third] = await tileNames(page);
    await tile(page, first).dblclick();
    const viewer = viewerOf(page);
    await expect(viewer.locator(".pv-title-name")).toHaveText(first);

    // Confirm the first delete with "Don't ask again", so the next one goes straight through.
    await viewer.getByRole("button", { name: /^Delete from camera/ }).click();
    const confirm = page.getByTestId("confirm-delete");
    await confirm.getByLabel("Don't ask again").check();
    await confirm.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(viewer.locator(".pv-title-name")).toHaveText(second);
    expect(await focusedElement(page)).toBe("Photo viewer");

    await viewer.getByRole("button", { name: /^Delete from camera/ }).click();
    await expect(viewer.locator(".pv-title-name")).toHaveText(third);
    await expect.poll(async () => (await mockState<string[]>(page, "fileNames")).length).toBe(before - 2);
    expect(await focusedElement(page)).toBe("Photo viewer");

    await page.keyboard.press(" ");
    await expect(viewer).toBeHidden();
    await page.waitForTimeout(300);
    expect((await mockState<string[]>(page, "fileNames")).length).toBe(before - 2);
  });

  test("after a confirmed delete, Space closes the viewer and never asks to delete again", async ({ page }) => {
    const before = (await mockState<string[]>(page, "fileNames")).length;
    const [first, second] = await tileNames(page);
    await tile(page, first).dblclick();
    const viewer = viewerOf(page);
    await viewer.getByRole("button", { name: /^Delete from camera/ }).click();
    const confirm = page.getByTestId("confirm-delete");
    await confirm.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(viewer.locator(".pv-title-name")).toHaveText(second);

    await page.keyboard.press(" ");
    await expect(viewer).toBeHidden();
    await expect(confirm).toHaveCount(0);
    await page.keyboard.press(" ");
    await page.waitForTimeout(300);
    await expect(confirm).toHaveCount(0);
    expect((await mockState<string[]>(page, "fileNames")).length).toBe(before - 1);
  });

  test("never presses Delete or Move, even when Tab reaches them", async ({ page }) => {
    const before = (await mockState<string[]>(page, "fileNames")).length;
    const [first] = await tileNames(page);
    for (const name of ["Delete from camera", "Move to computer"]) {
      await tile(page, first).dblclick();
      const viewer = viewerOf(page);
      await expect(viewer.locator(".pv-title-name")).toHaveText(first);
      await viewer.getByRole("button", { name: new RegExp(`^${name}`) }).focus();
      await page.keyboard.press(" ");
      await expect(viewer).toBeHidden();
      await expect(page.getByTestId("confirm-delete")).toHaveCount(0);
      await expect(page.getByTestId("transfer-panel")).toHaveCount(0);
    }
    expect((await mockState<string[]>(page, "fileNames")).length).toBe(before);
  });

  test("the delete confirmation isn't confirmed by Space, only by Enter or a click", async ({ page }) => {
    const before = (await mockState<string[]>(page, "fileNames")).length;
    const [first, second] = await tileNames(page);
    await tile(page, first).dblclick();
    await page.keyboard.press("Delete");
    const confirm = page.getByTestId("confirm-delete");
    await expect(confirm.getByRole("button", { name: "Delete", exact: true })).toBeFocused();
    await page.keyboard.press(" ");
    await page.waitForTimeout(300);
    await expect(confirm).toBeVisible();
    expect((await mockState<string[]>(page, "fileNames")).length).toBe(before);
    await page.keyboard.press("Enter");
    await expect(confirm).toBeHidden();
    await expect(viewerOf(page).locator(".pv-title-name")).toHaveText(second);
    await expect.poll(async () => (await mockState<string[]>(page, "fileNames")).length).toBe(before - 1);
  });

  test("toolbar clicks leave the keys with the viewer", async ({ page }) => {
    const [first, second] = await tileNames(page);
    await tile(page, first).dblclick();
    const viewer = viewerOf(page);
    for (const name of ["Info", "Select", "Copy to computer"]) {
      await viewer.getByRole("button", { name: new RegExp(`^${name}`) }).click();
      expect(await focusedElement(page), name).toBe("Photo viewer");
    }
    await page.keyboard.press("ArrowRight");
    await expect(viewer.locator(".pv-title-name")).toHaveText(second);
  });
});
