import { describe, expect, it } from "vitest";

import {
  EMPTY_SELECTION,
  applyClick,
  clearSelection,
  moveTo,
  pruneSelection,
  rangeIds,
  selectAll,
  setMany,
  toggleOne,
  type SelectionState,
} from "./selection";

const order = ["a", "b", "c", "d", "e", "f"];
const index = new Map(order.map((id, i) => [id, i]));
const ids = (s: SelectionState) => [...s.selected].sort();

const plain = { toggle: false, range: false };
const cmd = { toggle: true, range: false };
const shift = { toggle: false, range: true };
const cmdShift = { toggle: true, range: true };

describe("ranges", () => {
  it("works in both directions and includes both ends", () => {
    expect(rangeIds(order, index, "b", "e")).toEqual(["b", "c", "d", "e"]);
    expect(rangeIds(order, index, "e", "b")).toEqual(["b", "c", "d", "e"]);
    expect(rangeIds(order, index, "c", "c")).toEqual(["c"]);
  });

  it("falls back to the target when the start is gone", () => {
    expect(rangeIds(order, index, "zz", "c")).toEqual(["c"]);
    expect(rangeIds(order, index, "a", "zz")).toEqual([]);
  });
});

describe("clicks", () => {
  it("selects only the clicked item", () => {
    const s = applyClick({ selected: new Set(["a", "b"]), anchorId: "a", focusId: "a" }, "d", plain, order, index);
    expect(ids(s)).toEqual(["d"]);
    expect(s.anchorId).toBe("d");
    expect(s.focusId).toBe("d");
  });

  it("toggles with Cmd/Ctrl", () => {
    let s = applyClick(EMPTY_SELECTION, "b", plain, order, index);
    s = applyClick(s, "d", cmd, order, index);
    expect(ids(s)).toEqual(["b", "d"]);
    s = applyClick(s, "b", cmd, order, index);
    expect(ids(s)).toEqual(["d"]);
    expect(s.anchorId).toBe("b");
  });

  it("selects a range from the anchor with Shift, replacing the selection", () => {
    let s = applyClick(EMPTY_SELECTION, "b", plain, order, index);
    s = applyClick(s, "e", shift, order, index);
    expect(ids(s)).toEqual(["b", "c", "d", "e"]);
    expect(s.anchorId).toBe("b");
    expect(s.focusId).toBe("e");
    // A second Shift+click re-ranges from the same anchor.
    s = applyClick(s, "a", shift, order, index);
    expect(ids(s)).toEqual(["a", "b"]);
  });

  it("adds a range with Cmd/Ctrl+Shift", () => {
    let s = applyClick(EMPTY_SELECTION, "a", plain, order, index);
    s = applyClick(s, "d", cmd, order, index);
    s = applyClick(s, "f", cmdShift, order, index);
    expect(ids(s)).toEqual(["a", "d", "e", "f"]);
  });

  it("treats Shift+click without an anchor as a plain click", () => {
    const s = applyClick(EMPTY_SELECTION, "c", shift, order, index);
    expect(ids(s)).toEqual(["c"]);
    expect(s.anchorId).toBe("c");
  });

  it("ignores clicks on items that aren't shown", () => {
    const s = { selected: new Set(["a"]), anchorId: "a", focusId: "a" };
    expect(applyClick(s, "zz", plain, order, index)).toBe(s);
  });

  it("toggles one item from its checkbox", () => {
    const s = toggleOne({ selected: new Set(["a"]), anchorId: "a", focusId: "a" }, "c");
    expect(ids(s)).toEqual(["a", "c"]);
  });
});

describe("keyboard moves", () => {
  it("moves the selection with the focus", () => {
    const s = moveTo({ selected: new Set(["a"]), anchorId: "a", focusId: "a" }, "b", false, order, index);
    expect(ids(s)).toEqual(["b"]);
    expect(s.anchorId).toBe("b");
  });

  it("extends from the anchor with Shift", () => {
    let s: SelectionState = { selected: new Set(["c"]), anchorId: "c", focusId: "c" };
    s = moveTo(s, "d", true, order, index);
    s = moveTo(s, "e", true, order, index);
    expect(ids(s)).toEqual(["c", "d", "e"]);
    s = moveTo(s, "b", true, order, index);
    expect(ids(s)).toEqual(["b", "c"]);
    expect(s.anchorId).toBe("c");
    expect(s.focusId).toBe("b");
  });

  it("extends from the focus when there is no anchor", () => {
    const s = moveTo({ selected: new Set(), anchorId: null, focusId: "b" }, "d", true, order, index);
    expect(ids(s)).toEqual(["b", "c", "d"]);
  });
});

describe("bulk changes", () => {
  it("selects all and clears", () => {
    const all = selectAll(EMPTY_SELECTION, order);
    expect(ids(all)).toEqual(order);
    expect(all.focusId).toBe("a");
    const cleared = clearSelection(all);
    expect(cleared.selected.size).toBe(0);
    expect(cleared.focusId).toBe("a");
    expect(clearSelection(cleared)).toBe(cleared);
  });

  it("adds and removes a day's worth", () => {
    let s = setMany(EMPTY_SELECTION, ["b", "c"], true);
    expect(ids(s)).toEqual(["b", "c"]);
    s = setMany(s, ["c", "d"], false);
    expect(ids(s)).toEqual(["b"]);
  });

  it("prunes missing items and follows renames", () => {
    const s: SelectionState = { selected: new Set(["a", "b", "c"]), anchorId: "b", focusId: "c" };
    const exists = (id: string) => ["a", "b2"].includes(id);
    const next = pruneSelection(s, exists, new Map([["b", "b2"]]));
    expect(ids(next)).toEqual(["a", "b2"]);
    expect(next.anchorId).toBe("b2");
    expect(next.focusId).toBeNull();
    const same = pruneSelection(next, exists);
    expect(same).toBe(next);
  });
});

describe("a selection that only follows the focus", () => {
  it("comes from a plain click or an arrow key", () => {
    expect(applyClick(EMPTY_SELECTION, "b", plain, order, index).followsFocus).toBe(true);
    expect(moveTo(EMPTY_SELECTION, "c", false, order, index).followsFocus).toBe(true);
  });

  it("stops once photos are chosen", () => {
    const clicked = applyClick(EMPTY_SELECTION, "b", plain, order, index);
    expect(applyClick(clicked, "d", cmd, order, index).followsFocus).toBeUndefined();
    expect(applyClick(clicked, "d", shift, order, index).followsFocus).toBeUndefined();
    expect(toggleOne(clicked, "b").followsFocus).toBeUndefined();
    expect(toggleOne(EMPTY_SELECTION, "b").followsFocus).toBeUndefined();
    expect(moveTo(clicked, "c", true, order, index).followsFocus).toBeUndefined();
    expect(selectAll(clicked, order).followsFocus).toBeUndefined();
    expect(setMany(clicked, ["e"], true).followsFocus).toBeUndefined();
    expect(clearSelection(clicked).followsFocus).toBeUndefined();
  });

  it("still follows the focus when its photo gets a new id", () => {
    const clicked = applyClick(EMPTY_SELECTION, "b", plain, order, index);
    const renamed = pruneSelection(clicked, (id) => id === "b2", new Map([["b", "b2"]]));
    expect(ids(renamed)).toEqual(["b2"]);
    expect(renamed.followsFocus).toBe(true);
    expect(pruneSelection(clicked, () => false).followsFocus).toBeUndefined();
  });
});
