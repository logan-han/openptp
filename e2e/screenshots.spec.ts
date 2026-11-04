import { expect, test, type Page } from "@playwright/test";

import { open, tile, tileNames, waitForGrid } from "./helpers";

// The README screenshots (docs/images/*.png), taken from the in-browser mock backend. Not part
// of `pnpm e2e`: `pnpm screenshots` runs this file in WebKit, then shrinks the files with
// scripts/optimise-png.mjs.

const OUT = "docs/images";

// A macOS user agent, so the shortcuts, "Show in Finder" and the title bar room for the
// traffic lights come out the same on any machine.
const MAC_USER_AGENT =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

test.use({
  viewport: { width: 1440, height: 900 },
  deviceScaleFactor: 2,
  colorScheme: "dark",
  userAgent: MAC_USER_AGENT,
});

test.skip(({ browserName }) => browserName !== "webkit", "Tauri renders with WebKit, so the screenshots do too");

/** Wait for fonts, every visible thumbnail and the viewer's preview, then let a frame pass. */
async function settle(page: Page): Promise<void> {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.waitForFunction(() => {
    const visible = [...document.querySelectorAll<HTMLElement>('[data-testid="tile"], .pv-strip-thumb')].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.bottom > 0 && r.top < window.innerHeight && r.right > 0 && r.left < window.innerWidth;
    });
    const thumbsDone = visible.every((el) => {
      const img = el.querySelector("img");
      return img ? img.complete && img.naturalWidth > 0 : el.querySelector(".thumb-fallback, .pv-strip-placeholder") !== null;
    });
    const preview = document.querySelector(".pv-preview, .pv-crop-img:not(.pv-crop-img--thumb)");
    return thumbsDone && (!preview || preview.hasAttribute("data-loaded"));
  });
  // Nothing hovered, nothing ringed by keyboard focus.
  await page.mouse.move(0, 0);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

async function shoot(page: Page, name: string): Promise<void> {
  await settle(page);
  await page.screenshot({ path: `${OUT}/${name}.png`, animations: "disabled", caret: "hide" });
}

test("grid", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  const names = await tileNames(page);
  for (const [name, key] of [
    [names[1], "p"],
    [names[3], "x"],
    [names[6], "p"],
    [names[13], "p"],
  ] as const) {
    await tile(page, name).click();
    await page.keyboard.press(key);
  }
  await tile(page, names[9]).click();
  await tile(page, names[11]).click({ modifiers: ["Shift"] });
  await expect(page.getByTestId("selection-summary")).toContainText("3 photos selected");
  await shoot(page, "grid");
});

test("viewer", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  const [, name] = await tileNames(page);
  await tile(page, name).dblclick();
  await expect(page.locator(".pv-preview[data-loaded]")).toBeVisible();
  await page.keyboard.press("p");
  await page.keyboard.press("i");
  await expect(page.locator(".pv-exposure")).toBeVisible();
  await expect(page.locator(".pv-info-status")).toHaveCount(0);
  await shoot(page, "viewer");
});

test("crop", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  const [, name] = await tileNames(page);
  await tile(page, name).dblclick();
  await expect(page.locator(".pv-preview[data-loaded]")).toBeVisible();
  await page.keyboard.press("c");
  await expect(page.locator(".pv-crop-img[data-loaded]")).toBeVisible();
  // That photo was taken at 28 mm. A preset's name starts with its label, then its tooltip
  // ("Frame as a 35 mm lens would (from 28 mm)"), so match the start only.
  const preset = page.getByRole("button", { name: /^35 mm\b/ });
  await preset.click();
  await expect(preset).toHaveAttribute("aria-pressed", "true");
  await shoot(page, "crop");
});

test("transfer", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  // The SD card holds a protected photo: Move copies it and explains why it stayed.
  await page.getByTestId("storage-65537").click();
  await tile(page, "IMG_0083").click();
  await tile(page, "IMG_0081").click({ modifiers: ["Shift"] });
  await expect(page.getByTestId("selection-summary")).toContainText("3 photos selected");
  await page.getByTestId("move-button").click();
  await expect(page.getByTestId("transfer-summary")).toHaveText(/^Moved \d+ files to ~\/Pictures\/OpenPTP$/, { timeout: 20_000 });
  await page.getByTestId("transfer-panel").getByRole("button", { name: "Show the problem" }).click();
  await expect(page.getByTestId("failure-list")).toBeVisible();
  await shoot(page, "transfer");
});

test("connect", async ({ page }) => {
  // macOS's Image Capture service holds the camera, as it does at every plug-in.
  await open(page, "exclusive");
  await expect(page.getByTestId("connect-error-exclusive")).toBeVisible();
  await shoot(page, "connect");
});
