import { describe, expect, it } from "vitest";

import { resolveViewerIndex } from "./viewer";

const index = (order: string[]) => new Map(order.map((id, i) => [id, i]));

describe("resolveViewerIndex", () => {
  it("follows the item when it moves in the list", () => {
    const order = ["a", "b", "c"];
    expect(resolveViewerIndex({ itemId: "c", index: 0 }, order, index(order))).toBe(2);
  });

  it("stays at the same position when the shown item went, showing the next one", () => {
    const order = ["a", "c", "d"];
    expect(resolveViewerIndex({ itemId: "b", index: 1 }, order, index(order))).toBe(1);
  });

  it("falls back to the last item when the end of the list went", () => {
    const order = ["a", "b"];
    expect(resolveViewerIndex({ itemId: "z", index: 5 }, order, index(order))).toBe(1);
  });

  it("closes when nothing is left or nothing is open", () => {
    expect(resolveViewerIndex({ itemId: "a", index: 0 }, [], new Map())).toBe(-1);
    expect(resolveViewerIndex(null, ["a"], index(["a"]))).toBe(-1);
  });
});
