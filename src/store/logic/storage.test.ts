import { describe, expect, it } from "vitest";

import { memoryStorage } from "../../test/fixtures";
import { RETIRED_STORAGE_KEYS, forgetRetiredKeys } from "./storage";

describe("retired storage keys", () => {
  it("removes the pick and reject marks earlier versions saved, and nothing else", () => {
    const storage = memoryStorage({
      "openptp.marks.v1": JSON.stringify({ "sn:0128763|65537|DCIM/100MEDIA|IMG_0071": "reject" }),
      "openptp.marks.v2": JSON.stringify({ key: "pick" }),
      "openptp.updates.lastCheck": "1793841151951",
    });
    forgetRetiredKeys(storage);
    expect([...storage.data.keys()]).toEqual(["openptp.updates.lastCheck"]);
    expect(RETIRED_STORAGE_KEYS).toEqual(["openptp.marks.v1", "openptp.marks.v2"]);
  });

  it("copes without storage, or with storage that refuses", () => {
    expect(() => forgetRetiredKeys(null)).not.toThrow();
    const refusing = {
      getItem: () => null,
      setItem: () => undefined,
      removeItem: () => {
        throw new Error("SecurityError");
      },
    };
    expect(() => forgetRetiredKeys(refusing)).not.toThrow();
  });
});
