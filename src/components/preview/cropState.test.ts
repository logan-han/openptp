import { describe, expect, it } from "vitest";

import type { NormRect } from "../../lib/types";
import { FULL_RECT, normaliseQuarterTurns, rotatedSize, toPixels } from "./cropMath";
import type { Size } from "./cropMath";
import { INITIAL_CROP_STATE, cropReducer, lockedAspect } from "./cropState";
import type { CropAction, CropState } from "./cropState";

const SOURCE: Size = { width: 6000, height: 4000 };

function frameOf(state: CropState): Size {
  return rotatedSize(SOURCE, state.turns);
}

function run(actions: Array<CropAction | ((s: CropState) => CropAction)>, start = INITIAL_CROP_STATE): CropState {
  return actions.reduce<CropState>((s, a) => cropReducer(s, typeof a === "function" ? a(s) : a), start);
}

function pixelAspect(state: CropState): number {
  const px = toPixels(state.rect, frameOf(state));
  return px.width / px.height;
}

function expectRect(actual: NormRect, expected: NormRect, digits = 6) {
  expect(actual.x).toBeCloseTo(expected.x, digits);
  expect(actual.y).toBeCloseTo(expected.y, digits);
  expect(actual.width).toBeCloseTo(expected.width, digits);
  expect(actual.height).toBeCloseTo(expected.height, digits);
}

/** Source region (normalised) covered by the crop, modelling the backend's rotate-then-flip. */
function sourceRegion(state: CropState): NormRect {
  const back = (u: number, v: number): [number, number] => {
    let x = state.flip ? 1 - u : u;
    let y = v;
    for (let i = 0; i < normaliseQuarterTurns(state.turns); i += 1) [x, y] = [y, 1 - x];
    return [x, y];
  };
  const a = back(state.rect.x, state.rect.y);
  const b = back(state.rect.x + state.rect.width, state.rect.y + state.rect.height);
  return { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), width: Math.abs(a[0] - b[0]), height: Math.abs(a[1] - b[1]) };
}

describe("cropReducer", () => {
  it("starts with the whole photo, unrotated and free", () => {
    expect(INITIAL_CROP_STATE).toEqual({ rect: FULL_RECT, turns: 0, flip: false, preset: "free", orientation: null });
    expect(lockedAspect(INITIAL_CROP_STATE, SOURCE)).toBeNull();
  });

  it("tidies rectangles it is given", () => {
    const s = cropReducer(INITIAL_CROP_STATE, { type: "setRect", rect: { x: 0.9, y: 0.5, width: 0.4, height: -0.2 } });
    expectRect(s.rect, { x: 0.9, y: 0.3, width: 0.1, height: 0.2 });
  });

  it("locks 1:1 to a square in pixels, around the current crop", () => {
    const s = run([(st) => ({ type: "preset", id: "1:1", frame: frameOf(st), nativeFocalMm: null })]);
    expect(s.preset).toBe("1:1");
    expect(s.orientation).toBe("landscape");
    expect(pixelAspect(s)).toBeCloseTo(1, 9);
    expectRect(s.rect, { x: 1 / 6, y: 0, width: 2 / 3, height: 1 });
    expect(lockedAspect(s, frameOf(s))).toBe(1);
  });

  it("frames the photo as a longer lens would, from its own focal length", () => {
    const s35 = run([(st) => ({ type: "preset", id: "35mm", frame: frameOf(st), nativeFocalMm: 28 })]);
    expect(s35.preset).toBe("35mm");
    expectRect(s35.rect, { x: 0.1, y: 0.1, width: 0.8, height: 0.8 });
    expect(lockedAspect(s35, frameOf(s35))).toBeCloseTo(1.5);
    const s50 = cropReducer(s35, { type: "preset", id: "50mm", frame: frameOf(s35), nativeFocalMm: 28 });
    expectRect(s50.rect, { x: 0.22, y: 0.22, width: 0.56, height: 0.56 });
    const s135 = cropReducer(s50, { type: "preset", id: "135mm", frame: frameOf(s50), nativeFocalMm: 50 });
    const k = 50 / 135;
    expectRect(s135.rect, { x: (1 - k) / 2, y: (1 - k) / 2, width: k, height: k });
    expect(pixelAspect(s135)).toBeCloseTo(1.5, 9);
  });

  it("ignores a focal crop the photo can't make", () => {
    const square = run([(st) => ({ type: "preset", id: "1:1", frame: frameOf(st), nativeFocalMm: null })]);
    // Focal length unknown, the target not longer, or more than four times it.
    expect(cropReducer(square, { type: "preset", id: "50mm", frame: frameOf(square), nativeFocalMm: null })).toBe(square);
    expect(cropReducer(square, { type: "preset", id: "35mm", frame: frameOf(square), nativeFocalMm: 35 })).toBe(square);
    expect(cropReducer(square, { type: "preset", id: "135mm", frame: frameOf(square), nativeFocalMm: 28 })).toBe(square);
  });

  it("turns the crop and a locked aspect with the picture", () => {
    const s = run([
      (st) => ({ type: "preset", id: "3:2", frame: frameOf(st), nativeFocalMm: null }),
      (st) => ({ type: "preset", id: "16:9", frame: frameOf(st), nativeFocalMm: null }),
      { type: "rotate", direction: "cw" },
    ]);
    expect(s.turns).toBe(1);
    expect(s.orientation).toBe("portrait");
    expect(pixelAspect(s)).toBeCloseTo(9 / 16, 6);
    expect(lockedAspect(s, frameOf(s))).toBeCloseTo(9 / 16, 9);
  });

  it("counts turns backwards while flipped so the picture turns the way it looks", () => {
    const flipped = run([{ type: "flip" }, { type: "rotate", direction: "cw" }]);
    expect(flipped.flip).toBe(true);
    expect(flipped.turns).toBe(3);
    const back = cropReducer(flipped, { type: "rotate", direction: "ccw" });
    expect(back.turns).toBe(0);
  });

  it("keeps covering the same part of the photo through rotations and flips", () => {
    const start = run([
      (st) => ({ type: "preset", id: "4:5", frame: frameOf(st), nativeFocalMm: null }),
      { type: "setRect", rect: { x: 0.05, y: 0.1, width: 0.5, height: 0.6 } },
    ]);
    const region = sourceRegion(start);
    let s = start;
    for (const action of [
      { type: "rotate", direction: "cw" },
      { type: "flip" },
      { type: "rotate", direction: "cw" },
      { type: "rotate", direction: "ccw" },
      { type: "flip" },
      { type: "rotate", direction: "ccw" },
    ] as CropAction[]) {
      s = cropReducer(s, action);
      expectRect(sourceRegion(s), region, 9);
    }
  });

  it("swaps a locked ratio between landscape and portrait, keeping its centre", () => {
    const landscape = run([
      (st) => ({ type: "preset", id: "3:2", frame: frameOf(st), nativeFocalMm: null }),
      { type: "setRect", rect: { x: 0.25, y: 0.25, width: 0.5, height: 0.5 } },
    ]);
    const portrait = cropReducer(landscape, { type: "swapOrientation", frame: frameOf(landscape) });
    expect(portrait.orientation).toBe("portrait");
    expect(pixelAspect(portrait)).toBeCloseTo(2 / 3, 9);
    expect(portrait.rect.x + portrait.rect.width / 2).toBeCloseTo(0.5, 9);
    expect(portrait.rect.y + portrait.rect.height / 2).toBeCloseTo(0.5, 9);
    const again = cropReducer(portrait, { type: "swapOrientation", frame: frameOf(portrait) });
    expect(again.orientation).toBe("landscape");
    expect(pixelAspect(again)).toBeCloseTo(1.5, 9);
  });

  it("refuses to swap free, square and focal crops", () => {
    const free = cropReducer(INITIAL_CROP_STATE, { type: "swapOrientation", frame: SOURCE });
    expect(free).toBe(INITIAL_CROP_STATE);
    const square = run([(st) => ({ type: "preset", id: "1:1", frame: frameOf(st), nativeFocalMm: null })]);
    expect(cropReducer(square, { type: "swapOrientation", frame: SOURCE })).toBe(square);
    const focal = run([(st) => ({ type: "preset", id: "35mm", frame: frameOf(st), nativeFocalMm: 28 })]);
    expect(cropReducer(focal, { type: "swapOrientation", frame: SOURCE })).toBe(focal);
  });

  it("re-fits a locked crop when the frame's real proportions arrive", () => {
    // Locked on a 4:3 guess, then the frame turns out to be 3:2.
    const guess = { width: 4000, height: 3000 };
    const locked = cropReducer(INITIAL_CROP_STATE, { type: "preset", id: "1:1", frame: guess, nativeFocalMm: null });
    const refit = cropReducer(locked, { type: "refit", frame: SOURCE });
    expect(pixelAspect(refit)).toBeCloseTo(1, 9);
    // Nothing to do when it already fits, or when the crop is free.
    expect(cropReducer(refit, { type: "refit", frame: SOURCE })).toBe(refit);
    expect(cropReducer(INITIAL_CROP_STATE, { type: "refit", frame: SOURCE })).toBe(INITIAL_CROP_STATE);
  });

  it("resets everything", () => {
    const s = run([{ type: "rotate", direction: "cw" }, { type: "flip" }, { type: "setRect", rect: { x: 0.1, y: 0.1, width: 0.2, height: 0.2 } }]);
    expect(cropReducer(s, { type: "reset" })).toEqual(INITIAL_CROP_STATE);
  });
});
