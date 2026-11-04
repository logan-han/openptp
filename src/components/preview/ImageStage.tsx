/**
 * The photo itself: a blurred thumbnail at once, the preview crossfading over it, fit to the
 * window or shown at 100% with drag-to-pan. Keyed by item in the viewer, so every photo
 * starts fresh (fit, not zoomed).
 */
import { RefreshCw, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useImperativeHandle, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode, Ref } from "react";

import { api } from "../../lib/api";
import type { PhotoItem } from "../../lib/types";
import { clamp, fitSize } from "./cropMath";
import type { Point, Size } from "./cropMath";
import { useDelayedFlag, useElementSize, useFrameCallback, useLatest } from "./hooks";
import { previewSrc, thumbnailSrc } from "./media";
import { Spinner, StateCard } from "./ui";

export type PreviewStatus = "loading" | "loaded" | "error" | "unavailable";

export interface ImageStageHandle {
  /** Toggle between fit and 100% around the middle of the stage. */
  toggleZoom(): void;
}

export interface ImageStageProps {
  item: PhotoItem;
  session: number;
  /** False for videos and formats without a preview: only the thumbnail and `placeholder`. */
  previewable: boolean;
  /** Milliseconds to wait before requesting the preview (while flicking through photos). */
  loadDelay: number;
  /** Shown in the middle when there is no preview. */
  placeholder?: ReactNode;
  onStatus(status: PreviewStatus, size: Size | null): void;
  onZoomChange(zoomed: boolean): void;
  ref?: Ref<ImageStageHandle>;
}

/** Breathing room around a fitted photo. */
const FIT_INSET = 16;
/** Spinners only appear for slow loads. */
const SPINNER_DELAY_MS = 300;
/** How long a failed preview waits for the backend to say why before offering a retry. */
const PROBLEM_WAIT_MS = 1000;

interface LoadState {
  status: "loading" | "loaded" | "error";
  size: Size | null;
}

/** What the backend said about a preview URL that gave no picture. */
interface Problem {
  url: string;
  /** Its sentence when nothing can be shown for the file (a 404: too large, damaged, gone). */
  message: string | null;
}

function naturalSize(img: HTMLImageElement): Size | null {
  return img.naturalWidth > 0 && img.naturalHeight > 0 ? { width: img.naturalWidth, height: img.naturalHeight } : null;
}

/** Keep a zoomed image covering the stage; centre it on any axis where it is smaller. */
function clampPan(pan: Point, image: Size, stage: Size): Point {
  return {
    x: image.width <= stage.width ? (stage.width - image.width) / 2 : clamp(pan.x, stage.width - image.width, 0),
    y: image.height <= stage.height ? (stage.height - image.height) / 2 : clamp(pan.y, stage.height - image.height, 0),
  };
}

export function ImageStage({ item, session, previewable, loadDelay, placeholder, onStatus, onZoomChange, ref }: ImageStageProps) {
  const [attempt, setAttempt] = useState(0);
  const [requested, setRequested] = useState(previewable && loadDelay <= 0);
  const [thumb, setThumb] = useState<LoadState>({ status: "loading", size: null });
  const [preview, setPreview] = useState<LoadState & { instant: boolean }>({ status: "loading", size: null, instant: false });
  const [problem, setProblem] = useState<Problem | null>(null);
  const [zoomed, setZoomed] = useState(false);
  const [pan, setPan] = useState<Point>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [stageEl, setStageEl] = useState<HTMLDivElement | null>(null);
  const [measureRef, stage] = useElementSize<HTMLDivElement>();

  const stageRef = useCallback(
    (el: HTMLDivElement | null) => {
      setStageEl(el);
      measureRef(el);
    },
    [measureRef],
  );

  // Wait out rapid navigation before asking the camera for a full preview.
  useEffect(() => {
    if (!previewable || requested) return;
    const timer = window.setTimeout(() => setRequested(true), loadDelay);
    return () => window.clearTimeout(timer);
  }, [previewable, requested, loadDelay]);

  const status: PreviewStatus = previewable ? preview.status : "unavailable";
  const onStatusRef = useLatest(onStatus);
  useEffect(() => {
    onStatusRef.current(status, preview.size);
  }, [status, preview.size, onStatusRef]);

  const showSpinner = useDelayedFlag(previewable && preview.status === "loading", SPINNER_DELAY_MS);

  // Layout: fit the photo into the stage, or show the preview at 100%.
  const natural = preview.size ?? thumb.size;
  const fitBox = { width: Math.max(0, stage.width - 2 * FIT_INSET), height: Math.max(0, stage.height - 2 * FIT_INSET) };
  const fit = natural ? fitSize(natural, fitBox) : null;
  const fitScale = natural && fit && natural.width > 0 ? fit.width / natural.width : 0;
  // 100% is one preview pixel per CSS pixel. On big screens, where the fitted photo is already
  // more than half of that, zoom doubles the fitted size instead so Z always gets clearly closer.
  const zoomScale = Math.max(1, fitScale * 2);
  const zoomSize = preview.size ? { width: preview.size.width * zoomScale, height: preview.size.height * zoomScale } : null;
  const canZoom = preview.status === "loaded" && zoomSize !== null && fit !== null && fit.width > 0;
  const isZoomed = zoomed && canZoom;

  const layout = useLatest({ fit, zoomSize, stage, isZoomed, canZoom });

  const setZoom = useCallback(
    (next: boolean, anchor: Point | null) => {
      const { fit: f, zoomSize: z, stage: s, canZoom: can } = layout.current;
      if (next && (!can || !f || !z)) return;
      if (next && f && z) {
        const a = anchor ?? { x: s.width / 2, y: s.height / 2 };
        const left = (s.width - f.width) / 2;
        const top = (s.height - f.height) / 2;
        // Keep the point under the pointer (or the middle) where it is.
        const u = clamp((a.x - left) / f.width, 0, 1);
        const v = clamp((a.y - top) / f.height, 0, 1);
        setPan(clampPan({ x: a.x - u * z.width, y: a.y - v * z.height }, z, s));
      }
      setZoomed(next);
      onZoomChange(next);
    },
    [layout, onZoomChange],
  );

  const toggleZoomAt = useCallback(
    (anchor: Point | null) => setZoom(!layout.current.isZoomed, anchor),
    [layout, setZoom],
  );

  useImperativeHandle(ref, () => ({ toggleZoom: () => toggleZoomAt(null) }), [toggleZoomAt]);

  // Drag to pan, one state update per animation frame.
  const drag = useRef<{ id: number; x: number; y: number; origin: Point } | null>(null);
  const panFrame = useFrameCallback((dx: number, dy: number) => {
    const d = drag.current;
    const { zoomSize: z, stage: s } = layout.current;
    if (!d || !z) return;
    setPan(clampPan({ x: d.origin.x + dx, y: d.origin.y + dy }, z, s));
  });

  const shownPan = isZoomed && zoomSize ? clampPan(pan, zoomSize, stage) : pan;
  const shownPanRef = useLatest(shownPan);

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!isZoomed || e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, origin: shownPanRef.current };
    setDragging(true);
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    panFrame.schedule(e.clientX - d.x, e.clientY - d.y);
  };
  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) return;
    panFrame.flush();
    drag.current = null;
    setDragging(false);
  };

  // Trackpad and wheel scrolling pan a zoomed photo. React's wheel listener is passive, so
  // this one is attached by hand to be able to stop the page behind from scrolling.
  useEffect(() => {
    if (!stageEl) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const { isZoomed: z, zoomSize: size, stage: s } = layout.current;
      if (!z || !size) return;
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? s.height : 1;
      setPan((p) => {
        const current = clampPan(p, size, s);
        return clampPan({ x: current.x - e.deltaX * unit, y: current.y - e.deltaY * unit }, size, s);
      });
    };
    stageEl.addEventListener("wheel", onWheel, { passive: false });
    return () => stageEl.removeEventListener("wheel", onWheel);
  }, [stageEl, layout]);

  const previewRef = useCallback((img: HTMLImageElement | null) => {
    // Already decoded (preloaded neighbour): show it straight away, without the fade.
    const size = img && img.complete ? naturalSize(img) : null;
    if (size) setPreview({ status: "loaded", size, instant: true });
  }, []);

  const retry = () => {
    setAttempt((n) => n + 1);
    setPreview({ status: "loading", size: null, instant: false });
    setRequested(true);
  };

  // An <img> can't tell why it failed, so ask the backend. A 404 means nothing can be shown
  // for this file and asking again won't change that, so its reason replaces the retry.
  const explain = (url: string) => {
    void api.mediaProblem(url).then(
      (found) => setProblem({ url, message: found?.status === 404 && found.message ? found.message : null }),
      () => setProblem({ url, message: null }),
    );
  };

  let canvasStyle: CSSProperties;
  if (isZoomed && zoomSize) {
    canvasStyle = {
      width: zoomSize.width,
      height: zoomSize.height,
      transform: `translate3d(${shownPan.x}px, ${shownPan.y}px, 0)`,
    };
  } else if (fit && fit.width > 0) {
    canvasStyle = {
      width: fit.width,
      height: fit.height,
      transform: `translate3d(${(stage.width - fit.width) / 2}px, ${(stage.height - fit.height) / 2}px, 0)`,
    };
  } else {
    canvasStyle = { width: "100%", height: "100%" };
  }

  const thumbUrl = thumbnailSrc(session, item);
  const previewUrl = previewable && requested ? previewSrc(session, item, attempt) : null;
  const previewLoaded = preview.status === "loaded";
  const previewFailed = previewable && preview.status === "error";
  const explained = problem !== null && problem.url === previewUrl;
  const waitedForReason = useDelayedFlag(previewFailed && !explained, PROBLEM_WAIT_MS);
  const reason = explained ? problem.message : null;

  return (
    <div
      ref={stageRef}
      className="pv-stage"
      data-zoomed={isZoomed || undefined}
      data-can-zoom={canZoom || undefined}
      data-dragging={dragging || undefined}
      onDoubleClick={(e) => {
        if (!canZoom) return;
        const r = e.currentTarget.getBoundingClientRect();
        toggleZoomAt({ x: e.clientX - r.left, y: e.clientY - r.top });
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onLostPointerCapture={endDrag}
    >
      <div className="pv-canvas" style={canvasStyle}>
        {thumb.status !== "error" ? (
          <img
            className="pv-thumb"
            src={thumbUrl}
            alt=""
            aria-hidden="true"
            draggable={false}
            data-hidden={previewLoaded || undefined}
            data-dim={!previewable || undefined}
            onLoad={(e) => {
              const size = naturalSize(e.currentTarget);
              setThumb({ status: "loaded", size });
            }}
            onError={() => setThumb({ status: "error", size: null })}
          />
        ) : null}
        {previewUrl ? (
          <img
            key={previewUrl}
            ref={previewRef}
            className="pv-preview"
            src={previewUrl}
            alt={item.baseName}
            decoding="async"
            draggable={false}
            data-loaded={previewLoaded || undefined}
            data-instant={preview.instant || undefined}
            onLoad={(e) => {
              const size = naturalSize(e.currentTarget);
              setPreview((p) => (p.status === "loaded" ? p : { status: "loaded", size, instant: false }));
            }}
            onError={() => {
              setPreview({ status: "error", size: null, instant: false });
              explain(previewUrl);
            }}
          />
        ) : null}
      </div>

      {showSpinner ? (
        <div className="pv-stage-spinner" role="status">
          <Spinner size={28} label="Loading preview" />
        </div>
      ) : null}

      {!previewable && placeholder ? <div className="pv-stage-centre">{placeholder}</div> : null}

      {previewFailed && (explained || waitedForReason) ? (
        <div className="pv-stage-centre">
          {reason ? (
            <StateCard tone="error" icon={<TriangleAlert size={22} />} title="Couldn't load the preview.">
              {reason}
            </StateCard>
          ) : (
            <StateCard
              tone="error"
              icon={<TriangleAlert size={22} />}
              title="Couldn't load the preview."
              actions={
                <button type="button" className="pv-btn" onClick={retry}>
                  <RefreshCw size={15} aria-hidden="true" />
                  Retry
                </button>
              }
            >
              The camera may be busy or unplugged. Try again in a moment.
            </StateCard>
          )}
        </div>
      ) : null}
    </div>
  );
}
