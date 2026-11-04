import { describe, expect, it } from "vitest";

import { defaultMockSettings } from "../../lib/backend/mock";
import { settingsProblems } from "./SettingsDialog";

const settings = defaultMockSettings("macos");

describe("settingsProblems", () => {
  it("accepts the defaults", () => {
    expect(settingsProblems(settings)).toEqual({});
  });

  it("keeps the cache limit to a whole number of MB that the backend can store", () => {
    // Settings::cache_limit_mb is a u64: Tauri can't turn 1000.5 or 1e20 into one.
    expect(settingsProblems({ ...settings, cacheLimitMb: 1000.5 }).cacheLimitMb).toBe("Use a whole number of MB.");
    expect(settingsProblems({ ...settings, cacheLimitMb: 1e20 }).cacheLimitMb).toBe("Use at most 1,048,576 MB (1 TB).");
    expect(settingsProblems({ ...settings, cacheLimitMb: 255 }).cacheLimitMb).toBe("Keep at least 256 MB.");
    expect(settingsProblems({ ...settings, cacheLimitMb: Number.NaN }).cacheLimitMb).toBe("Keep at least 256 MB.");
    for (const fine of [256, 1000, 1_048_576]) expect(settingsProblems({ ...settings, cacheLimitMb: fine })).toEqual({});
  });

  it("checks the crop quality and suffix", () => {
    expect(settingsProblems({ ...settings, cropQuality: 92.5 }).cropQuality).toBe("Use a quality from 1 to 100.");
    expect(settingsProblems({ ...settings, cropSuffix: " " }).cropSuffix).toBe("The suffix can't be empty.");
    expect(settingsProblems({ ...settings, cropSuffix: "a/b" }).cropSuffix).toBe("The suffix can't contain slashes.");
  });
});
