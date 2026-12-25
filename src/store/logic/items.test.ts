import { describe, expect, it } from "vitest";

import { file, item, shot } from "../../test/fixtures";
import {
  choosePrimary,
  classifyItem,
  describeItems,
  expandHandles,
  groupItems,
  itemBadge,
  joinList,
  isCopied,
  kindCounts,
  mergeStorageItems,
  mergeStreamedItems,
  removeHandles,
  sortItems,
} from "./items";

describe("classification and badges", () => {
  it("classifies items by their files", () => {
    expect(classifyItem(shot("R1", "pair"))).toBe("pair");
    expect(classifyItem(shot("R2", "jpeg"))).toBe("jpeg");
    expect(classifyItem(shot("R3", "raw"))).toBe("raw");
    expect(classifyItem(shot("R4", "video"))).toBe("video");
    expect(classifyItem(item([file("LICENSE.TXT")]))).toBe("other");
  });

  it("labels tiles", () => {
    expect(itemBadge(shot("R1", "pair"))).toBe("RAW+JPG");
    expect(itemBadge(shot("R2", "jpeg"))).toBe("JPG");
    expect(itemBadge(shot("R3", "raw"))).toBe("DNG");
    expect(itemBadge(shot("R4", "video"))).toBe("MOV");
  });
});

describe("sorting", () => {
  const a = shot("IMG_0101", "jpeg", "2026-11-03T09:00:00");
  const b = shot("IMG_0102", "jpeg", "2026-11-04T08:00:00");
  const c = shot("IMG_0103", "jpeg", "2026-11-04T08:00:00");
  const undated = shot("IMG_0050", "jpeg", null);

  it("puts the newest first, ties by name descending, undated last", () => {
    expect(sortItems([a, undated, b, c], "newestFirst").map((i) => i.baseName)).toEqual([
      "IMG_0103",
      "IMG_0102",
      "IMG_0101",
      "IMG_0050",
    ]);
  });

  it("puts the oldest first with undated still last", () => {
    expect(sortItems([undated, c, b, a], "oldestFirst").map((i) => i.baseName)).toEqual([
      "IMG_0101",
      "IMG_0102",
      "IMG_0103",
      "IMG_0050",
    ]);
  });

  it("ignores time zone suffixes when comparing", () => {
    const x = shot("X", "jpeg", "2026-11-04T08:00:00+10:00");
    const y = shot("Y", "jpeg", "2026-11-04T09:00:00");
    expect(sortItems([x, y], "newestFirst").map((i) => i.baseName)).toEqual(["Y", "X"]);
  });

  it("sorts by name within storage and folder for the name order, naturally", () => {
    const sd = shot("IMG_10", "jpeg", undefined, { storageId: 2 });
    const internal9 = shot("IMG_9", "jpeg", undefined, { storageId: 1 });
    const internal10 = shot("IMG_10", "jpeg", undefined, { storageId: 1 });
    const other = shot("IMG_1", "jpeg", undefined, { storageId: 1, folder: "DCIM/101MEDIA" });
    const ranks = new Map([
      [1, 0],
      [2, 1],
    ]);
    expect(sortItems([sd, internal10, other, internal9], "name", ranks).map((i) => `${i.storageId}/${i.folder}/${i.baseName}`)).toEqual([
      "1/DCIM/100MEDIA/IMG_9",
      "1/DCIM/100MEDIA/IMG_10",
      "1/DCIM/101MEDIA/IMG_1",
      "2/DCIM/100MEDIA/IMG_10",
    ]);
  });

  it("falls back to the modified date when the capture date is missing", () => {
    const m = item([file("IMG_0009.JPG", { capturedAt: null, modifiedAt: "2026-11-05T10:00:00" })], { capturedAt: null });
    expect(sortItems([a, m], "newestFirst")[0]).toBe(m);
  });
});

describe("grouping", () => {
  it("groups by capture day with photo/video counts", () => {
    const items = sortItems(
      [
        shot("R1", "jpeg", "2026-11-04T08:00:00"),
        shot("R2", "pair", "2026-11-04T09:00:00"),
        shot("R3", "video", "2026-11-04T10:00:00"),
        shot("R4", "jpeg", "2026-10-31T10:00:00"),
        shot("R5", "jpeg", null),
      ],
      "newestFirst",
    );
    const groups = groupItems(items, "newestFirst");
    expect(groups.map((g) => [g.title, g.summary, g.start, g.count])).toEqual([
      ["Wednesday 4 November 2026", "2 photos, 1 video", 0, 3],
      ["Saturday 31 October 2026", "1 photo", 3, 1],
      ["No date", "1 photo", 4, 1],
    ]);
  });

  it("groups by folder for the name order, naming storages when several are shown", () => {
    const items = sortItems(
      [shot("R1", "jpeg", undefined, { storageId: 1 }), shot("R2", "jpeg", undefined, { storageId: 2 })],
      "name",
      new Map([
        [1, 0],
        [2, 1],
      ]),
    );
    const groups = groupItems(items, "name", (id) => (id === 1 ? "Internal memory" : "SD card"));
    expect(groups.map((g) => g.title)).toEqual(["Internal memory · DCIM/100MEDIA", "SD card · DCIM/100MEDIA"]);
    expect(groupItems(items, "name").map((g) => g.title)).toEqual(["DCIM/100MEDIA", "DCIM/100MEDIA"]);
  });

  it("describes mixed content", () => {
    expect(describeItems([shot("A", "jpeg"), shot("B", "pair")])).toBe("2 photos");
    expect(describeItems([shot("A", "jpeg"), shot("B", "video")])).toBe("1 photo and 1 video");
    expect(describeItems([item([file("A.TXT")])])).toBe("1 file");
    expect(describeItems([])).toBe("nothing");
    expect(joinList(["a", "b", "c"])).toBe("a, b and c");
  });
});

describe("kind counts", () => {
  it("counts every kind, with files of no kind only in All", () => {
    const items = [shot("A", "pair"), shot("B", "jpeg"), shot("C", "jpeg"), shot("D", "raw"), shot("E", "video"), item([file("F.TXT")])];
    expect(kindCounts(items)).toEqual({ all: 6, pair: 1, jpeg: 2, raw: 1, video: 1 });
    expect(kindCounts([])).toEqual({ all: 0, pair: 0, jpeg: 0, raw: 0, video: 0 });
  });
});

describe("copied shots", () => {
  it("counts a shot as copied once all of its files are", () => {
    const pair = item([file("IMG_0001.JPG", { handle: 1 }), file("IMG_0001.DNG", { handle: 2 })]);
    expect(isCopied(pair, new Set())).toBe(false);
    expect(isCopied(pair, new Set([1, 3]))).toBe(false);
    expect(isCopied(pair, new Set([1, 2, 3]))).toBe(true);
  });
});

describe("streamed shots", () => {
  it("adds new shots and replaces the ones already shown", () => {
    const a = shot("A", "jpeg");
    const b = shot("B", "jpeg");
    const c = shot("C", "pair");
    const bAgain = { ...b, protected: true };
    const merged = mergeStreamedItems([a, b], [bAgain, c]);
    expect(merged).toEqual([a, bAgain, c]);
    expect(mergeStreamedItems(merged, [])).toBe(merged);
  });

  it("never shows a file twice when a shot comes back grouped differently", () => {
    // Shown as a pair, then read again with pairing off: the JPEG and the DNG come one by one.
    const pair = shot("A", "pair");
    const [jpg, dng] = pair.files;
    const rawOnly = item([dng]);
    let merged = mergeStreamedItems([pair], [rawOnly]);
    expect(merged.map((i) => i.files.map((f) => f.filename))).toEqual([["A.JPG"], ["A.DNG"]]);
    merged = mergeStreamedItems(merged, [item([jpg])]);
    expect(merged.flatMap((i) => i.files.map((f) => f.handle)).sort()).toEqual([jpg.handle, dng.handle].sort());
    expect(merged).toHaveLength(2);
  });

  it("keeps the last version of a shot sent twice in one go", () => {
    const a = shot("A", "jpeg");
    const later = { ...a, totalSize: 1 };
    expect(mergeStreamedItems([], [a, later])).toEqual([later]);
  });
});

describe("files and removal", () => {
  it("expands items to every file, primary first, without duplicates", () => {
    const pair = shot("A", "pair");
    const jpeg = shot("B", "jpeg");
    expect(expandHandles([pair, jpeg, pair])).toEqual([pair.files[0].handle, pair.files[1].handle, jpeg.files[0].handle]);
    expect(pair.files[0].format).toBe("jpeg");
  });

  it("picks the JPEG, then the RAW, then the first file as primary", () => {
    const j = file("A.JPG");
    const d = file("A.DNG");
    const m = file("A.MOV");
    expect(choosePrimary([d, j])).toBe(j);
    expect(choosePrimary([m, d])).toBe(d);
    expect(choosePrimary([m])).toBe(m);
  });

  it("drops items whose files all left and shrinks the rest", () => {
    const pair = shot("A", "pair");
    const jpeg = shot("B", "jpeg");
    const untouched = shot("C", "raw");
    const [pairJpg, pairDng] = pair.files;
    const result = removeHandles([pair, jpeg, untouched], [pairJpg.handle, jpeg.files[0].handle]);
    expect(result.changed).toBe(true);
    expect(result.removed).toEqual([jpeg]);
    expect(result.items).toHaveLength(2);
    const shrunk = result.items[0];
    expect(shrunk.files).toEqual([pairDng]);
    expect(shrunk.primary).toBe(pairDng.handle);
    expect(shrunk.id).toBe(`1:${pairDng.handle}`);
    expect(shrunk.hasJpeg).toBe(false);
    expect(shrunk.hasRaw).toBe(true);
    expect(shrunk.totalSize).toBe(pairDng.size);
    expect(result.renamed.get(pair.id)).toBe(shrunk.id);
    expect(result.items[1]).toBe(untouched);
  });

  it("keeps the id when a non-primary file leaves", () => {
    const pair = shot("A", "pair");
    const result = removeHandles([pair], [pair.files[1].handle]);
    expect(result.items[0].id).toBe(pair.id);
    expect(result.items[0].hasRaw).toBe(false);
    expect(result.renamed.size).toBe(0);
  });

  it("returns the same list when nothing matched", () => {
    const items = [shot("A", "jpeg")];
    const result = removeHandles(items, [999_999]);
    expect(result.changed).toBe(false);
    expect(result.items).toBe(items);
  });

  it("merges a storage reload without touching other storages", () => {
    const a = shot("A", "jpeg", undefined, { storageId: 1 });
    const b = shot("B", "jpeg", undefined, { storageId: 2 });
    const a2 = shot("A2", "jpeg", undefined, { storageId: 1 });
    expect(mergeStorageItems([a, b], [a2], new Set([1]))).toEqual([b, a2]);
  });
});
