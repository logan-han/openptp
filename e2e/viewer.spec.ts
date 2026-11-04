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
    for (const name of ["Info", "Pick", "Reject", "Copy to computer"]) {
      await viewer.getByRole("button", { name: new RegExp(`^${name}`) }).click();
      expect(await focusedElement(page), name).toBe("Photo viewer");
    }
    await page.keyboard.press("ArrowRight");
    await expect(viewer.locator(".pv-title-name")).toHaveText(second);
  });
});
