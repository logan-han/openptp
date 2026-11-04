import { describe, expect, it } from "vitest";

import { gridMetrics, type GridSpacing } from "./metrics";

const spacing: GridSpacing = { padX: 16, gapX: 8, gapY: 8, tilePad: 4, captionGap: 4, captionHeight: 20 };

describe("gridMetrics", () => {
  it("fits as many tiles of the target size as possible and stretches them", () => {
    // 1032 - 32 = 1000 wide: (1000 + 8) / (168 + 8) = 5.7 -> 5 columns of (1000 - 32) / 5 = 193.6.
    const m = gridMetrics(1032, 168, spacing);
    expect(m.columns).toBe(5);
    expect(m.tileWidth).toBe(193);
    expect(m.wellSize).toBe(185);
    expect(m.tileHeight).toBe(4 * 2 + 185 + 4 + 20);
    expect(m.rowHeight).toBe(m.tileHeight + 8);
  });

  it("always has one column, even when narrower than a tile", () => {
    expect(gridMetrics(100, 400, spacing).columns).toBe(1);
    expect(gridMetrics(0, 168, spacing).tileWidth).toBe(168);
  });

  it("gets more columns as the size shrinks", () => {
    expect(gridMetrics(1032, 96, spacing).columns).toBeGreaterThan(gridMetrics(1032, 300, spacing).columns);
  });
});
