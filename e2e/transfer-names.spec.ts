import { expect, test } from "@playwright/test";

import { mock, mockState, open, primaryModifier, tile, tileNames, waitForGrid } from "./helpers";

test("copying a reused card again keeps both photos and says where the new ones went", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  // One folder for everything, so the new photos meet the old ones' names.
  await page.keyboard.press(`${await primaryModifier(page)}+,`);
  const dialog = page.getByTestId("settings-dialog");
  await expect(page.getByTestId("settings-destination")).toHaveText("~/Pictures/OpenPTP");
  await dialog.getByRole("combobox", { name: "Folder layout" }).selectOption("flat");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("destination-chip")).toContainText("All in one folder");

  // The mock camera's SD card, storage 0x00010001.
  const sdCard = page.getByTestId("storage-65537");
  const panel = page.getByTestId("transfer-panel");
  await sdCard.click();
  const [first] = await tileNames(page);
  const copy = async () => {
    await tile(page, first).click();
    await page.getByRole("button", { name: "Copy", exact: true }).click();
    await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to ~\/Pictures\/OpenPTP$/);
  };
  await copy();
  await expect(panel.locator(".transfer-details")).toHaveCount(0);
  await panel.getByRole("button", { name: "Done" }).click();

  // Formatted in the camera and shot again: the same names, other photos.
  await mock(page, "unplug");
  await expect(page.getByTestId("connect-screen")).toBeVisible();
  await mock(page, "reuseCard");
  await mock(page, "plug");
  await waitForGrid(page);
  await sdCard.click();
  await copy();
  await expect(panel.locator(".transfer-details")).toContainText(
    new RegExp(`had the same name as (a different one|different ones) already in the folder, so (it was|they were) saved as ${first}-1\\.`),
  );
  const saved = await mockState<string[]>(page, "savedPaths");
  expect(saved.some((p) => new RegExp(`/Pictures/OpenPTP/${first}\\.(JPG|DNG)$`).test(p))).toBe(true);
  expect(saved.some((p) => new RegExp(`/Pictures/OpenPTP/${first}-1\\.(JPG|DNG)$`).test(p))).toBe(true);
});
