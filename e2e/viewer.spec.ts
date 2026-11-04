import { expect, test } from "@playwright/test";

import { mockState, open, tile, tileNames, waitForGrid } from "./helpers";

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
