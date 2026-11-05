import { expect, test, type Page } from "@playwright/test";

import { open, primaryModifier, snap, tile, tileNames, waitForGrid } from "./helpers";

test("cameras that can't delete over USB disable Move and Delete and explain why", async ({ page }, testInfo) => {
  await open(page, "nodelete");
  await waitForGrid(page);
  const names = await tileNames(page);
  await tile(page, names[0]).click();
  const move = page.getByTestId("move-button");
  const del = page.getByTestId("delete-button");
  await expect(move).toHaveAttribute("aria-disabled", "true");
  await expect(del).toHaveAttribute("aria-disabled", "true");
  await expect(move).toHaveAttribute("title", /can't delete files over USB/);
  await expect(del).toHaveAttribute("title", /can't delete files over USB/);
  await expect(page.getByRole("button", { name: "Copy", exact: true })).toBeEnabled();
  await snap(page, testInfo, "no-delete");

  // aria-disabled keeps the explanation reachable; clicking it does nothing.
  await del.click({ force: true });
  await expect(page.getByTestId("confirm-delete")).toHaveCount(0);

  // The viewer leaves out what the camera can't do, and keeps Copy and Select.
  await tile(page, names[1]).dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  await expect(viewer.getByRole("button", { name: "Copy to computer" })).toBeVisible();
  await expect(viewer.getByRole("button", { name: "Select", exact: true })).toBeVisible();
  await expect(viewer.getByRole("button", { name: /^(Move to computer|Delete from camera)/ })).toHaveCount(0);
  await page.keyboard.press("Escape");

  await tile(page, names[1]).click();
  await page.keyboard.press("Delete");
  await expect(page.getByTestId("toast").filter({ hasText: "This camera can't delete files over USB." })).toBeVisible();
});

test("settings save and apply", async ({ page }, testInfo) => {
  await open(page);
  await waitForGrid(page);
  await page.keyboard.press(`${await primaryModifier(page)}+,`);
  const dialog = page.getByTestId("settings-dialog");
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("settings-destination")).toHaveText("~/Pictures/OpenPTP");
  await snap(page, testInfo, "settings");

  await dialog.getByRole("combobox", { name: "Folder layout" }).selectOption("flat");
  await expect(dialog).toContainText("For example ~/Pictures/OpenPTP/IMG_1234.JPG");
  await dialog.getByRole("radio", { name: /Keep both/ }).check();
  await dialog.getByRole("button", { name: "Light" }).click();
  await dialog.getByRole("checkbox", { name: /Ask before deleting/ }).uncheck();
  await dialog.getByRole("button", { name: "Choose…" }).click();
  await expect(page.getByTestId("settings-destination")).toHaveText("~/Pictures/Camera Imports");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toBeHidden();

  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await expect(page.getByTestId("destination-chip")).toContainText("~/Pictures/Camera Imports");
  await expect(page.getByTestId("destination-chip")).toContainText("All in one folder");
  await snap(page, testInfo, "main-grid-light");

  // Persisted: reopening shows the saved values.
  await page.getByRole("button", { name: "Settings" }).click();
  await expect(dialog.getByRole("combobox", { name: "Folder layout" })).toHaveValue("flat");
  await expect(dialog.getByRole("radio", { name: /Keep both/ })).toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: /Ask before deleting/ })).not.toBeChecked();
  await dialog.getByRole("button", { name: "Cancel" }).click();

  // With confirmation off, Delete goes straight through.
  const [first] = await tileNames(page);
  await tile(page, first).click();
  await page.keyboard.press("Delete");
  await expect(page.getByTestId("confirm-delete")).toHaveCount(0);
  await expect(page.getByTestId("toast").filter({ hasText: /^Deleted/ })).toBeVisible();
});

/** Open Settings once the stored settings have loaded (the form starts again when they arrive). */
async function openSettings(page: Page) {
  await page.getByRole("button", { name: "Settings" }).click();
  await expect(page.getByTestId("settings-destination")).toHaveText("~/Pictures/OpenPTP");
  return page.getByTestId("settings-dialog");
}

test("the cache limit must be a whole number of MB", async ({ page }) => {
  await open(page, "nocamera");
  const dialog = await openSettings(page);
  const limit = dialog.getByRole("spinbutton", { name: "Keep up to" });
  await limit.fill("1000.5");
  await expect(dialog).toContainText("Use a whole number of MB.");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  // A whole number that isn't a step of the field still saves, with Enter too.
  await limit.fill("1000");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeEnabled();
  await limit.press("Enter");
  await expect(dialog).toBeHidden();
  await openSettings(page);
  await expect(dialog.getByRole("spinbutton", { name: "Keep up to" })).toHaveValue("1000");
  await expect(page.getByTestId("toast").filter({ hasText: "Couldn't save your settings." })).toHaveCount(0);
});

test("settings validate before saving", async ({ page }) => {
  await open(page, "nocamera");
  const dialog = await openSettings(page);
  const suffix = dialog.getByRole("textbox", { name: "File name suffix" });
  await suffix.fill("");
  await expect(dialog).toContainText("The suffix can't be empty.");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await suffix.fill("-edit");
  await expect(dialog).toContainText("Crops are saved as IMG_1234-edit.jpg");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeEnabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
});

test("turning pairing off shows RAW and JPEG files separately", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("checkbox", { name: /Show RAW \+ JPEG pairs as one photo/ }).uncheck();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByTestId("kind-pair")).toBeDisabled();
  await expect.poll(async () => Number((await page.getByTestId("item-count").textContent())?.replace(/\D/g, ""))).toBeGreaterThan(150);
});

test("diagnostics show the camera and the log", async ({ page }, testInfo) => {
  await open(page);
  await waitForGrid(page);
  await page.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("button", { name: "Diagnostics…" }).click();
  const dialog = page.getByTestId("diagnostics-dialog");
  await expect(dialog).toContainText("Example Camera X1");
  await expect(dialog).toContainText("1.11");
  await expect(dialog).toContainText("0128763");
  await expect(dialog).toContainText("0x100B");
  await expect(dialog).toContainText("Internal memory (0x00080001)");
  await expect(page.getByTestId("diag-log")).toContainText("openptp_core::catalog");
  await expect(dialog.getByRole("button", { name: "Copy diagnostics" })).toBeEnabled();
  await snap(page, testInfo, "diagnostics");
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(dialog).toBeHidden();
});

test("? shows the keyboard shortcuts", async ({ page }, testInfo) => {
  await open(page);
  await waitForGrid(page);
  await page.keyboard.press("?");
  const dialog = page.getByTestId("shortcuts-dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText("Extend the selection");
  await expect(dialog).toContainText("Delete from the camera (asks first)");
  await expect(dialog).toContainText("Select or deselect the photo");
  await expect(dialog).toContainText("Close the viewer");
  await expect(dialog).toContainText("Swap portrait and landscape");
  await expect(dialog).not.toContainText(/\b(Pick|Reject|mark)\b/);
  await snap(page, testInfo, "shortcuts");
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  // Shortcuts are back once the overlay closes.
  await tile(page, (await tileNames(page))[0]).click();
  await page.keyboard.press("Delete");
  await expect(page.getByTestId("confirm-delete")).toBeVisible();
  await page.keyboard.press("Escape");
});
