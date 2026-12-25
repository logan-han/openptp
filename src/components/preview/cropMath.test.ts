import { describe, expect, it } from "vitest";

import type { NormRect } from "../../lib/types";
import {
  ASPECT_PRESETS,
  FULL_RECT,
  applyPreset,
  aspectOf,
  canSwapOrientation,
  centredAspectRect,
  clamp,
  clampRect,
  describeRatio,
  displayToNorm,
  fitAspect,
  fitSize,
  flipNormRect,
  focalCropScale,
  imageBox,
  imageTransform,
  minCropSide,
  moveRect,
  normToDisplay,
  normaliseQuarterTurns,
  normaliseRect,
  orientationOf,
  orientedRatio,
  outputSize,
  presetAspect,
  presetById,
  presetLongRatio,
  presetsFor,
  resizeRect,
  rotateNormRect,
  rotateTurns,
  rotatedSize,
  roundRect,
  toNorm,
  toPixels,
  zoomedSize,
} from "./cropMath";
import type { Handle, Rect, Size } from "./cropMath";

const FRAME: Size = { width: 6000, height: 4000 };

function expectRect(actual: Rect | NormRect, expected: Rect | NormRect, digits = 6) {
  expect(actual.x).toBeCloseTo(expected.x, digits);
  expect(actual.y).toBeCloseTo(expected.y, digits);
  expect(actual.width).toBeCloseTo(expected.width, digits);
  expect(actual.height).toBeCloseTo(expected.height, digits);
}

function insideBounds(rect: Rect, bounds: Size) {
  const eps = 1e-9;
  expect(rect.x).toBeGreaterThanOrEqual(-eps);
  expect(rect.y).toBeGreaterThanOrEqual(-eps);
  expect(rect.x + rect.width).toBeLessThanOrEqual(bounds.width + eps);
  expect(rect.y + rect.height).toBeLessThanOrEqual(bounds.height + eps);
}

describe("basics", () => {
  it("clamps with the upper bound winning when the range is empty", () => {
    expect(clamp(5, 0, 10)).toBe(5);
    expect(clamp(-1, 0, 10)).toBe(0);
    expect(clamp(11, 0, 10)).toBe(10);
    expect(clamp(5, 8, 3)).toBe(3);
  });

  it("normalises quarter turns", () => {
    expect(normaliseQuarterTurns(0)).toBe(0);
    expect(normaliseQuarterTurns(3)).toBe(3);
    expect(normaliseQuarterTurns(4)).toBe(0);
    expect(normaliseQuarterTurns(5)).toBe(1);
    expect(normaliseQuarterTurns(-1)).toBe(3);
    expect(normaliseQuarterTurns(-6)).toBe(2);
    expect(normaliseQuarterTurns(1.2)).toBe(1);
    expect(normaliseQuarterTurns(Number.NaN)).toBe(0);
  });

  it("swaps width and height for odd quarter turns only", () => {
    expect(rotatedSize(FRAME, 0)).toEqual(FRAME);
    expect(rotatedSize(FRAME, 1)).toEqual({ width: 4000, height: 6000 });
    expect(rotatedSize(FRAME, 2)).toEqual(FRAME);
    expect(rotatedSize(FRAME, 3)).toEqual({ width: 4000, height: 6000 });
    expect(rotatedSize(FRAME, -1)).toEqual({ width: 4000, height: 6000 });
  });

  it("knows aspect and orientation", () => {
    expect(aspectOf(FRAME)).toBe(1.5);
    expect(aspectOf({ width: 10, height: 0 })).toBe(1);
    expect(orientationOf(FRAME)).toBe("landscape");
    expect(orientationOf({ width: 4000, height: 6000 })).toBe("portrait");
    expect(orientationOf({ width: 100, height: 100 })).toBe("landscape");
  });

  it("uses 5% of the shorter side as the minimum crop", () => {
    expect(minCropSide(FRAME)).toBe(200);
    expect(minCropSide({ width: 4000, height: 6000 })).toBe(200);
  });

  it("fits content into a box, scaling up or down", () => {
    expect(fitSize({ width: 3200, height: 2133 }, { width: 1600, height: 1600 })).toEqual({
      width: 1600,
      height: 1066.5,
    });
    expect(fitSize({ width: 300, height: 200 }, { width: 900, height: 900 })).toEqual({ width: 900, height: 600 });
    expect(fitSize({ width: 2000, height: 3000 }, { width: 1000, height: 600 })).toEqual({ width: 400, height: 600 });
    expect(fitSize({ width: 0, height: 10 }, { width: 100, height: 100 })).toEqual({ width: 0, height: 0 });
  });

  it("zooms to one photo pixel per screen pixel", () => {
    const fitted = { width: 1350, height: 900 };
    expect(zoomedSize({ width: 6000, height: 4000 }, fitted, 1)).toEqual({ width: 6000, height: 4000, actual: true });
    expect(zoomedSize({ width: 6000, height: 4000 }, fitted, 2)).toEqual({ width: 3000, height: 2000, actual: true });
    expect(zoomedSize({ width: 6000, height: 4000 }, fitted, 0)).toEqual({ width: 6000, height: 4000, actual: true });
  });

  it("doubles a photo that 100% wouldn't bring closer", () => {
    const fitted = { width: 1350, height: 900 };
    expect(zoomedSize({ width: 1600, height: 1067 }, fitted, 1)).toEqual({ width: 2700, height: 1800, actual: false });
    expect(zoomedSize({ width: 3200, height: 2133 }, fitted, 2)).toEqual({ width: 2700, height: 1800, actual: false });
    expect(fitSize({ width: 10, height: 10 }, { width: 0, height: 100 })).toEqual({ width: 0, height: 0 });
  });
});

describe("conversions", () => {
  it("converts between normalised and pixel rects", () => {
    const norm = { x: 0.1, y: 0.25, width: 0.5, height: 0.5 };
    const px = toPixels(norm, FRAME);
    expect(px).toEqual({ x: 600, y: 1000, width: 3000, height: 2000 });
    expectRect(toNorm(px, FRAME), norm);
  });

  it("maps display pixels both ways", () => {
    const display = { width: 900, height: 600 };
    const rect = normToDisplay({ x: 0.5, y: 0.5, width: 0.25, height: 0.5 }, display);
    expect(rect).toEqual({ x: 450, y: 300, width: 225, height: 300 });
    expectRect(displayToNorm(rect, display), { x: 0.5, y: 0.5, width: 0.25, height: 0.5 });
  });

  it("falls back to the full frame for an empty frame", () => {
    expect(toNorm({ x: 1, y: 1, width: 1, height: 1 }, { width: 0, height: 0 })).toEqual(FULL_RECT);
  });

  it("turns around negative sizes and clamps into the unit square", () => {
    expectRect(normaliseRect({ x: 0.8, y: 0.6, width: -0.3, height: -0.2 }), { x: 0.5, y: 0.4, width: 0.3, height: 0.2 });
    expectRect(normaliseRect({ x: -0.2, y: 0.5, width: 0.5, height: 0.8 }), { x: 0, y: 0.5, width: 0.3, height: 0.5 });
    expectRect(normaliseRect({ x: 1.2, y: 0, width: 0.5, height: 1 }), { x: 1, y: 0, width: 0, height: 1 });
    expect(normaliseRect({ x: Number.NaN, y: 0, width: 1, height: 1 })).toEqual(FULL_RECT);
    expect(normaliseRect({ x: 0, y: 0, width: Number.POSITIVE_INFINITY, height: 1 })).toEqual(FULL_RECT);
  });

  it("rounds for the API without leaving the frame", () => {
    const r = roundRect({ x: 1 / 3, y: 2 / 3, width: 2 / 3, height: 1 / 3 });
    expect(r).toEqual({ x: 0.333333, y: 0.666667, width: 0.666667, height: 0.333333 });
    expect(r.x + r.width).toBeLessThanOrEqual(1 + 1e-9);
    expect(r.y + r.height).toBeLessThanOrEqual(1 + 1e-9);
    expect(roundRect({ x: 0.1234567, y: 0, width: 0.8765433, height: 1 }, 3)).toEqual({
      x: 0.123,
      y: 0,
      width: 0.877,
      height: 1,
    });
  });

  it("computes the output size in full-resolution pixels", () => {
    expect(outputSize(FULL_RECT, { width: 6192, height: 4128 })).toEqual({ width: 6192, height: 4128 });
    expect(outputSize({ x: 0.1, y: 0.1, width: 0.8, height: 0.8 }, { width: 6192, height: 4128 })).toEqual({
      width: 4954,
      height: 3302,
    });
    expect(outputSize({ x: 0, y: 0, width: 0, height: 0 }, FRAME)).toEqual({ width: 1, height: 1 });
  });
});

describe("clampRect and moveRect", () => {
  it("moves a rect back inside before shrinking it", () => {
    expect(clampRect({ x: 5500, y: -100, width: 1000, height: 1000 }, FRAME)).toEqual({
      x: 5000,
      y: 0,
      width: 1000,
      height: 1000,
    });
    expect(clampRect({ x: -10, y: 0, width: 7000, height: 5000 }, FRAME)).toEqual({ x: 0, y: 0, width: 6000, height: 4000 });
    expect(clampRect({ x: 0, y: 0, width: 10, height: 10 }, FRAME, 200)).toEqual({ x: 0, y: 0, width: 200, height: 200 });
  });

  it("stops a moved rect at the edges and keeps its size", () => {
    const start = { x: 1000, y: 1000, width: 2000, height: 1000 };
    expect(moveRect(start, 500, -200, FRAME)).toEqual({ x: 1500, y: 800, width: 2000, height: 1000 });
    expect(moveRect(start, 99999, 99999, FRAME)).toEqual({ x: 4000, y: 3000, width: 2000, height: 1000 });
    expect(moveRect(start, -99999, -99999, FRAME)).toEqual({ x: 0, y: 0, width: 2000, height: 1000 });
    expect(moveRect({ x: 0, y: 0, width: 6000, height: 4000 }, 100, 100, FRAME)).toEqual({
      x: 0,
      y: 0,
      width: 6000,
      height: 4000,
    });
  });
});

describe("resizeRect without an aspect lock", () => {
  const start = { x: 1000, y: 1000, width: 2000, height: 1000 };
  const options = { bounds: FRAME, aspect: null, min: 200 };

  const cases: Array<[Handle, number, number, Rect]> = [
    ["e", 300, 50, { x: 1000, y: 1000, width: 2300, height: 1000 }],
    ["w", -300, 50, { x: 700, y: 1000, width: 2300, height: 1000 }],
    ["n", 50, -300, { x: 1000, y: 700, width: 2000, height: 1300 }],
    ["s", 50, 300, { x: 1000, y: 1000, width: 2000, height: 1300 }],
    ["ne", 100, -100, { x: 1000, y: 900, width: 2100, height: 1100 }],
    ["nw", -100, -100, { x: 900, y: 900, width: 2100, height: 1100 }],
    ["se", 100, 100, { x: 1000, y: 1000, width: 2100, height: 1100 }],
    ["sw", -100, 100, { x: 900, y: 1000, width: 2100, height: 1100 }],
  ];

  it.each(cases)("drags the %s handle", (handle, dx, dy, expected) => {
    expectRect(resizeRect(start, handle, dx, dy, options), expected);
  });

  it("stops at the frame edges", () => {
    expectRect(resizeRect(start, "se", 99999, 99999, options), { x: 1000, y: 1000, width: 5000, height: 3000 });
    expectRect(resizeRect(start, "nw", -99999, -99999, options), { x: 0, y: 0, width: 3000, height: 2000 });
  });

  it("never gets smaller than the minimum or turns inside out", () => {
    expectRect(resizeRect(start, "e", -99999, 0, options), { x: 1000, y: 1000, width: 200, height: 1000 });
    expectRect(resizeRect(start, "w", 99999, 0, options), { x: 2800, y: 1000, width: 200, height: 1000 });
    expectRect(resizeRect(start, "n", 0, 99999, options), { x: 1000, y: 1800, width: 2000, height: 200 });
    expectRect(resizeRect(start, "s", 0, -99999, options), { x: 1000, y: 1000, width: 2000, height: 200 });
  });
});

describe("resizeRect with an aspect lock", () => {
  const square = { x: 1000, y: 1000, width: 2000, height: 2000 };
  const options = { bounds: FRAME, aspect: 1, min: 200 };

  it("scales corners about the opposite corner, keeping the aspect", () => {
    const r = resizeRect(square, "se", 400, 400, options);
    expectRect(r, { x: 1000, y: 1000, width: 2400, height: 2400 });
    const nw = resizeRect(square, "nw", -300, -300, options);
    expectRect(nw, { x: 700, y: 700, width: 2300, height: 2300 });
    // Bottom-right corner stays put.
    expect(nw.x + nw.width).toBeCloseTo(3000);
    expect(nw.y + nw.height).toBeCloseTo(3000);
  });

  it("follows the pointer along the diagonal", () => {
    // Moving only sideways still grows a corner, by half as much for a square.
    expectRect(resizeRect(square, "se", 400, 0, options), { x: 1000, y: 1000, width: 2200, height: 2200 });
    // Moving across the diagonal does nothing.
    expectRect(resizeRect(square, "se", 300, -300, options), square);
  });

  it("keeps the aspect for non-square locks", () => {
    const start = { x: 0, y: 0, width: 3000, height: 2000 };
    const r = resizeRect(start, "se", 600, 600, { bounds: FRAME, aspect: 1.5, min: 200 });
    expect(r.width / r.height).toBeCloseTo(1.5, 9);
    expect(r.x).toBe(0);
    expect(r.y).toBe(0);
    expect(r.width).toBeGreaterThan(3000);
  });

  it("stops at whichever edge comes first", () => {
    const r = resizeRect(square, "se", 99999, 99999, options);
    // Room is 5000 across but only 3000 down.
    expectRect(r, { x: 1000, y: 1000, width: 3000, height: 3000 });
    insideBounds(r, FRAME);
    const nw = resizeRect(square, "nw", -99999, -99999, options);
    expectRect(nw, { x: 0, y: 0, width: 3000, height: 3000 });
  });

  it("keeps the locked minimum", () => {
    const r = resizeRect(square, "se", -99999, -99999, options);
    expectRect(r, { x: 1000, y: 1000, width: 200, height: 200 });
    const wide = resizeRect({ x: 0, y: 0, width: 3000, height: 1500 }, "se", -99999, -99999, {
      bounds: FRAME,
      aspect: 2,
      min: 200,
    });
    // The short side reaches the minimum, the long side follows the aspect.
    expectRect(wide, { x: 0, y: 0, width: 400, height: 200 });
  });

  it("scales edges about the middle of the opposite edge", () => {
    const e = resizeRect(square, "e", 400, 0, options);
    expectRect(e, { x: 1000, y: 800, width: 2400, height: 2400 });
    const n = resizeRect(square, "n", 0, -400, options);
    expectRect(n, { x: 800, y: 600, width: 2400, height: 2400 });
    const w = resizeRect(square, "w", 200, 0, options);
    expectRect(w, { x: 1200, y: 1100, width: 1800, height: 1800 });
    const s = resizeRect(square, "s", 0, -200, options);
    expectRect(s, { x: 1100, y: 1000, width: 1800, height: 1800 });
  });

  it("shifts an edge-scaled crop sideways to stay inside", () => {
    const top = { x: 0, y: 0, width: 1000, height: 1000 };
    const r = resizeRect(top, "e", 2000, 0, options);
    expectRect(r, { x: 0, y: 0, width: 3000, height: 3000 });
    insideBounds(r, FRAME);
    // Height caps the growth: the frame is only 4000 tall.
    expectRect(resizeRect(top, "e", 99999, 0, options), { x: 0, y: 0, width: 4000, height: 4000 });
  });

  it("stays inside the frame for any drag", () => {
    const handles: Handle[] = ["n", "ne", "e", "se", "s", "sw", "w", "nw"];
    const starts = [square, { x: 0, y: 0, width: 600, height: 400 }, { x: 5000, y: 3000, width: 1000, height: 1000 }];
    for (const aspect of [null, 1, 1.5, 0.8, 16 / 9]) {
      for (const start of starts) {
        for (const handle of handles) {
          for (const [dx, dy] of [
            [5000, 5000],
            [-5000, -5000],
            [3000, -1000],
            [-700, 2500],
            [0, 0],
          ]) {
            const s = aspect ? fitAspect(start, aspect, FRAME, 200) : start;
            const r = resizeRect(s, handle, dx, dy, { bounds: FRAME, aspect, min: 200 });
            insideBounds(r, FRAME);
            expect(Math.min(r.width, r.height)).toBeGreaterThanOrEqual(200 - 1e-6);
            if (aspect) expect(r.width / r.height).toBeCloseTo(aspect, 6);
          }
        }
      }
    }
  });
});

describe("centredAspectRect and fitAspect", () => {
  it("finds the largest centred rect of an aspect", () => {
    expectRect(centredAspectRect(FRAME, 1), { x: 1000, y: 0, width: 4000, height: 4000 });
    expectRect(centredAspectRect(FRAME, 16 / 9), { x: 0, y: 312.5, width: 6000, height: 3375 });
    expectRect(centredAspectRect(FRAME, 1.5, 0.8), { x: 600, y: 400, width: 4800, height: 3200 });
  });

  it("centres on a point and moves back inside", () => {
    expectRect(centredAspectRect(FRAME, 1, 0.5, { x: 500, y: 500 }), { x: 0, y: 0, width: 2000, height: 2000 });
    expectRect(centredAspectRect(FRAME, 1, 0.5, { x: 3500, y: 2000 }), { x: 2500, y: 1000, width: 2000, height: 2000 });
  });

  it("re-shapes keeping centre and area", () => {
    const start = { x: 1500, y: 1000, width: 3000, height: 2000 };
    const r = fitAspect(start, 2 / 3, FRAME);
    expect(r.width / r.height).toBeCloseTo(2 / 3, 9);
    expect(r.width * r.height).toBeCloseTo(6_000_000, 3);
    expect(r.x + r.width / 2).toBeCloseTo(3000, 6);
    expect(r.y + r.height / 2).toBeCloseTo(2000, 6);
  });

  it("shrinks to fit the frame and respects the minimum", () => {
    const r = fitAspect({ x: 0, y: 0, width: 6000, height: 4000 }, 1, FRAME);
    expectRect(r, { x: 1000, y: 0, width: 4000, height: 4000 });
    const tiny = fitAspect({ x: 100, y: 100, width: 10, height: 10 }, 1, FRAME, 200);
    expect(tiny.width).toBeCloseTo(200);
    expect(tiny.height).toBeCloseTo(200);
    expectRect(fitAspect({ x: 1, y: 2, width: 3, height: 4 }, 0, FRAME), { x: 1, y: 2, width: 3, height: 4 });
  });
});

describe("rotation and flipping", () => {
  const rect = { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };

  it("turns a crop with the picture", () => {
    expectRect(rotateNormRect(rect, "cw"), { x: 0.4, y: 0.1, width: 0.4, height: 0.3 });
    expectRect(rotateNormRect(rect, "ccw"), { x: 0.2, y: 0.6, width: 0.4, height: 0.3 });
  });

  it("undoes a turn with the opposite turn, and four turns go full circle", () => {
    expectRect(rotateNormRect(rotateNormRect(rect, "cw"), "ccw"), rect);
    let r: NormRect = rect;
    for (let i = 0; i < 4; i += 1) r = rotateNormRect(r, "cw");
    expectRect(r, rect);
  });

  it("mirrors a crop and back", () => {
    expectRect(flipNormRect(rect), { x: 0.6, y: 0.2, width: 0.3, height: 0.4 });
    expectRect(flipNormRect(flipNormRect(rect)), rect);
  });

  it("counts quarter turns the other way while flipped", () => {
    expect(rotateTurns(0, false, "cw")).toBe(1);
    expect(rotateTurns(3, false, "cw")).toBe(0);
    expect(rotateTurns(0, false, "ccw")).toBe(3);
    expect(rotateTurns(0, true, "cw")).toBe(3);
    expect(rotateTurns(1, true, "ccw")).toBe(2);
  });

  it("builds CSS transforms with the rotation applied first", () => {
    expect(imageTransform(0, false)).toBe("none");
    expect(imageTransform(1, false)).toBe("rotate(90deg)");
    expect(imageTransform(2, true)).toBe("scaleX(-1) rotate(180deg)");
    expect(imageTransform(5, true)).toBe("scaleX(-1) rotate(90deg)");
    expect(imageTransform(0, true)).toBe("scaleX(-1)");
  });

  it("sizes the image element so a quarter turn fills the frame", () => {
    expect(imageBox({ width: 600, height: 900 }, 1)).toEqual({ x: -150, y: 150, width: 900, height: 600 });
    expect(imageBox({ width: 900, height: 600 }, 2)).toEqual({ x: 0, y: 0, width: 900, height: 600 });
  });
});

/**
 * Model of the backend: the displayed frame is the oriented source turned `turns` times
 * clockwise, then mirrored when `flip`. Maps a normalised point in the displayed frame back
 * to the source.
 */
function displayToSource(u: number, v: number, turns: number, flip: boolean): [number, number] {
  let x = flip ? 1 - u : u;
  let y = v;
  for (let i = 0; i < normaliseQuarterTurns(turns); i += 1) {
    // Undo one clockwise turn: (x, y) in the turned frame came from (y, 1 - x).
    [x, y] = [y, 1 - x];
  }
  return [x, y];
}

function rectToSource(rect: NormRect, turns: number, flip: boolean): NormRect {
  const a = displayToSource(rect.x, rect.y, turns, flip);
  const b = displayToSource(rect.x + rect.width, rect.y + rect.height, turns, flip);
  return {
    x: Math.min(a[0], b[0]),
    y: Math.min(a[1], b[1]),
    width: Math.abs(a[0] - b[0]),
    height: Math.abs(a[1] - b[1]),
  };
}

/** Apply a CSS transform list made by imageTransform to a centred point (y grows down). */
function applyCss(transform: string, px: number, py: number): [number, number] {
  const fns = transform === "none" ? [] : (transform.match(/[a-zA-Z]+\([^)]*\)/g) ?? []);
  let x = px;
  let y = py;
  // The right-most function applies first.
  for (const fn of [...fns].reverse()) {
    if (fn.startsWith("scaleX")) {
      x = -x;
    } else {
      const deg = Number(/rotate\((-?\d+)deg\)/.exec(fn)?.[1] ?? 0);
      const t = (deg * Math.PI) / 180;
      [x, y] = [x * Math.cos(t) - y * Math.sin(t), x * Math.sin(t) + y * Math.cos(t)];
    }
  }
  return [x, y];
}

describe("agreement with the backend's rotate-then-flip order", () => {
  it("keeps covering the same part of the photo through any rotate and flip sequence", () => {
    const steps = ["cw", "flip", "cw", "ccw", "flip", "ccw", "ccw", "cw", "flip", "cw"] as const;
    let rect: NormRect = { x: 0.12, y: 0.3, width: 0.4, height: 0.25 };
    let turns = 0;
    let flip = false;
    const source = rectToSource(rect, turns, flip);
    for (const step of steps) {
      if (step === "flip") {
        rect = flipNormRect(rect);
        flip = !flip;
      } else {
        rect = rotateNormRect(rect, step);
        turns = rotateTurns(turns, flip, step);
      }
      expectRect(rectToSource(rect, turns, flip), source, 9);
    }
  });

  it("draws the image the way the backend renders it", () => {
    // A source point near the top-left, in centred coordinates of a square image.
    const [sx, sy] = [-0.4, -0.3];
    for (let turns = 0; turns < 4; turns += 1) {
      for (const flip of [false, true]) {
        const [cx, cy] = applyCss(imageTransform(turns, flip), sx, sy);
        // Backend: turn the normalised point clockwise `turns` times, then mirror.
        let [u, v] = [sx + 0.5, sy + 0.5];
        for (let i = 0; i < turns; i += 1) [u, v] = [1 - v, u];
        if (flip) u = 1 - u;
        expect(cx + 0.5).toBeCloseTo(u, 9);
        expect(cy + 0.5).toBeCloseTo(v, 9);
      }
    }
  });
});

describe("aspect presets", () => {
  it("lists the presets in order", () => {
    expect(ASPECT_PRESETS.map((p) => p.label)).toEqual([
      "Free",
      "Original",
      "1:1",
      "4:5",
      "3:2",
      "16:9",
      "35 mm",
      "50 mm",
      "85 mm",
      "135 mm",
    ]);
    expect(presetById("85mm")).toMatchObject({ kind: "focal", focalMm: 85 });
    expect(presetById("16:9").ratio).toBeCloseTo(16 / 9);
  });

  it("gives long-over-short ratios, taking the photo's own for Original and focal crops", () => {
    expect(presetLongRatio(presetById("free"), FRAME)).toBeNull();
    expect(presetLongRatio(presetById("4:5"), FRAME)).toBe(1.25);
    expect(presetLongRatio(presetById("original"), { width: 4000, height: 6000 })).toBe(1.5);
    expect(presetLongRatio(presetById("35mm"), { width: 4000, height: 3000 })).toBeCloseTo(4 / 3);
  });

  it("orients a ratio", () => {
    expect(orientedRatio(1.5, "landscape")).toBe(1.5);
    expect(orientedRatio(1.5, "portrait")).toBeCloseTo(2 / 3);
    expect(presetAspect(presetById("4:5"), FRAME, "portrait")).toBeCloseTo(0.8);
    expect(presetAspect(presetById("4:5"), FRAME, null)).toBe(1.25);
    expect(presetAspect(presetById("free"), FRAME, "landscape")).toBeNull();
  });

  it("only swaps non-square ratios", () => {
    expect(canSwapOrientation(presetById("3:2"), FRAME)).toBe(true);
    expect(canSwapOrientation(presetById("original"), FRAME)).toBe(true);
    expect(canSwapOrientation(presetById("original"), { width: 1000, height: 1000 })).toBe(false);
    expect(canSwapOrientation(presetById("1:1"), FRAME)).toBe(false);
    expect(canSwapOrientation(presetById("free"), FRAME)).toBe(false);
    expect(canSwapOrientation(presetById("35mm"), FRAME)).toBe(false);
  });

  it("scales a focal crop from the photo's own focal length", () => {
    expect(focalCropScale(28, 35)).toBeCloseTo(0.8);
    expect(focalCropScale(28, 50)).toBeCloseTo(0.56);
    expect(focalCropScale(24, 85)).toBeCloseTo(24 / 85);
    expect(focalCropScale(50, 135)).toBeCloseTo(50 / 135);
  });

  it("offers only targets longer than the photo, up to four times its focal length", () => {
    expect(focalCropScale(35, 35)).toBeNull();
    expect(focalCropScale(50, 35)).toBeNull();
    expect(focalCropScale(28, 135)).toBeNull();
    expect(focalCropScale(33.75, 135)).toBeCloseTo(0.25);
    expect(focalCropScale(33, 135)).toBeNull();
    expect(focalCropScale(28, 0)).toBeNull();
    const offered = (mm: number) => presetsFor(mm).filter((p) => p.kind === "focal").map((p) => p.label);
    expect(offered(24)).toEqual(["35 mm", "50 mm", "85 mm"]);
    expect(offered(28)).toEqual(["35 mm", "50 mm", "85 mm"]);
    expect(offered(35)).toEqual(["50 mm", "85 mm", "135 mm"]);
    expect(offered(50)).toEqual(["85 mm", "135 mm"]);
    expect(offered(85)).toEqual(["135 mm"]);
    expect(offered(135)).toEqual([]);
    expect(offered(8)).toEqual([]);
    // The ratios are always there.
    expect(presetsFor(135).map((p) => p.label)).toEqual(["Free", "Original", "1:1", "4:5", "3:2", "16:9"]);
  });

  it("has no focal crops when the photo's focal length is unknown, rather than assuming one", () => {
    for (const unknown of [null, undefined, 0, -28, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(focalCropScale(unknown, 50)).toBeNull();
      expect(presetsFor(unknown).some((p) => p.kind === "focal")).toBe(false);
    }
    expect(applyPreset(presetById("50mm"), toPixels(FULL_RECT, FRAME), FRAME, null)).toBeNull();
  });

  it("makes centred focal crops at the photo's proportions", () => {
    const r35 = applyPreset(presetById("35mm"), toPixels(FULL_RECT, FRAME), FRAME, 28)!;
    expect(r35.orientation).toBe("landscape");
    expectRect(toNorm(r35.rect, FRAME), { x: 0.1, y: 0.1, width: 0.8, height: 0.8 });
    // Centred on the frame, wherever the current crop is.
    const r50 = applyPreset(presetById("50mm"), { x: 0, y: 0, width: 100, height: 100 }, FRAME, 28)!;
    expectRect(toNorm(r50.rect, FRAME), { x: 0.22, y: 0.22, width: 0.56, height: 0.56 });
    const tall = { width: 4000, height: 6000 };
    const r85 = applyPreset(presetById("85mm"), toPixels(FULL_RECT, tall), tall, 42.5)!;
    expect(r85.orientation).toBe("portrait");
    expectRect(toNorm(r85.rect, tall), { x: 0.25, y: 0.25, width: 0.5, height: 0.5 });
    expect(r85.rect.width / r85.rect.height).toBeCloseTo(4000 / 6000, 9);
    // Too long for a 28 mm photo.
    expect(applyPreset(presetById("135mm"), toPixels(FULL_RECT, FRAME), FRAME, 28)).toBeNull();
  });

  it("makes the largest ratio crop around the current crop", () => {
    const current = { x: 3000, y: 0, width: 3000, height: 2000 };
    const r = applyPreset(presetById("1:1"), current, FRAME, null)!;
    expect(r.orientation).toBe("landscape");
    // Centred on x = 4500 but pushed back inside the right edge.
    expectRect(r.rect, { x: 2000, y: 0, width: 4000, height: 4000 });
    const portrait = applyPreset(presetById("3:2"), toPixels(FULL_RECT, { width: 4000, height: 6000 }), { width: 4000, height: 6000 }, null)!;
    expect(portrait.orientation).toBe("portrait");
    expectRect(portrait.rect, { x: 0, y: 0, width: 4000, height: 6000 });
  });

  it("leaves a free crop alone", () => {
    const current = { x: 10, y: 20, width: 300, height: 400 };
    expect(applyPreset(presetById("free"), current, FRAME, null)).toEqual({ rect: current, orientation: null });
  });
});

describe("describeRatio", () => {
  it("names common ratios either way round", () => {
    expect(describeRatio(6000, 4000)).toBe("3:2");
    expect(describeRatio(4000, 6000)).toBe("2:3");
    expect(describeRatio(4128, 4128)).toBe("1:1");
    expect(describeRatio(4000, 5000)).toBe("4:5");
    expect(describeRatio(5000, 4000)).toBe("5:4");
    expect(describeRatio(1920, 1080)).toBe("16:9");
    expect(describeRatio(4000, 3000)).toBe("4:3");
    expect(describeRatio(4127, 4128)).toBe("1:1");
  });

  it("falls back to a decimal ratio", () => {
    expect(describeRatio(1430, 1000)).toBe("1.43:1");
    expect(describeRatio(1000, 2900)).toBe("1:2.90");
    expect(describeRatio(0, 100)).toBe("");
  });
});
