import { describe, expect, it } from "vitest";

import { memoryStorage, shot } from "../../test/fixtures";
import {
  LEGACY_MARKS_STORAGE_KEYS,
  MARKS_STORAGE_KEY,
  applyMark,
  fileMarkKey,
  itemMarkKeys,
  loadMarks,
  markOfKeys,
  markScope,
  pruneMarks,
  saveMarks,
} from "./marks";

const camera = { id: "usb-14200000", serial: "0128763", vendorId: 0x1209, productId: 0x0001, isDemo: false };
const scope = markScope(camera);

describe("mark keys", () => {
  it("are stable across sessions: camera, storage, folder, name, capture time and size", () => {
    const a = shot("IMG_1234", "jpeg");
    const sameFileLater = { ...a.files[0], handle: 99999 };
    expect(fileMarkKey(scope, a.files[0])).toBe(
      JSON.stringify(["sn:0128763", 1, "DCIM/100MEDIA", "IMG_1234.JPG", "2026-11-04T10:15:00", 10_000_000]),
    );
    expect(fileMarkKey(scope, sameFileLater)).toBe(fileMarkKey(scope, a.files[0]));
  });

  it("differ for a reused name with another capture time or size", () => {
    const marked = shot("IMG_0005", "jpeg", "2026-01-01T10:00:00").files[0];
    const reshot = { ...marked, capturedAt: "2026-11-04T09:00:00", modifiedAt: "2026-11-04T09:00:00" };
    const resized = { ...marked, size: marked.size + 1 };
    expect(fileMarkKey(scope, reshot)).not.toBe(fileMarkKey(scope, marked));
    expect(fileMarkKey(scope, resized)).not.toBe(fileMarkKey(scope, marked));
    // A camera that gives no capture time: the modified time and the size stand in.
    const undated = { ...marked, capturedAt: null };
    expect(fileMarkKey(scope, { ...undated, modifiedAt: "2026-11-04T09:00:00" })).not.toBe(fileMarkKey(scope, undated));
  });

  it("can't be forged by a name that contains the separators", () => {
    const file = shot("IMG_0001", "jpeg").files[0];
    const sneaky = { ...file, folder: `${file.folder}","IMG_0001.JPG` };
    expect(fileMarkKey(scope, sneaky)).not.toBe(fileMarkKey(scope, file));
    expect(JSON.parse(fileMarkKey(scope, sneaky))[2]).toBe(sneaky.folder);
  });

  it("fall back to the USB identity without a serial, and a fixed scope for the demo", () => {
    expect(markScope({ ...camera, serial: null })).toBe("usb:1209:1:usb-14200000");
    expect(markScope({ ...camera, isDemo: true, serial: null })).toBe("demo");
  });

  it("cover every file of a shot", () => {
    const pair = shot("IMG_0001", "pair");
    expect(itemMarkKeys(scope, pair)).toEqual(pair.files.map((f) => fileMarkKey(scope, f)));
  });
});

describe("an item's mark", () => {
  it("is the mark all of its files carry", () => {
    const marks = { a: "reject" as const, b: "reject" as const, c: "pick" as const };
    expect(markOfKeys(marks, ["a", "b"])).toBe("reject");
    expect(markOfKeys(marks, ["c"])).toBe("pick");
  });

  it("is none when a file is unmarked or the files disagree", () => {
    const marks = { a: "reject" as const, c: "pick" as const };
    expect(markOfKeys(marks, ["a", "b"])).toBeUndefined();
    expect(markOfKeys(marks, ["a", "c"])).toBeUndefined();
    expect(markOfKeys(marks, [])).toBeUndefined();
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
    const key = (sc: string, storageId: number, stem: string) => fileMarkKey(sc, { ...shot(stem, "jpeg").files[0], storageId });
    const kept = key("sn:1", 1, "IMG_0001");
    const marks = {
      [kept]: "pick" as const,
      [key("sn:1", 1, "IMG_0002")]: "reject" as const,
      [key("sn:1", 2, "IMG_0003")]: "pick" as const,
      [key("sn:2", 1, "IMG_0004")]: "pick" as const,
    };
    const pruned = pruneMarks(marks, "sn:1", new Set([1]), new Set([kept]));
    expect(Object.keys(pruned).sort()).toEqual([kept, key("sn:1", 2, "IMG_0003"), key("sn:2", 1, "IMG_0004")].sort());
    expect(pruneMarks(pruned, "sn:1", new Set([1]), new Set([kept]))).toBe(pruned);
  });

  it("drops the mark of a name that came back on a different photo", () => {
    const marked = shot("IMG_0005", "jpeg", "2026-01-01T10:00:00");
    const reshot = shot("IMG_0005", "jpeg", "2026-11-04T09:00:00");
    const marks = applyMark({}, itemMarkKeys(scope, marked), "reject");
    const present = new Set(itemMarkKeys(scope, reshot));
    expect(markOfKeys(marks, itemMarkKeys(scope, reshot))).toBeUndefined();
    expect(pruneMarks(marks, scope, new Set([1]), present)).toEqual({});
  });
});

describe("persistence", () => {
  const key = fileMarkKey(scope, shot("IMG_0001", "jpeg").files[0]);
  const other = fileMarkKey(scope, shot("IMG_0002", "jpeg").files[0]);

  it("round-trips through storage", () => {
    const storage = memoryStorage();
    saveMarks(storage, { [key]: "pick", [other]: "reject" });
    expect(loadMarks(storage)).toEqual({ [key]: "pick", [other]: "reject" });
  });

  it("ignores corrupt or foreign data", () => {
    expect(loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: "{not json" }))).toEqual({});
    expect(loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: "[1,2]" }))).toEqual({});
    expect(
      loadMarks(memoryStorage({ [MARKS_STORAGE_KEY]: JSON.stringify({ [key]: "pick", [other]: "star", "sn:1|1|DCIM|IMG_0003": "reject", c: 3 }) })),
    ).toEqual({ [key]: "pick" });
    expect(loadMarks(null)).toEqual({});
  });

  it("drops marks saved by name alone, which can't tell a reused name from the photo marked", () => {
    const [legacy] = LEGACY_MARKS_STORAGE_KEYS;
    const storage = memoryStorage({ [legacy]: JSON.stringify({ "sn:0128763|1|DCIM/100MEDIA|IMG_0001": "reject" }) });
    expect(loadMarks(storage)).toEqual({});
    expect(storage.data.has(legacy)).toBe(false);
  });

  it("survives a storage that throws", () => {
    const broken = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("full");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    };
    expect(loadMarks(broken)).toEqual({});
    expect(() => saveMarks(broken, { [key]: "pick" })).not.toThrow();
  });
});
