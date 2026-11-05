import { expect, type Locator, type Page, type TestInfo } from "@playwright/test";

/** Open the app with mock switches, e.g. `open(page, "nodelete,slow")`. */
export async function open(page: Page, mock?: string): Promise<void> {
  await page.goto(mock ? `/?mock=${mock}` : "/");
}

/** Wait until the main screen shows photos, which it does while the camera is still being read. */
export async function waitForTiles(page: Page): Promise<void> {
  await expect(page.getByTestId("photo-grid")).toBeVisible();
  await expect(page.getByTestId("tile").first()).toBeVisible();
}

/** Wait until the main screen shows photos and the camera has been read to the end. */
export async function waitForGrid(page: Page): Promise<void> {
  await waitForTiles(page);
  await expect(page.getByTestId("catalog-progress-line")).toHaveCount(0, { timeout: 20_000 });
}

export function tile(page: Page, name: string): Locator {
  return page.locator(`[data-testid="tile"][data-name="${name}"]`);
}

/** Names of the tiles currently rendered, in grid order. */
export async function tileNames(page: Page): Promise<string[]> {
  return page.getByTestId("tile").evaluateAll((els) => els.map((el) => el.getAttribute("data-name") ?? ""));
}

/** Save a screenshot of a main state to e2e/.screenshots/ (gitignored). */
export async function snap(page: Page, testInfo: TestInfo, name: string): Promise<void> {
  await page.screenshot({ path: `e2e/.screenshots/${testInfo.project.name}/${name}.png`, animations: "disabled" });
}

/** The platform's primary modifier as the app sees it (Cmd on macOS user agents, Ctrl elsewhere). */
export async function primaryModifier(page: Page): Promise<"Meta" | "Control"> {
  const ua = await page.evaluate(() => navigator.userAgent);
  return /Macintosh|Mac OS X/.test(ua) ? "Meta" : "Control";
}

/** Run a test hook from src/lib/backend/mock.ts (window.__openptpMock). */
export async function mock(page: Page, call: "plug" | "unplug" | "dropConnection" | "reuseCard", arg?: string): Promise<void> {
  await page.evaluate(
    ([c, a]) => {
      const m = window.__openptpMock;
      if (!m) throw new Error("window.__openptpMock is missing: is this a dev build?");
      if (c === "dropConnection") m.dropConnection(a);
      else if (c === "reuseCard") m.reuseCard();
      else m[c]((a as "main" | "other" | undefined) ?? "main");
    },
    [call, arg] as const,
  );
}

/** User agents of the webviews OpenPTP runs in, for tests of what differs between systems. */
export const LINUX_USER_AGENT = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
export const MAC_USER_AGENT = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

/** The element with the keyboard focus, described for assertions. */
export async function focusedElement(page: Page): Promise<string> {
  return page.evaluate(() => {
    const el = document.activeElement as HTMLElement | null;
    if (!el || el === document.body) return "body";
    return el.getAttribute("aria-label") ?? el.getAttribute("data-testid") ?? el.tagName;
  });
}

export async function mockState<T>(
  page: Page,
  read: "fileNames" | "savedPaths" | "revealedPaths" | "updateChecks" | "relaunchCount" | "loggedUpdateProblems",
): Promise<T> {
  return page.evaluate((r) => window.__openptpMock![r]() as unknown, read) as Promise<T>;
}
