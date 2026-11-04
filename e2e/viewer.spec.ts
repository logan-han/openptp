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
