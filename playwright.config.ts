import { defineConfig } from "@playwright/test";

// The app runs on Vite's dev server against the in-browser mock backend (src/lib/backend/mock.ts).
// OPENPTP_E2E_PORT picks another port when 1420 is taken (for example by `pnpm tauri dev`).
const port = Number(process.env.OPENPTP_E2E_PORT ?? 1420);
const baseURL = `http://localhost:${port}`;
// The README screenshots (e2e/screenshots.spec.ts) only run from `pnpm screenshots`.
const screenshots = Boolean(process.env.OPENPTP_SCREENSHOTS);

export default defineConfig({
  testDir: "e2e",
  testIgnore: screenshots ? [] : ["**/screenshots.spec.ts"],
  outputDir: "test-results",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  // CI also keeps an HTML report, uploaded when the tests fail.
  reporter: process.env.CI ? [["github"], ["html", { open: "never" }]] : "list",
  timeout: 30_000,
  expect: { timeout: 8_000 },
  use: {
    baseURL,
    // OpenPTP is dark by default; tests that need the light theme switch it in Settings.
    colorScheme: "dark",
    viewport: { width: 1280, height: 840 },
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [
    // Tauri renders with WebKit on macOS (WKWebView) and Linux (WebKitGTK).
    { name: "webkit", use: { browserName: "webkit" } },
    { name: "chromium", use: { browserName: "chromium" } },
  ],
  webServer: {
    command: port === 1420 ? "pnpm dev" : `pnpm dev --port ${port}`,
    url: baseURL,
    reuseExistingServer: !process.env.CI,
    timeout: 60_000,
  },
});
