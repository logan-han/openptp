import { describe, expect, it } from "vitest";

import { memoryStorage } from "../../test/fixtures";
import {
  COPY_ONLY_DISMISSED_KEY,
  COPY_ONLY_REMEMBERED,
  copyOnlyCameraKey,
  copyOnlyNoteDismissed,
  rememberCopyOnlyNoteDismissed,
} from "./copyOnly";

describe("the copy-only note's camera key", () => {
  it("is the serial, or the model when the camera reports no serial", () => {
    expect(copyOnlyCameraKey({ serial: "0128763", model: "Example Camera X1" })).toBe("sn:0128763");
    expect(copyOnlyCameraKey({ serial: null, model: "Camera (1d6b:0104)" })).toBe("model:Camera (1d6b:0104)");
    expect(copyOnlyCameraKey({ serial: "  ", model: "Example Camera X1" })).toBe("model:Example Camera X1");
  });
});

describe("remembering a dismissed copy-only note", () => {
  it("remembers each camera on its own", () => {
    const storage = memoryStorage();
    expect(copyOnlyNoteDismissed(storage, "sn:0128763")).toBe(false);
    rememberCopyOnlyNoteDismissed(storage, "sn:0128763");
    rememberCopyOnlyNoteDismissed(storage, "sn:0128763");
    expect(copyOnlyNoteDismissed(storage, "sn:0128763")).toBe(true);
    expect(copyOnlyNoteDismissed(storage, "model:Camera (1d6b:0104)")).toBe(false);
    expect(JSON.parse(storage.data.get(COPY_ONLY_DISMISSED_KEY)!)).toEqual(["sn:0128763"]);
  });

  it("keeps only the most recent cameras", () => {
    const storage = memoryStorage();
    for (let n = 0; n <= COPY_ONLY_REMEMBERED; n++) rememberCopyOnlyNoteDismissed(storage, `sn:${n}`);
    expect(copyOnlyNoteDismissed(storage, "sn:0")).toBe(false);
    expect(copyOnlyNoteDismissed(storage, "sn:1")).toBe(true);
    expect(copyOnlyNoteDismissed(storage, `sn:${COPY_ONLY_REMEMBERED}`)).toBe(true);
    // Dismissing one again makes it the most recent.
    rememberCopyOnlyNoteDismissed(storage, "sn:1");
    rememberCopyOnlyNoteDismissed(storage, "sn:new");
    expect(copyOnlyNoteDismissed(storage, "sn:1")).toBe(true);
    expect(copyOnlyNoteDismissed(storage, "sn:2")).toBe(false);
  });

  it("reads a mangled value as nothing dismissed, and replaces it", () => {
    const storage = memoryStorage({ [COPY_ONLY_DISMISSED_KEY]: "{not json" });
    expect(copyOnlyNoteDismissed(storage, "sn:0128763")).toBe(false);
    rememberCopyOnlyNoteDismissed(storage, "sn:0128763");
    expect(copyOnlyNoteDismissed(storage, "sn:0128763")).toBe(true);
    const wrongShape = memoryStorage({ [COPY_ONLY_DISMISSED_KEY]: JSON.stringify({ "sn:0128763": true }) });
    expect(copyOnlyNoteDismissed(wrongShape, "sn:0128763")).toBe(false);
  });

  it("copes without storage, or with storage that refuses", () => {
    expect(copyOnlyNoteDismissed(null, "sn:0128763")).toBe(false);
    expect(() => rememberCopyOnlyNoteDismissed(null, "sn:0128763")).not.toThrow();
    const refusing = {
      getItem: () => {
        throw new Error("SecurityError");
      },
      setItem: () => {
        throw new Error("QuotaExceededError");
      },
    };
    expect(copyOnlyNoteDismissed(refusing, "sn:0128763")).toBe(false);
    expect(() => rememberCopyOnlyNoteDismissed(refusing, "sn:0128763")).not.toThrow();
  });
});
