import { expect, test, type Page } from "@playwright/test";

import { mockState, open, primaryModifier, snap, waitForGrid } from "./helpers";

/** Where the app remembers its last check for updates (UPDATE_CHECK_KEY in src/store/logic/updates.ts). */
const LAST_CHECK_KEY = "openptp.updates.lastCheck";
const DAY_MS = 24 * 60 * 60 * 1000;

async function openAbout(page: Page) {
  await page.getByRole("button", { name: "Settings" }).click();
  const about = page.getByTestId("about-section");
  await about.scrollIntoViewIfNeeded();
  await expect(page.getByTestId("about-version")).toHaveText(/^OpenPTP \d+\.\d+\.\d+/);
  return about;
}

/** Record every headline the update prompt shows, so short-lived ones can be checked afterwards. */
async function recordPromptTitles(page: Page) {
  await page.evaluate(() => {
    const seen: string[] = [];
    (window as unknown as { __updateTitles: string[] }).__updateTitles = seen;
    const note = () => {
      const title = document.querySelector('[data-testid="update-prompt"] [data-testid="update-title"]')?.textContent;
      if (title && seen.at(-1) !== title) seen.push(title);
    };
    note();
    new MutationObserver(note).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
}

test("the daily check offers a newer version, which downloads, installs and restarts OpenPTP", async ({ page }, testInfo) => {
  await open(page, "update");
  await waitForGrid(page);
  const prompt = page.getByTestId("update-prompt");
  await expect(prompt).toBeVisible();
  const title = prompt.getByTestId("update-title");
  await expect(title).toHaveText(/^OpenPTP (\d+\.\d+\.\d+) is available$/);
  const version = /^OpenPTP (\S+) is available$/.exec((await title.textContent()) ?? "")![1];
  await expect(prompt.getByTestId("update-notes")).toContainText("Thumbnails load faster");
  expect(await mockState<number>(page, "updateChecks")).toBe(1);
  await snap(page, testInfo, "update-available");

  await recordPromptTitles(page);
  await prompt.getByRole("button", { name: "Update", exact: true }).click();
  await expect(title).toHaveText("Restarting OpenPTP…");
  await expect.poll(() => mockState<number>(page, "relaunchCount")).toBe(1);
  const titles = await page.evaluate(() => (window as unknown as { __updateTitles: string[] }).__updateTitles);
  expect(titles).toEqual([
    `OpenPTP ${version} is available`,
    `Downloading OpenPTP ${version}…`,
    `Installing OpenPTP ${version}…`,
    "Restarting OpenPTP…",
  ]);
  // Restarting can't be put off.
  await expect(prompt.getByRole("button")).toHaveCount(0);
});

test("Later puts the update off, and OpenPTP checks again only the next day", async ({ page }) => {
  await open(page, "update");
  const prompt = page.getByTestId("update-prompt");
  await expect(prompt).toBeVisible();
  await prompt.getByRole("button", { name: "Later" }).click();
  await expect(prompt).toBeHidden();

  // Opening OpenPTP again the same day doesn't check.
  await page.reload();
  await waitForGrid(page);
  await page.waitForTimeout(3000);
  expect(await mockState<number>(page, "updateChecks")).toBe(0);
  await expect(prompt).toHaveCount(0);

  // Settings checks whenever asked, and offers the update there.
  const about = await openAbout(page);
  await about.getByRole("button", { name: "Check for updates" }).click();
  await expect(about.getByTestId("update-title")).toHaveText(/^OpenPTP \d+\.\d+\.\d+ is available$/);
  await expect(about.getByTestId("update-notes")).toContainText("Thumbnails load faster");
  await expect(about.getByRole("button", { name: "Update", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(prompt).toHaveCount(0);

  // A day later it checks by itself again.
  await page.evaluate(([key, day]) => localStorage.setItem(key, String(Date.now() - day)), [LAST_CHECK_KEY, DAY_MS] as const);
  await page.reload();
  await expect(prompt).toBeVisible();
  expect(await mockState<number>(page, "updateChecks")).toBe(1);
});

test("with nothing newer, the daily check is quiet and Settings says OpenPTP is up to date", async ({ page }) => {
  await open(page);
  await waitForGrid(page);
  await expect.poll(() => mockState<number>(page, "updateChecks")).toBe(1);
  await expect(page.getByTestId("update-prompt")).toHaveCount(0);
  await expect(page.getByTestId("toast")).toHaveCount(0);

  const about = await openAbout(page);
  await expect(about).toContainText("OpenPTP checks for a new version once a day, when it starts.");
  await about.getByRole("button", { name: "Check for updates" }).click();
  await expect(about.getByRole("status")).toHaveText("OpenPTP is up to date.");
});

test("a failed check stays out of the way at launch, and Settings explains it", async ({ page }, testInfo) => {
  await open(page, "updateerror");
  await waitForGrid(page);
  await expect.poll(() => mockState<string[]>(page, "loggedUpdateProblems")).toEqual([expect.stringMatching(/^check: Couldn't check for updates\./)]);
  await expect(page.getByTestId("update-prompt")).toHaveCount(0);
  await expect(page.getByTestId("toast")).toHaveCount(0);

  const about = await openAbout(page);
  await about.getByRole("button", { name: "Check for updates" }).click();
  const problem = about.getByRole("alert");
  await expect(problem).toContainText("Couldn't check for updates.");
  await problem.getByRole("button", { name: "Details" }).click();
  await expect(problem).toContainText("error sending request");
  await snap(page, testInfo, "update-check-failed");
});

test("OpenPTP never updates while a transfer runs", async ({ page }) => {
  await open(page, "update");
  await waitForGrid(page);
  const prompt = page.getByTestId("update-prompt");
  await expect(prompt).toBeVisible();

  await page.keyboard.press(`${await primaryModifier(page)}+A`);
  await page.getByRole("button", { name: "Copy", exact: true }).click();
  const panel = page.getByTestId("transfer-panel");
  await expect(panel.getByRole("progressbar")).toBeVisible();
  await expect(prompt.getByRole("button", { name: "Update", exact: true })).toBeDisabled();
  await expect(prompt).toContainText("You can update once the transfer has finished.");

  await panel.getByRole("button", { name: "Cancel" }).click();
  await expect(prompt.getByRole("button", { name: "Update", exact: true })).toBeEnabled();
  await expect(prompt).not.toContainText("You can update once");
});

test("an update that fails to install says why and can be tried again", async ({ page }) => {
  await open(page, "installerror");
  const prompt = page.getByTestId("update-prompt");
  await expect(prompt).toBeVisible();
  await prompt.getByRole("button", { name: "Update", exact: true }).click();
  await expect(prompt.getByTestId("update-title")).toHaveText("Couldn't install the update.");
  await prompt.getByRole("button", { name: "Details" }).click();
  await expect(prompt).toContainText("The signature verification failed");
  expect(await mockState<number>(page, "relaunchCount")).toBe(0);
  await expect(prompt.getByRole("button", { name: "Try again" })).toBeEnabled();
  await prompt.getByRole("button", { name: "Later" }).click();
  await expect(prompt).toBeHidden();
});

test("a copy that Flatpak updates doesn't check for updates itself", async ({ page }) => {
  await open(page, "flatpak");
  await waitForGrid(page);
  const about = await openAbout(page);
  await expect(about.getByTestId("update-status")).toHaveText(/^Flatpak keeps this copy of OpenPTP up to date/);
  await expect(about.getByRole("button", { name: "Check for updates" })).toHaveCount(0);
  expect(await mockState<number>(page, "updateChecks")).toBe(0);
});
