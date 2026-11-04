import { describe, expect, it } from "vitest";

import { memoryStorage, shot } from "../../test/fixtures";
import { MARKS_STORAGE_KEY, applyMark, loadMarks, markKey, markScope, pruneMarks, saveMarks } from "./marks";

const camera = { id: "usb-14200000", serial: "0128763", vendorId: 0x1209, productId: 0x0001, isDemo: false };

describe("mark keys", () => {
  it("are stable across sessions: serial + storage + folder + base name", () => {
    const a = shot("IMG_1234", "pair");
    const b = { ...a, id: "1:99999", primary: 99999 };
    expect(markKey(markScope(camera), a)).toBe("sn:0128763|1|DCIM/100MEDIA|IMG_1234");
    expect(markKey(markScope(camera), b)).toBe(markKey(markScope(camera), a));
  });

  it("fall back to the USB identity without a serial, and a fixed scope for the demo", () => {
    expect(markScope({ ...camera, serial: null })).toBe("usb:1209:1:usb-14200000");
    expect(markScope({ ...camera, isDemo: true, serial: null })).toBe("demo");
  });
});

describe("applying marks", () => {
  it("sets, replaces and clears", () => {
    let marks = applyMark({}, ["k1", "k2"], "pick");
    expect(marks).toEqual({ k1: "pick", k2: "pick" });
    marks = applyMark(marks, ["k2"], "reject");
    expect(marks).toEqual({ k1: "pick", k2: "reject" });
    marks = applyMark(marks, ["k1"], null);
    expect(marks).toEqual({ k2: "reject" });
  });

  it("returns the same object when nothing changes", () => {
    const marks = { k1: "pick" as const };
    expect(applyMark(marks, ["k1"], "pick")).toBe(marks);
    expect(applyMark(marks, ["k9"], null)).toBe(marks);
  });

  it("prunes only the listed storages of the given camera", () => {
    const marks = {
      "sn:1|1|DCIM/100MEDIA|IMG_0001": "pick" as const,
      "sn:1|1|DCIM/100MEDIA|IMG_0002": "reject" as const,
      "sn:1|2|DCIM/100MEDIA|IMG_0003": "pick" as const,
      "sn:2|1|DCIM/100MEDIA|IMG_0004": "pick" as const,
    };
    const pruned = pruneMarks(marks, "sn:1", new Set([1]), new Set(["sn:1|1|DCIM/100MEDIA|IMG_0001"]));
    expect(Object.keys(pruned).sort()).toEqual([
      "sn:1|1|DCIM/100MEDIA|IMG_0001",
      "sn:1|2|DCIM/100MEDIA|IMG_0003",
      "sn:2|1|DCIM/100MEDIA|IMG_0004",
    ]);
    expect(pruneMarks(pruned, "sn:1", new Set([1]), new Set(["sn:1|1|DCIM/100MEDIA|IMG_0001"]))).toBe(pruned);
  });
});

describe("persistence", () => {
  it("round-trips through storage", () => {
    const storage = memoryStorage();
    saveMarks(storage, { a: "pick", b: "reject" });
    expect(loadMarks(storage)).toEqual({ a: "pick", b: "reject" });
  });

  it("ignores corrupt or foreign data", () => {
    expect(loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: "{not json" }))).toEqual({});
    expect(loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: "[1,2]" }))).toEqual({});
    expect(loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: JSON.stringify({ a: "pick", b: "star", c: 3 }) }))).toEqual({
      a: "pick",
    });
    expect(loadMarks(null)).toEqual({});
  });

  it("survives a storage that throws", () => {
    const broken = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("full");
      },
    };
    expect(loadMarks(broken)).toEqual({});
    expect(() => saveMarks(broken, { a: "pick" })).not.toThrow();
  });
});
