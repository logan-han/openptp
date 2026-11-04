import { describe, expect, it } from "vitest";

import type { ItemGroup } from "./items";
import { buildRows, navigate, rowOfItem } from "./layout";

// Two groups: 7 items (rows of 3: [0,1,2] [3,4,5] [6]) and 4 items ([7,8,9] [10]).
const groups: ItemGroup[] = [
  { key: "d1", title: "Day 1", summary: "", start: 0, count: 7 },
  { key: "d2", title: "Day 2", summary: "", start: 7, count: 4 },
];
const rows = buildRows(groups, 3);
const total = 11;

describe("rows", () => {
  it("puts a header before each group's tile rows", () => {
    expect(rows.map((r) => (r.type === "header" ? `H${r.groupIndex}` : `${r.start}-${r.end}`))).toEqual([
      "H0",
      "0-3",
      "3-6",
      "6-7",
      "H1",
      "7-10",
      "10-11",
    ]);
    expect(new Set(rows.map((r) => r.key)).size).toBe(rows.length);
  });

  it("finds the row of an item", () => {
    expect(rowOfItem(rows, 0)).toBe(1);
    expect(rowOfItem(rows, 5)).toBe(2);
    expect(rowOfItem(rows, 6)).toBe(3);
    expect(rowOfItem(rows, 7)).toBe(5);
    expect(rowOfItem(rows, 10)).toBe(6);
    expect(rowOfItem(rows, 11)).toBe(-1);
  });

  it("never makes zero columns", () => {
    expect(buildRows(groups, 0).filter((r) => r.type === "tiles")).toHaveLength(11);
  });
});

describe("navigate", () => {
  it("moves left and right through the whole list, clamped", () => {
    expect(navigate(rows, total, 6, "right")).toBe(7);
    expect(navigate(rows, total, 7, "left")).toBe(6);
    expect(navigate(rows, total, 0, "left")).toBe(0);
    expect(navigate(rows, total, 10, "right")).toBe(10);
  });

  it("keeps the column moving up and down, clamping on short rows", () => {
    expect(navigate(rows, total, 4, "down")).toBe(6);
    expect(navigate(rows, total, 1, "down")).toBe(4);
    expect(navigate(rows, total, 6, "down")).toBe(7);
    expect(navigate(rows, total, 8, "up")).toBe(6);
    expect(navigate(rows, total, 9, "down")).toBe(10);
    expect(navigate(rows, total, 2, "up")).toBe(2);
    expect(navigate(rows, total, 10, "down")).toBe(10);
  });

  it("jumps with Home, End and the page keys", () => {
    expect(navigate(rows, total, 5, "home")).toBe(0);
    expect(navigate(rows, total, 5, "end")).toBe(10);
    expect(navigate(rows, total, 1, "pageDown", 2)).toBe(6);
    expect(navigate(rows, total, 10, "pageUp", 2)).toBe(6);
    expect(navigate(rows, total, 1, "pageUp", 2)).toBe(0);
    expect(navigate(rows, total, 9, "pageDown", 2)).toBe(10);
  });

  it("lands on the first item when nothing is focused", () => {
    expect(navigate(rows, total, -1, "down")).toBe(0);
    expect(navigate(rows, total, -1, "end")).toBe(10);
    expect(navigate(rows, 0, -1, "down")).toBe(-1);
  });
});
