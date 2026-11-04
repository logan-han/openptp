import { expect, type Locator, type Page, type TestInfo } from "@playwright/test";

/** Open the app with mock switches, e.g. `open(page, "nodelete,slow")`. */
export async function open(page: Page, mock?: string): Promise<void> {
  await page.goto(mock ? `/?mock=${mock}` : "/");
}

/** Wait until the main screen shows photos. */
export async function waitForGrid(page: Page): Promise<void> {
  await expect(page.getByTestId("photo-grid")).toBeVisible();
  await expect(page.getByTestId("tile").first()).toBeVisible();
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
export async function mock(page: Page, call: "plug" | "unplug" | "dropConnection", arg?: string): Promise<void> {
  await page.evaluate(
    ([c, a]) => {
      const m = window.__openptpMock;
      if (!m) throw new Error("window.__openptpMock is missing: is this a dev build?");
      if (c === "dropConnection") m.dropConnection(a);
      else m[c]((a as "main" | "other" | undefined) ?? "main");
    },
    [call, arg] as const,
  );
}

export async function mockState<T>(page: Page, read: "fileNames" | "savedPaths" | "revealedPaths"): Promise<T> {
  return page.evaluate((r) => window.__openptpMock![r]() as unknown, read) as Promise<T>;
}
