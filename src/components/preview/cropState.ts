/**
 * Crop editor state as a pure reducer: the rectangle, rotation, flip and aspect lock change
 * together, so every action keeps them consistent (a rotation turns the rectangle with the
 * picture and swaps a locked aspect).
 */
import type { NormRect } from "../../lib/types";
import {
  FULL_RECT,
  applyPreset,
  canSwapOrientation,
  fitAspect,
  flipNormRect,
  minCropSide,
  normaliseRect,
  presetAspect,
  presetById,
  rotateNormRect,
  rotateTurns,
  toNorm,
  toPixels,
} from "./cropMath";
import type { AspectPresetId, Orientation, QuarterTurns, RotateDirection, Size } from "./cropMath";

export interface CropState {
  /** Normalised in the displayed (rotated, flipped) frame. */
  rect: NormRect;
  turns: QuarterTurns;
  flip: boolean;
  preset: AspectPresetId;
  /** Orientation of a locked aspect; null when the crop is free. */
  orientation: Orientation | null;
}

export const INITIAL_CROP_STATE: CropState = {
  rect: FULL_RECT,
  turns: 0,
  flip: false,
  preset: "free",
  orientation: null,
};

/** `frame` is always the frame in pixels for the state's current rotation. */
export type CropAction =
  | { type: "setRect"; rect: NormRect }
  | { type: "rotate"; direction: RotateDirection }
  | { type: "flip" }
  /** `nativeFocalMm` is the photo's 35 mm-equivalent focal length, which focal presets scale from. */
  | { type: "preset"; id: AspectPresetId; frame: Size; nativeFocalMm: number | null }
  | { type: "swapOrientation"; frame: Size }
  | { type: "refit"; frame: Size }
  | { type: "reset" };

function otherOrientation(orientation: Orientation): Orientation {
  return orientation === "landscape" ? "portrait" : "landscape";
}

/** Locked width / height in pixels for `state` in `frame`, or null when free. */
export function lockedAspect(state: CropState, frame: Size): number | null {
  const preset = presetById(state.preset);
  if (preset.kind === "free") return null;
  return presetAspect(preset, frame, state.orientation);
}

export function cropReducer(state: CropState, action: CropAction): CropState {
  switch (action.type) {
    case "setRect":
      return { ...state, rect: normaliseRect(action.rect) };

    case "rotate":
      return {
        ...state,
        rect: rotateNormRect(state.rect, action.direction),
        turns: rotateTurns(state.turns, state.flip, action.direction),
        orientation: state.orientation ? otherOrientation(state.orientation) : null,
      };

    case "flip":
      return { ...state, rect: flipNormRect(state.rect), flip: !state.flip };

    case "preset": {
      const preset = presetById(action.id);
      const result = applyPreset(preset, toPixels(state.rect, action.frame), action.frame, action.nativeFocalMm);
      // A focal crop this photo can't make (its focal length is unknown, or the target too long).
      if (!result) return state;
      return {
        ...state,
        preset: preset.id,
        orientation: result.orientation,
        rect: normaliseRect(toNorm(result.rect, action.frame)),
      };
    }

    case "swapOrientation": {
      const preset = presetById(state.preset);
      if (!state.orientation || !canSwapOrientation(preset, action.frame)) return state;
      const orientation = otherOrientation(state.orientation);
      const aspect = presetAspect(preset, action.frame, orientation);
      if (aspect === null) return state;
      const rect = fitAspect(toPixels(state.rect, action.frame), aspect, action.frame, minCropSide(action.frame));
      return { ...state, orientation, rect: normaliseRect(toNorm(rect, action.frame)) };
    }

    case "refit": {
      // The frame's true proportions arrived late (preview or metadata loaded): keep a locked
      // crop exactly at its aspect.
      const aspect = lockedAspect(state, action.frame);
      if (aspect === null) return state;
      const px = toPixels(state.rect, action.frame);
      if (px.height > 0 && Math.abs(px.width / px.height - aspect) / aspect < 1e-4) return state;
      const rect = fitAspect(px, aspect, action.frame, minCropSide(action.frame));
      return { ...state, rect: normaliseRect(toNorm(rect, action.frame)) };
    }

    case "reset":
      return INITIAL_CROP_STATE;
  }
}
