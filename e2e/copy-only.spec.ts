import { expect, test, type Page } from "@playwright/test";

import { mock, mockState, open, snap, tile, tileNames, waitForGrid } from "./helpers";

// A camera whose DeviceInfo leaves out DeleteObject only allows copying over USB (?mock=nodelete).

const NOTE_BODY =
  "It doesn't let computers delete or move photos over USB. Copy what you want to keep, then delete or format in the camera itself.";

const note = (page: Page) => page.getByTestId("copy-only-note");
const badge = (page: Page) => page.getByTestId("copy-only-badge");

test("a camera that only allows copying says so once, offers Copy alone, and copies", async ({ page }, testInfo) => {
  await open(page, "nodelete");
  await waitForGrid(page);

  // Once, when it connects: a note, not an error.
  await expect(badge(page)).toHaveText("Copy only");
  await expect(note(page)).toBeVisible();
  await expect(note(page)).toContainText("This camera only allows copying");
  await expect(note(page)).toContainText(NOTE_BODY);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByTestId("toast")).toHaveCount(0);
  await snap(page, testInfo, "copy-only");
  await note(page).getByRole("button", { name: "Got it" }).click();
  await expect(note(page)).toBeHidden();
  await expect(badge(page)).toHaveAttribute("title", `This camera only allows copying. ${NOTE_BODY}`);

  // Copy alone: Move and Delete aren't offered at all.
  const names = await tileNames(page);
  await tile(page, names[0]).click();
  const copy = page.getByRole("button", { name: "Copy", exact: true });
  await expect(copy).toBeVisible();
  await expect(page.getByTestId("move-button")).toHaveCount(0);
  await expect(page.getByTestId("delete-button")).toHaveCount(0);

  // Delete deletes nothing and asks nothing: it brings the note back, and Esc closes it first.
  const files = (await mockState<string[]>(page, "fileNames")).length;
  await page.keyboard.press("Delete");
  await expect(note(page)).toBeVisible();
  await expect(page.getByTestId("confirm-delete")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(note(page)).toBeHidden();
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");

  await copy.click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to ~\/Pictures\/OpenPTP$/);
  await page.getByTestId("transfer-panel").getByRole("button", { name: "Done" }).click();
  await expect(tile(page, names[0])).toBeVisible();
  expect(await mockState<string[]>(page, "fileNames")).toHaveLength(files);
  await expect(page.getByTestId("toast")).toHaveCount(0);

  // The viewer keeps Copy, Select and Crop; Delete says where to delete instead.
  await tile(page, names[1]).dblclick();
  const viewer = page.getByRole("dialog", { name: "Photo viewer" });
  await expect(viewer.getByRole("button", { name: "Copy to computer" })).toBeVisible();
  await expect(viewer.getByRole("button", { name: "Select", exact: true })).toBeVisible();
  await expect(viewer.getByRole("button", { name: /^(Move to computer|Delete from camera)/ })).toHaveCount(0);
  await page.keyboard.press("Delete");
  await expect(viewer.getByRole("status").filter({ hasText: "This camera only allows copying. Delete photos in the camera itself." })).toBeVisible();
  await expect(page.getByTestId("confirm-delete")).toHaveCount(0);

  // Cropping saves a copy and never offers to delete the original.
  await page.keyboard.press("c");
  await expect(page.getByRole("dialog", { name: `Crop ${names[1]}` })).toBeVisible();
  await expect(page.getByText("Delete the original from the camera after saving")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(viewer).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(viewer).toBeHidden();

  // The shortcuts leave out deleting.
  await page.keyboard.press("?");
  const shortcuts = page.getByTestId("shortcuts-dialog");
  await expect(shortcuts).toContainText("Select or deselect the photo");
  await expect(shortcuts).not.toContainText("Delete");
  await page.keyboard.press("Escape");
  await expect(shortcuts).toBeHidden();

  // Next time the note stays away, and the badge still brings it up.
  await page.reload();
  await waitForGrid(page);
  await expect(badge(page)).toBeVisible();
  await expect(note(page)).toHaveCount(0);
  await badge(page).click();
  await expect(note(page)).toBeVisible();
  await badge(page).click();
  await expect(note(page)).toBeHidden();
});

test("the copy-only note shows once for each camera", async ({ page }) => {
  await open(page, "nodelete");
  await waitForGrid(page);
  await note(page).getByRole("button", { name: "Got it" }).click();
  await page.getByRole("button", { name: "Disconnect" }).click();

  // A second camera, with no serial, is told apart by its model.
  await mock(page, "plug", "other");
  await page.getByRole("button", { name: "Connect to Camera (1d6b:0104)" }).click();
  await waitForGrid(page);
  await expect(note(page)).toBeVisible();
  await note(page).getByRole("button", { name: "Got it" }).click();
  await page.getByRole("button", { name: "Disconnect" }).click();

  await page.getByRole("button", { name: "Connect to Example Camera X1" }).click();
  await waitForGrid(page);
  await expect(badge(page)).toBeVisible();
  await expect(note(page)).toHaveCount(0);
});

test("a camera that can delete shows no Copy only badge or note", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  await expect(page.getByTestId("camera-name")).toHaveText("Example Camera X1");
  await expect(badge(page)).toHaveCount(0);
  await expect(note(page)).toHaveCount(0);
  await tile(page, (await tileNames(page))[0]).click();
  await expect(page.getByTestId("move-button")).toBeVisible();
  await expect(page.getByTestId("delete-button")).toBeVisible();
});
