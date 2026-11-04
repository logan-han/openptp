import { describe, expect, it } from "vitest";

import { memoryStorage } from "../../test/fixtures";
import {
  UPDATE_CHECK_INTERVAL_MS,
  UPDATE_CHECK_KEY,
  availableTitle,
  downloadFraction,
  lastUpdateCheck,
  plainNotes,
  rememberUpdateCheck,
  updateCheckDue,
  updatesOffText,
} from "./updates";

const DAY = UPDATE_CHECK_INTERVAL_MS;

describe("the daily check", () => {
  it("is due when OpenPTP never checked, or a day has passed", () => {
    const now = Date.UTC(2026, 10, 20, 9, 0);
    expect(updateCheckDue(null, now)).toBe(true);
    expect(updateCheckDue(now - DAY, now)).toBe(true);
    expect(updateCheckDue(now - 3 * DAY, now)).toBe(true);
    expect(updateCheckDue(now - DAY + 60_000, now)).toBe(false);
    expect(updateCheckDue(now, now)).toBe(false);
  });

  it("is due when the last check is in the future, as after the clock went back", () => {
    const now = Date.UTC(2026, 10, 20, 9, 0);
    expect(updateCheckDue(now + 60_000, now)).toBe(true);
  });

  it("remembers the last check in storage, and copes with storage that's missing, broken or odd", () => {
    const storage = memoryStorage();
    expect(lastUpdateCheck(storage)).toBeNull();
    rememberUpdateCheck(storage, 1_763_629_200_000.4);
    expect(storage.data.get(UPDATE_CHECK_KEY)).toBe("1763629200000");
    expect(lastUpdateCheck(storage)).toBe(1_763_629_200_000);

    for (const odd of ["", "soon", "-5", "NaN", "Infinity"]) {
      expect(lastUpdateCheck(memoryStorage({ [UPDATE_CHECK_KEY]: odd }))).toBeNull();
    }
    expect(lastUpdateCheck(null)).toBeNull();
    rememberUpdateCheck(null, 1);

    const broken = {
      getItem: () => {
        throw new Error("SecurityError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
    };
    expect(lastUpdateCheck(broken)).toBeNull();
    expect(() => rememberUpdateCheck(broken, 1)).not.toThrow();
  });
});

describe("how the update reads", () => {
  it("measures the download when its size is known", () => {
    expect(downloadFraction(0, 24_000_000)).toBe(0);
    expect(downloadFraction(6_000_000, 24_000_000)).toBe(0.25);
    expect(downloadFraction(30_000_000, 24_000_000)).toBe(1);
    expect(downloadFraction(5, null)).toBeNull();
    expect(downloadFraction(5, 0)).toBeNull();
  });

  it("turns Markdown release notes into plain text", () => {
    const notes = [
      "## What's new",
      "",
      "",
      "",
      "* **Faster** thumbnails on [big cards](https://github.com/logan-han/openptp/pull/12)",
      "+ Crops keep the `ICC` profile",
      "- Fixes a stuck transfer   ",
      "",
    ].join("\r\n");
    expect(plainNotes(notes)).toBe(
      ["What's new", "", "- Faster thumbnails on big cards", "- Crops keep the ICC profile", "- Fixes a stuck transfer"].join("\n"),
    );
    expect(plainNotes(null)).toBeNull();
    expect(plainNotes(" \n ")).toBeNull();
  });

  it("names the new version, and says why a copy doesn't update itself", () => {
    expect(availableTitle({ version: "0.2.0" })).toBe("OpenPTP 0.2.0 is available");
    expect(updatesOffText("flatpak")).toMatch(/^Flatpak keeps this copy of OpenPTP up to date/);
    expect(updatesOffText("development")).toBe("Development builds don't update themselves.");
    expect(updatesOffText("selfTest")).toBe("Updates are off while the self-test runs.");
    expect(updatesOffText("unpackaged")).toMatch(/wasn't installed from an OpenPTP release/);
  });
});
