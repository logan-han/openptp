/**
 * Crop editor: a crop rectangle over the preview (handles, drag to move, keyboard nudging),
 * aspect presets including crops that frame the photo as a longer lens would (35 to 135 mm,
 * scaled from its own focal length), quarter-turn rotation and flip, and the save panel.
 * Saving calls `api.cropAndSave`; the original is only deleted when the user ticks the box,
 * and the backend only deletes after the crop is safely on disk.
 */
import {
  FlipHorizontal2,
  FolderOpen,
  RectangleHorizontal,
  RectangleVertical,
  RotateCcw,
  RotateCw,
  TriangleAlert,
} from "lucide-react";
import { memo, useCallback, useEffect, useId, useReducer, useRef, useState } from "react";
import type { CSSProperties, KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent } from "react";

import { api } from "../../lib/api";
import { shortenPath } from "../../lib/paths";
import { CROP_QUALITY_MAX, CROP_QUALITY_MIN, DEFAULT_SETTINGS } from "../../lib/settings";
import type { ApiError, CropRequest, CropResult, NormRect, PhotoItem, Settings } from "../../lib/types";
import {
  HANDLES,
  canSwapOrientation,
  describeRatio,
  fitSize,
  imageBox,
  imageTransform,
  minCropSide,
  moveRect,
  normToDisplay,
  outputSize,
  presetById,
  presetsFor,
  resizeRect,
  rotatedSize,
  roundRect,
  toNorm,
  toPixels,
} from "./cropMath";
import type { AspectPresetId, Handle, Orientation, Rect, RotateDirection, Size } from "./cropMath";
import { INITIAL_CROP_STATE, cropReducer, lockedAspect } from "./cropState";
import { asApiError, focalCropTip, formatDimensions, formatMegapixels, listNames } from "./format";
import { useDelayedFlag, useElementSize, useFrameCallback, useItemMetadata, useLatest, useStableCallback } from "./hooks";
import { destructiveButton } from "../common/destructive";
import { checkCropFileName, cropSource, defaultCropFileName, primaryFile, previewSrc, thumbnailSrc } from "./media";
import { IconButton, Spinner, cx, isActivatableTarget, isEditableTarget } from "./ui";
import "./crop.css";

export interface CropEditorProps {
  item: PhotoItem;
  session: number;
  /** The camera supports DeleteObject; offers "delete the original" when true. */
  canDelete: boolean;
  settings: Settings;
  /** Natural size of the oriented preview when the viewer has already loaded it. */
  initialPreviewSize?: Size | null;
  onCancel(): void;
  onSaved(result: CropResult): void;
}

/** Room around the picture so handles on its edges stay easy to grab. */
const STAGE_PADDING = 28;
/** How long the thirds grid stays up after a keyboard nudge. */
const GRID_LINGER_MS = 700;
/** Proportions to lay out with before anything has loaded. */
const FALLBACK_SOURCE: Size = { width: 3000, height: 2000 };

const HANDLE_LABELS: Record<Handle, string> = {
  nw: "Top-left corner",
  n: "Top edge",
  ne: "Top-right corner",
  e: "Right edge",
  se: "Bottom-right corner",
  s: "Bottom edge",
  sw: "Bottom-left corner",
  w: "Left edge",
};

const ARROWS: Record<string, [number, number]> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

function clampQuality(value: number): number {
  return Number.isFinite(value)
    ? Math.min(CROP_QUALITY_MAX, Math.max(CROP_QUALITY_MIN, Math.round(value)))
    : DEFAULT_SETTINGS.cropQuality;
}

function splitPath(path: string): { parent: string; name: string } {
  const trimmed = path.replace(/[/\\]+$/, "");
  const cut = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (cut < 0) return { parent: "", name: trimmed || path };
  return { parent: trimmed.slice(0, cut + 1), name: trimmed.slice(cut + 1) };
}

export function CropEditor({ item, session, canDelete, settings, initialPreviewSize, onCancel, onSaved }: CropEditorProps) {
  const [state, dispatch] = useReducer(cropReducer, INITIAL_CROP_STATE);
  const [previewSize, setPreviewSize] = useState<Size | null>(initialPreviewSize ?? null);
  const [previewLoaded, setPreviewLoaded] = useState(false);
  const metadata = useItemMetadata(session, item.primary, true, previewLoaded);
  const [previewFailed, setPreviewFailed] = useState(false);
  const [thumbSize, setThumbSize] = useState<Size | null>(null);
  /** The handle being dragged, so its cursor stays put while the pointer is captured. */
  const [dragHandle, setDragHandle] = useState<Handle | "move" | null>(null);
  const [nudging, setNudging] = useState(false);
  const [fileName, setFileName] = useState(() => defaultCropFileName(item, settings));
  const [nameTouched, setNameTouched] = useState(false);
  const [destination, setDestination] = useState(settings.destinationDir);
  const [quality, setQuality] = useState(() => clampQuality(settings.cropQuality));
  const [deleteOriginal, setDeleteOriginal] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const [stageRef, stage] = useElementSize<HTMLDivElement>();
  const boxRef = useRef<HTMLDivElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const savingRef = useRef(false);
  const mounted = useRef(true);
  const ids = useId();

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // Geometry. Aspect locks and the readout work in the pixels the crop is cut from when known.
  const shownSource = previewSize ?? thumbSize;
  const source = cropSource(item, metadata.data, shownSource, previewSize);
  const fullSource = source?.size ?? null;
  const exactSource = source?.exact ?? false;
  const approximate = !source || source.approximate;
  const space = rotatedSize(fullSource ?? shownSource ?? FALLBACK_SOURCE, state.turns);
  const displayFrame = rotatedSize(shownSource ?? fullSource ?? FALLBACK_SOURCE, state.turns);
  const display = fitSize(displayFrame, {
    width: Math.max(0, stage.width - 2 * STAGE_PADDING),
    height: Math.max(0, stage.height - 2 * STAGE_PADDING),
  });
  const frameLeft = (stage.width - display.width) / 2;
  const frameTop = (stage.height - display.height) / 2;
  const aspect = lockedAspect(state, space);
  const min = minCropSide(space);
  const output = outputSize(state.rect, fullSource ? rotatedSize(fullSource, state.turns) : space);
  const sizeText = formatDimensions(output.width, output.height);
  const ratioText = describeRatio(output.width, output.height);
  // Focal crops scale from the photo's own 35 mm-equivalent focal length, so they wait for it.
  const nativeFocalMm = metadata.data?.exif?.focalLength35mm ?? null;
  const preset = presetById(state.preset);
  const swappable = state.orientation !== null && canSwapOrientation(preset, space);
  const file = primaryFile(item);
  const isRaw = file?.format === "dng" || file?.format === "raw";
  const nameCheck = checkCropFileName(fileName);
  const deletable = canDelete && !item.protected;
  const willDelete = deletable && deleteOriginal;

  const live = useLatest({ space, aspect, min, display, rect: state.rect, saving });
  const onSavedRef = useLatest(onSaved);

  // When the frame's real proportions arrive (preview or metadata), keep a locked crop exact.
  const spaceKey = `${space.width}x${space.height}`;
  const lastSpaceKey = useRef(spaceKey);
  useEffect(() => {
    if (lastSpaceKey.current === spaceKey) return;
    lastSpaceKey.current = spaceKey;
    dispatch({ type: "refit", frame: live.current.space });
  }, [spaceKey, live]);

  // Start with the crop area focused so the arrow keys work straight away.
  useEffect(() => {
    boxRef.current?.focus({ preventScroll: true });
  }, []);

  // Thirds grid lingers briefly after keyboard nudges.
  useEffect(() => {
    if (!nudging) return;
    const timer = window.setTimeout(() => setNudging(false), GRID_LINGER_MS);
    return () => window.clearTimeout(timer);
  }, [nudging, state.rect]);

  const clearError = useCallback(() => setError(null), []);

  const showSpinner = useDelayedFlag(!previewLoaded && !previewFailed, 300);

  const markPreviewLoaded = useCallback((img: HTMLImageElement) => {
    if (img.naturalWidth > 0 && img.naturalHeight > 0) {
      setPreviewSize({ width: img.naturalWidth, height: img.naturalHeight });
    }
    setPreviewLoaded(true);
  }, []);

  // The viewer has usually loaded this preview already, so it is often complete at once.
  const previewRef = useCallback(
    (img: HTMLImageElement | null) => {
      if (img && img.complete && img.naturalWidth > 0) markPreviewLoaded(img);
    },
    [markPreviewLoaded],
  );

  // -------------------------------------------------------------------------------------------
  // Pointer: move and resize, one update per animation frame.
  // -------------------------------------------------------------------------------------------

  const drag = useRef<{
    id: number;
    handle: Handle | "move";
    x: number;
    y: number;
    start: Rect;
    scaleX: number;
    scaleY: number;
  } | null>(null);

  const dragFrame = useFrameCallback((clientX: number, clientY: number) => {
    const d = drag.current;
    if (!d) return;
    const { space: s, aspect: a, min: m } = live.current;
    const dx = (clientX - d.x) * d.scaleX;
    const dy = (clientY - d.y) * d.scaleY;
    const next =
      d.handle === "move" ? moveRect(d.start, dx, dy, s) : resizeRect(d.start, d.handle, dx, dy, { bounds: s, aspect: a, min: m });
    dispatch({ type: "setRect", rect: toNorm(next, s) });
  });

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    const { display: d, space: s, rect, saving: busy } = live.current;
    if (busy || e.button !== 0 || !(d.width > 0 && d.height > 0)) return;
    const target = e.target instanceof Element ? e.target.closest<HTMLElement>("[data-handle]") : null;
    const handle = target?.dataset.handle as Handle | "move" | undefined;
    if (!target || !handle) return;
    // Default handling would start a text selection; focus follows the grabbed control instead.
    e.preventDefault();
    target.focus({ preventScroll: true });
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = {
      id: e.pointerId,
      handle,
      x: e.clientX,
      y: e.clientY,
      start: toPixels(rect, s),
      scaleX: s.width / d.width,
      scaleY: s.height / d.height,
    };
    setDragHandle(handle);
    clearError();
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    dragFrame.schedule(e.clientX, e.clientY);
  };

  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    dragFrame.flush();
    drag.current = null;
    setDragHandle(null);
  };

  // -------------------------------------------------------------------------------------------
  // Commands
  // -------------------------------------------------------------------------------------------

  const describeOutput = (rect: NormRect) => {
    const out = outputSize(rect, fullSource ? rotatedSize(fullSource, state.turns) : space);
    return `${formatDimensions(out.width, out.height)}, ${describeRatio(out.width, out.height)}`;
  };

  const nudge = (handle: Handle | "move", dxSteps: number, dySteps: number, big: boolean) => {
    const step = big ? 0.1 : 0.01;
    const px = toPixels(state.rect, space);
    const dx = dxSteps * step * space.width;
    const dy = dySteps * step * space.height;
    const next = handle === "move" ? moveRect(px, dx, dy, space) : resizeRect(px, handle, dx, dy, { bounds: space, aspect, min });
    const rect = toNorm(next, space);
    dispatch({ type: "setRect", rect });
    setNudging(true);
    setAnnouncement(describeOutput(rect));
    clearError();
  };

  const choosePreset = useStableCallback((id: AspectPresetId) => {
    dispatch({ type: "preset", id, frame: space, nativeFocalMm });
    setAnnouncement(`${presetById(id).label} crop`);
    clearError();
  });

  const rotate = useStableCallback((direction: RotateDirection) => {
    dispatch({ type: "rotate", direction });
    setAnnouncement(direction === "cw" ? "Rotated right" : "Rotated left");
    clearError();
  });

  const flip = useStableCallback(() => {
    dispatch({ type: "flip" });
    setAnnouncement(state.flip ? "Flip removed" : "Flipped horizontally");
    clearError();
  });

  const swapOrientation = useStableCallback(() => {
    if (!swappable) return;
    dispatch({ type: "swapOrientation", frame: space });
    setAnnouncement(state.orientation === "portrait" ? "Landscape crop" : "Portrait crop");
    clearError();
  });

  const reset = useStableCallback(() => {
    dispatch({ type: "reset" });
    setAnnouncement("Crop reset");
    clearError();
  });

  const changeDestination = async () => {
    try {
      const picked = await api.pickFolder(destination);
      if (picked && mounted.current) setDestination(picked);
    } catch (err) {
      if (mounted.current) setError(asApiError(err, "Couldn't open the folder picker."));
    }
  };

  const save = async () => {
    if (savingRef.current) return;
    const check = checkCropFileName(fileName);
    if (!check.name) {
      setNameTouched(true);
      nameRef.current?.focus();
      return;
    }
    const request: CropRequest = {
      handle: item.primary,
      rect: roundRect(state.rect),
      rotateQuarterTurns: state.turns,
      flipHorizontal: state.flip,
      quality,
      destinationDir: destination,
      fileName: check.name,
      deleteHandles: willDelete ? item.files.map((f) => f.handle) : [],
    };
    savingRef.current = true;
    setSaving(true);
    setError(null);
    try {
      const result = await api.cropAndSave(request);
      savingRef.current = false;
      if (mounted.current) setSaving(false);
      // Even if the editor has gone meanwhile, the shell must learn what was saved and deleted.
      onSavedRef.current(result);
    } catch (err) {
      savingRef.current = false;
      if (!mounted.current) return;
      setSaving(false);
      setError(asApiError(err, "Couldn't save the crop."));
    }
  };

  // -------------------------------------------------------------------------------------------
  // Keyboard
  // -------------------------------------------------------------------------------------------

  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Tab") return;
    const target = e.target;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (!savingRef.current) onCancel();
      return;
    }
    if (e.key === "Enter") {
      if (isActivatableTarget(target) || e.nativeEvent.isComposing) return;
      e.preventDefault();
      e.stopPropagation();
      void save();
      return;
    }
    // Nothing else while saving, or mid-drag (a drag works from the geometry it started with).
    if (isEditableTarget(target) || e.metaKey || e.ctrlKey || e.altKey || savingRef.current || drag.current) return;

    const arrow = ARROWS[e.key];
    let handled = true;
    if (arrow) {
      const handleEl = target instanceof Element ? target.closest<HTMLElement>("[data-handle]") : null;
      const handle = (handleEl?.dataset.handle as Handle | "move" | undefined) ?? "move";
      nudge(handle, arrow[0], arrow[1], e.shiftKey);
    } else {
      switch (e.key.toLowerCase()) {
        case "r":
          rotate(e.shiftKey ? "ccw" : "cw");
          break;
        case "f":
          flip();
          break;
        case "x":
          swapOrientation();
          break;
        default:
          handled = false;
      }
    }
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  };

  // -------------------------------------------------------------------------------------------
  // Render
  // -------------------------------------------------------------------------------------------

  const imgBox = imageBox(display, state.turns);
  const imgStyle: CSSProperties = {
    left: imgBox.x,
    top: imgBox.y,
    width: imgBox.width,
    height: imgBox.height,
    transform: imageTransform(state.turns, state.flip),
  };
  const box = normToDisplay(state.rect, display);
  const boxStyle: CSSProperties = {
    width: box.width,
    height: box.height,
    transform: `translate3d(${box.x}px, ${box.y}px, 0)`,
  };
  const frameStyle: CSSProperties = { left: frameLeft, top: frameTop, width: display.width, height: display.height };
  const hintId = `${ids}-hint`;
  const showGrid = dragHandle !== null || nudging;
  // "~/Pictures/" over "OpenPTP", as the shell shows folders; the tooltip has the full path.
  const destinationParts = splitPath(shortenPath(destination));

  return (
    <div
      className="pv-crop"
      // Focusable so clicks on controls WebKit won't focus (buttons, checkboxes) land here and
      // the shortcuts keep working; the crop area then takes the focus over.
      tabIndex={-1}
      onFocus={(e) => {
        if (e.target === e.currentTarget) boxRef.current?.focus({ preventScroll: true });
      }}
      onKeyDown={onKeyDown}
      aria-busy={saving || undefined}
    >
      <div className="pv-crop-main">
        <div ref={stageRef} className="pv-crop-stage" data-saving={saving || undefined}>
          <div className="pv-crop-frame" style={frameStyle}>
            {!previewLoaded ? (
              <img
                className="pv-crop-img pv-crop-img--thumb"
                src={thumbnailSrc(session, item)}
                alt=""
                aria-hidden="true"
                draggable={false}
                style={imgStyle}
                onLoad={(e) => {
                  const img = e.currentTarget;
                  if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                    setThumbSize({ width: img.naturalWidth, height: img.naturalHeight });
                  }
                }}
              />
            ) : null}
            {!previewFailed ? (
              <img
                ref={previewRef}
                className="pv-crop-img"
                data-loaded={previewLoaded || undefined}
                src={previewSrc(session, item)}
                alt={`${item.baseName}, being cropped`}
                draggable={false}
                style={imgStyle}
                onLoad={(e) => markPreviewLoaded(e.currentTarget)}
                onError={() => setPreviewFailed(true)}
              />
            ) : null}
            <div className="pv-crop-shade" style={boxStyle} aria-hidden="true" />
          </div>

          <div
            className="pv-crop-overlay"
            style={frameStyle}
            data-drag={dragHandle ?? undefined}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={endDrag}
            onPointerCancel={endDrag}
            onLostPointerCapture={endDrag}
          >
            <div
              ref={boxRef}
              className="pv-crop-box"
              style={boxStyle}
              data-handle="move"
              data-active={showGrid || undefined}
              data-narrow={box.width < 84 || undefined}
              data-short={box.height < 84 || undefined}
              tabIndex={0}
              role="group"
              aria-roledescription="crop area"
              aria-label={`Crop area, ${sizeText}`}
              aria-describedby={hintId}
            >
              <div className="pv-crop-grid" aria-hidden="true">
                <span />
                <span />
                <span />
                <span />
              </div>
              {HANDLES.map((h) => (
                <div
                  key={h}
                  className="pv-crop-handle"
                  data-handle={h}
                  data-pos={h}
                  tabIndex={0}
                  role="button"
                  aria-roledescription="resize handle"
                  aria-label={HANDLE_LABELS[h]}
                  aria-describedby={hintId}
                />
              ))}
            </div>
          </div>

          {previewFailed ? (
            <div className="pv-crop-message" role="alert">
              <TriangleAlert size={18} aria-hidden="true" />
              Couldn't load the preview, so the photo can't be shown. Saving still crops the original.
            </div>
          ) : null}
          {showSpinner ? (
            <div className="pv-crop-loading" role="status">
              <Spinner size={22} label="Loading preview" />
            </div>
          ) : null}
        </div>

        <CropTools
          preset={state.preset}
          orientation={state.orientation}
          flipped={state.flip}
          swappable={swappable}
          nativeFocalMm={nativeFocalMm}
          disabled={saving}
          onPreset={choosePreset}
          onSwap={swapOrientation}
          onRotate={rotate}
          onFlip={flip}
          onReset={reset}
        />
      </div>

      <form
        className="pv-crop-panel"
        aria-label="Save crop"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div className="pv-crop-panel-body">
          <section className="pv-crop-readout" aria-label="Output size">
            <p className="pv-crop-size">{sizeText}</p>
            <p className="pv-crop-ratio">
              {ratioText}
              <span aria-hidden="true"> · </span>
              {formatMegapixels(output.width, output.height)}
              {approximate ? <span className="pv-crop-approx"> (approximate)</span> : null}
            </p>
            {isRaw ? (
              <p className="pv-note">
                {exactSource
                  ? "RAW files are cropped from the JPEG inside them."
                  : "RAW files are cropped from the JPEG inside them, which can be smaller than the RAW itself."}
              </p>
            ) : null}
          </section>

          <div className="pv-field">
            <label className="pv-field-label" htmlFor={`${ids}-name`}>
              File name
            </label>
            <input
              ref={nameRef}
              id={`${ids}-name`}
              className="pv-input"
              type="text"
              value={fileName}
              disabled={saving}
              spellCheck={false}
              autoComplete="off"
              aria-invalid={nameTouched && !!nameCheck.error}
              aria-describedby={`${ids}-name-hint`}
              onChange={(e) => {
                setFileName(e.target.value);
                setNameTouched(true);
              }}
            />
            <p id={`${ids}-name-hint`} className={cx("pv-field-hint", nameTouched && nameCheck.error && "pv-field-hint--error")}>
              {nameTouched && nameCheck.error
                ? nameCheck.error
                : nameCheck.name && nameCheck.name !== fileName.trim()
                  ? `Saved as ${nameCheck.name}. An existing file is never replaced.`
                  : "Saved as JPEG. An existing file is never replaced."}
            </p>
          </div>

          <div className="pv-field">
            <span className="pv-field-label">Save to</span>
            <div className="pv-path-row">
              <span className="pv-path" title={destination}>
                <span className="pv-path-parent">{destinationParts.parent}</span>
                <span className="pv-path-name">{destinationParts.name}</span>
              </span>
              <button
                type="button"
                className="pv-btn pv-btn--small"
                onClick={changeDestination}
                disabled={saving}
                aria-label="Choose another folder for this crop"
              >
                <FolderOpen size={14} aria-hidden="true" />
                Change…
              </button>
            </div>
          </div>

          <div className="pv-field">
            <div className="pv-field-label-row">
              <label className="pv-field-label" htmlFor={`${ids}-quality`}>
                JPEG quality
              </label>
              <output className="pv-field-value" htmlFor={`${ids}-quality`}>
                {quality}
              </output>
            </div>
            <input
              id={`${ids}-quality`}
              className="pv-range"
              type="range"
              min={CROP_QUALITY_MIN}
              max={CROP_QUALITY_MAX}
              step={1}
              value={quality}
              disabled={saving}
              onChange={(e) => setQuality(clampQuality(Number(e.target.value)))}
            />
          </div>

          {canDelete ? (
            <div className="pv-field">
              <label className={cx("pv-check", !deletable && "pv-check--disabled")}>
                <input
                  type="checkbox"
                  checked={willDelete}
                  disabled={!deletable || saving}
                  onChange={(e) => setDeleteOriginal(e.target.checked)}
                />
                <span>Delete the original from the camera after saving</span>
              </label>
              {!deletable ? (
                <p className="pv-field-hint">This photo is protected on the camera, so the original can't be deleted.</p>
              ) : null}
              {willDelete ? (
                <div className="pv-warning" role="note">
                  <TriangleAlert size={16} aria-hidden="true" />
                  <p>
                    Once the crop is saved, {listNames(item.files.map((f) => f.filename))}{" "}
                    {item.files.length === 1 ? "is" : "are"} deleted from the camera. This can't be undone.
                  </p>
                </div>
              ) : null}
            </div>
          ) : null}

          {error ? (
            <div className="pv-inline-error" role="alert">
              <TriangleAlert size={16} aria-hidden="true" />
              <div>
                <p>{error.message}</p>
                {error.detail ? (
                  <details>
                    <summary>Technical details</summary>
                    <code>{error.detail}</code>
                  </details>
                ) : null}
              </div>
            </div>
          ) : null}
        </div>

        <div className="pv-crop-actions">
          <button type="button" className="pv-btn" onClick={onCancel} disabled={saving} aria-keyshortcuts="Escape">
            Cancel
          </button>
          <button
            type="submit"
            className={cx("pv-btn", willDelete ? "pv-btn--danger" : "pv-btn--primary")}
            disabled={saving}
            aria-keyshortcuts="Enter"
            {...(willDelete ? destructiveButton : {})}
          >
            {saving ? <Spinner size={15} /> : null}
            {saving ? "Saving…" : willDelete ? "Save crop and delete original" : "Save crop"}
          </button>
        </div>
      </form>

      <p id={hintId} className="pv-sr-only">
        Arrow keys move the crop, or resize it from a focused handle. Hold Shift for bigger steps. R rotates, F flips,
        Enter saves and Escape cancels.
      </p>
      <div className="pv-sr-only" aria-live="polite">
        {announcement}
      </div>
    </div>
  );
}

interface CropToolsProps {
  preset: AspectPresetId;
  orientation: Orientation | null;
  flipped: boolean;
  swappable: boolean;
  /** The photo's 35 mm-equivalent focal length; null hides the focal crops. */
  nativeFocalMm: number | null;
  disabled: boolean;
  onPreset(id: AspectPresetId): void;
  onSwap(): void;
  onRotate(direction: RotateDirection): void;
  onFlip(): void;
  onReset(): void;
}

const CropTools = memo(function CropTools({
  preset,
  orientation,
  flipped,
  swappable,
  nativeFocalMm,
  disabled,
  onPreset,
  onSwap,
  onRotate,
  onFlip,
  onReset,
}: CropToolsProps) {
  return (
    <div className="pv-crop-tools" role="group" aria-label="Crop tools">
      <div className="pv-seg" role="group" aria-label="Aspect ratio">
        {presetsFor(nativeFocalMm).map((p) => {
          const tip =
            p.kind === "focal" && nativeFocalMm !== null
              ? focalCropTip(p.focalMm ?? 0, nativeFocalMm)
              : p.kind === "source"
                ? "Keep the photo's own proportions"
                : p.kind === "free"
                  ? "Any proportions"
                  : `Lock to ${p.label}`;
          return (
            <button
              key={p.id}
              type="button"
              className="pv-seg-btn pv-tip"
              data-tip={tip}
              data-tip-side="above"
              aria-pressed={preset === p.id}
              disabled={disabled}
              onClick={() => onPreset(p.id)}
            >
              {p.label}
            </button>
          );
        })}
      </div>
      <div className="pv-crop-tool-group">
        <IconButton
          label={orientation === "portrait" ? "Switch to landscape" : "Switch to portrait"}
          shortcut="X"
          tipSide="above"
          disabled={disabled || !swappable}
          disabledReason="Pick a ratio such as 3:2 to swap between portrait and landscape"
          onClick={onSwap}
        >
          {orientation === "portrait" ? <RectangleHorizontal size={16} /> : <RectangleVertical size={16} />}
        </IconButton>
        <span className="pv-toolbar-sep" aria-hidden="true" />
        <IconButton
          label="Rotate left"
          shortcut="Shift+R"
          keyShortcuts="Shift+R"
          tipSide="above"
          disabled={disabled}
          onClick={() => onRotate("ccw")}
        >
          <RotateCcw size={16} />
        </IconButton>
        <IconButton label="Rotate right" shortcut="R" tipSide="above" disabled={disabled} onClick={() => onRotate("cw")}>
          <RotateCw size={16} />
        </IconButton>
        <IconButton label="Flip horizontally" shortcut="F" tipSide="above" pressed={flipped} disabled={disabled} onClick={onFlip}>
          <FlipHorizontal2 size={16} />
        </IconButton>
        <span className="pv-toolbar-sep" aria-hidden="true" />
        <button type="button" className="pv-btn pv-btn--ghost" onClick={onReset} disabled={disabled}>
          Reset
        </button>
      </div>
    </div>
  );
});
