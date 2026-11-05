import { expect, test, type Locator, type Page } from "@playwright/test";

import { mockState, open, tile, tileNames, waitForGrid } from "./helpers";

// The shell (grid, dialogs, toasts, transfer card) and the full-screen viewer working together.

test.beforeEach(async ({ page }) => {
  await open(page);
  await waitForGrid(page);
});

const viewer = (page: Page) => page.getByRole("dialog", { name: /^(Photo viewer|Crop .+)$/ });
const shownName = (page: Page) => page.locator(".pv-title-name");

async function openViewerOn(page: Page, name: string): Promise<void> {
  await tile(page, name).dblclick();
  await expect(viewer(page)).toBeVisible();
  await expect(shownName(page)).toHaveText(name);
}

/** True when a click in the middle of `target` would land on it (nothing stacked above it). */
async function isOnTop(target: Locator): Promise<boolean> {
  return target.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return hit !== null && (hit === el || el.contains(hit));
  });
}

/** The floating card ends above the viewer's filmstrip instead of covering it. */
async function expectClearOfFilmstrip(page: Page, card: Locator): Promise<void> {
  const box = await card.boundingBox();
  const strip = await page.getByRole("navigation", { name: "Filmstrip" }).boundingBox();
  expect(box && strip).toBeTruthy();
  expect(box!.y + box!.height).toBeLessThanOrEqual(strip!.y);
}

test("Delete in the viewer confirms above it, then shows the next photo", async ({ page }) => {
  const names = await tileNames(page);
  await openViewerOn(page, names[1]);

  await page.keyboard.press("Delete");
  const dialog = page.getByTestId("confirm-delete");
  await expect(dialog).toBeVisible();
  expect(await isOnTop(dialog.getByRole("button", { name: "Delete", exact: true }))).toBe(true);

  // Esc closes the confirmation only.
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(shownName(page)).toHaveText(names[1]);

  await page.keyboard.press("Delete");
  await dialog.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(shownName(page)).toHaveText(names[2]);
  const toast = page.getByTestId("toast").filter({ hasText: "Deleted 1 photo from the camera" });
  await expect(toast).toBeVisible();
  expect(await isOnTop(toast)).toBe(true);
  await expectClearOfFilmstrip(page, toast);

  // The viewer still has the keys, and the grid never saw them.
  await page.keyboard.press("ArrowRight");
  await expect(shownName(page)).toHaveText(names[3]);
  await page.keyboard.press("Escape");
  await expect(viewer(page)).toBeHidden();
  await expect(tile(page, names[1])).toHaveCount(0);
  await expect(tile(page, names[3])).toHaveAttribute("aria-selected", "true");
  await expect(tile(page, names[3])).toBeFocused();
});

test("the crop-saved toast sits above the viewer, works, and leaves the viewer its keys", async ({ page }) => {
  const names = await tileNames(page);
  await openViewerOn(page, names[1]);
  await page.keyboard.press("c");
  await expect(viewer(page)).toHaveAttribute("data-mode", "crop");
  await page.keyboard.press("Enter");

  const toast = page.getByTestId("toast").filter({ hasText: `Saved ${names[1]}_crop.jpg` });
  await expect(toast).toBeVisible();
  await expect(viewer(page)).toHaveAttribute("data-mode", "view");
  await expectClearOfFilmstrip(page, toast);
  const reveal = toast.getByRole("button", { name: /^(Show in Finder|Open folder)$/ });
  expect(await isOnTop(reveal)).toBe(true);
  // The action reads as a link-like accent button, not a dim ghost one.
  const [actionColour, accent] = await reveal.evaluate((el) => {
    const probe = document.createElement("span");
    probe.style.color = "var(--accent)";
    document.body.append(probe);
    const colours = [getComputedStyle(el).color, getComputedStyle(probe).color];
    probe.remove();
    return colours;
  });
  expect(actionColour).toBe(accent);

  await reveal.click();
  await expect(toast).toBeHidden();
  await expect
    .poll(() => mockState<string[]>(page, "revealedPaths"))
    .toContainEqual(expect.stringMatching(new RegExp(`/${names[1]}_crop\\.jpg$`)));

  // Clicking the toast took the focus out of the viewer; its keys still work.
  await page.keyboard.press("ArrowRight");
  await expect(shownName(page)).toHaveText(names[2]);
  await page.keyboard.press("Escape");
  await expect(viewer(page)).toBeHidden();
});

test("the transfer card floats above the viewer and the viewer keeps its keys after it", async ({ page }) => {
  const names = await tileNames(page);
  await openViewerOn(page, names[1]);
  await page.getByRole("button", { name: "Copy to computer" }).click();

  const panel = page.getByTestId("transfer-panel");
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Copied \d+ files? to ~\/Pictures\/OpenPTP$/);
  await expectClearOfFilmstrip(page, panel);
  // Clicking the card itself, then closing it, leaves nothing focused in the viewer.
  await page.getByTestId("transfer-summary").click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(panel).toBeHidden();

  await page.keyboard.press("ArrowRight");
  await expect(shownName(page)).toHaveText(names[2]);
  await page.keyboard.press("s");
  await expect(page.getByTestId("viewer-selected-badge")).toHaveText("Selected");
  // Space closes the viewer, as it opened it (Quick Look).
  await page.keyboard.press(" ");
  await expect(viewer(page)).toBeHidden();
  await expect(tile(page, names[2])).toHaveAttribute("aria-selected", "true");
  await expect(tile(page, names[1])).toHaveAttribute("aria-selected", "false");
  await expect(page.getByTestId("selection-summary")).toContainText("1 photo selected");

  // And Space opens it again on the same photo, still selected.
  await page.keyboard.press(" ");
  await expect(viewer(page)).toBeVisible();
  await expect(shownName(page)).toHaveText(names[2]);
  await expect(viewer(page).getByRole("button", { name: "Select", exact: true })).toHaveAttribute("aria-pressed", "true");
});
