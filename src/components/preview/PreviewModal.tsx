/**
 * Full-screen viewer: toolbar, photo, filmstrip and info panel, plus the crop editor. The app
 * shell owns the item list, the selection and confirmations; everything inside the overlay
 * lives here.
 */
import {
  ChevronLeft,
  ChevronRight,
  Circle,
  CircleCheck,
  Copy,
  Crop,
  ExternalLink,
  Film,
  FolderInput,
  FolderOpen,
  ImageOff,
  Info,
  Lock,
  Trash,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";

import { api } from "../../lib/api";
import { formatNumber } from "../../lib/format";
import { isMac, revealLabel } from "../../lib/platform";
import type { CropResult, PhotoItem } from "../../lib/types";
import { isDestructiveTarget } from "../common/destructive";
import { CropEditor } from "./CropEditor";
import type { Size } from "./cropMath";
import { Filmstrip } from "./Filmstrip";
import { asApiError, fileTypeLabel, formatCaptureDate, formatPosition } from "./format";
import { useItemMetadata, useLatest, usePersistentFlag } from "./hooks";
import { ImageStage } from "./ImageStage";
import type { ImageStageHandle, PreviewStatus } from "./ImageStage";
import { InfoPanel } from "./InfoPanel";
import {
  clearPreloaded,
  isCroppable,
  isPreloaded,
  isPreviewable,
  originalAction,
  preloadImage,
  previewSrc,
  primaryFile,
} from "./media";
import type { PreviewModalProps } from "./types";
import { IconButton, Spinner, StateCard, isActivatableTarget, isEditableTarget, trapTab } from "./ui";
import "./preview.css";

/** localStorage key for the info panel's open state. */
export const INFO_PANEL_KEY = "openptp.viewer.infoPanel";
/** While flicking through photos, wait this long before asking for a full preview. */
const NAVIGATION_SETTLE_MS = 150;
const NOTICE_MS = { info: 4000, error: 8000 } as const;

const CROP_FORMATS_REASON = "Crop works with JPEG, DNG and PNG photos";
const PROTECTED_REASON = "This photo is protected on the camera. Turn off protection on the camera to delete it.";
/** A photo from what OpenPTP remembered of the camera waits for the camera to confirm it. */
const CHECKING_REASON = "OpenPTP is still checking the camera for changes";
const FILE_MANAGER = isMac ? "Finder" : "the file manager";
const REVEAL_REASON = `OpenPTP only opens photos and videos in other apps, as other files from a camera could hold a program. Show this one in ${FILE_MANAGER} and open it from there if you trust it.`;

interface Notice {
  itemId: string;
  tone: "info" | "error";
  text: string;
}

/** Full-screen viewer with info panel and crop editor. */
export function PreviewModal(props: PreviewModalProps) {
  const count = props.items.length;
  const onClose = useLatest(props.onClose);

  // Nothing left to show (the last photo was deleted or moved): let the shell close us.
  useEffect(() => {
    if (count === 0) onClose.current();
  }, [count, onClose]);

  if (count === 0) return null;
  const index = Math.min(Math.max(0, Math.trunc(props.index) || 0), count - 1);
  return <Viewer {...props} index={index} item={props.items[index]} />;
}

function Viewer({
  items,
  index,
  item,
  session,
  canDelete,
  selected,
  unconfirmed,
  settings,
  onNavigate,
  onClose,
  onToggleSelect,
  onCopy,
  onMove,
  onDelete,
  onCropSaved,
}: PreviewModalProps & { item: PhotoItem }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<ImageStageHandle>(null);
  const cropButtonRef = useRef<HTMLButtonElement>(null);
  const firstItemId = useRef(item.id);
  const mounted = useRef(true);

  const [infoOpen, setInfoOpen] = usePersistentFlag(INFO_PANEL_KEY, false);
  const [mode, setMode] = useState<{ itemId: string; cropping: boolean }>({ itemId: item.id, cropping: false });
  const [zoom, setZoom] = useState<{ itemId: string; on: boolean }>({ itemId: item.id, on: false });
  const [preview, setPreview] = useState<{ itemId: string; status: PreviewStatus; size: Size | null }>({
    itemId: item.id,
    status: "loading",
    size: null,
  });
  const [notice, setNotice] = useState<Notice | null>(null);
  const [opening, setOpening] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");

  // Per-photo state resets by itself when the item changes.
  const cropping = mode.cropping && mode.itemId === item.id;
  const zoomed = zoom.on && zoom.itemId === item.id;
  const previewStatus: PreviewStatus = preview.itemId === item.id ? preview.status : "loading";
  const previewSize = preview.itemId === item.id ? preview.size : null;

  const total = items.length;
  const isSelected = selected.has(item.id);
  const checking = unconfirmed?.has(item.id) ?? false;
  const previewable = isPreviewable(item);
  const croppable = isCroppable(item) && previewStatus !== "error" && !checking;
  const original = originalAction(item);
  const isOpening = opening === item.id;
  const metadata = useItemMetadata(session, item.primary, infoOpen && !cropping, previewStatus === "loaded");
  const capturedAt = formatCaptureDate(item.capturedAt);
  const position = formatPosition(index, total);
  const currentPreviewUrl = previewSrc(session, item);
  const loadDelay = item.id === firstItemId.current || isPreloaded(currentPreviewUrl) ? 0 : NAVIGATION_SETTLE_MS;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // Dialog focus: take it on open, give it back on close.
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    rootRef.current?.focus({ preventScroll: true });
    return () => {
      if (previous && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);

  // Back from the crop editor: return to the Crop button.
  const wasCropping = useRef(cropping);
  useEffect(() => {
    if (wasCropping.current && !cropping) cropButtonRef.current?.focus({ preventScroll: true });
    wasCropping.current = cropping;
  }, [cropping]);

  // When the focused control disappears (panel closed, button disabled), keep the keys here.
  useEffect(() => {
    const root = rootRef.current;
    const active = document.activeElement;
    if (root && (active === null || active === document.body)) root.focus({ preventScroll: true });
  });

  // The shell's toasts and transfer card float above the viewer but live outside it. Clicking
  // one, or one closing under the pointer, leaves the focus outside the viewer without
  // re-rendering it: take the focus back on the next key and replay the key here, so Esc,
  // the arrows and the crop keys keep working.
  useEffect(() => {
    const onWindowKeyDown = (e: KeyboardEvent) => {
      const root = rootRef.current;
      const target = e.target;
      if (!root || e.defaultPrevented || e.isComposing || e.key === "Tab") return;
      if (target instanceof Node && root.contains(target)) return;
      // A dialog above the viewer (the delete confirmation) owns the keys, even when a click
      // on it left the focus nowhere.
      if (document.querySelector("dialog[open]")) return;
      if (isEditableTarget(target)) return;
      if ((e.key === "Enter" || e.key === " ") && isActivatableTarget(target)) return;
      const into = root.querySelector<HTMLElement>(".pv-crop-box") ?? root;
      into.focus({ preventScroll: true });
      if (!root.contains(document.activeElement)) return;
      e.preventDefault();
      into.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: e.key,
          code: e.code,
          shiftKey: e.shiftKey,
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          altKey: e.altKey,
          repeat: e.repeat,
          bubbles: true,
          cancelable: true,
        }),
      );
    };
    window.addEventListener("keydown", onWindowKeyDown);
    return () => window.removeEventListener("keydown", onWindowKeyDown);
  }, []);

  // Preload the neighbours once this photo is showing.
  useEffect(() => {
    if (previewStatus !== "loaded") return;
    for (const neighbour of [items[index + 1], items[index - 1]]) {
      if (neighbour && isPreviewable(neighbour)) preloadImage(previewSrc(session, neighbour));
    }
  }, [previewStatus, items, index, session]);
  useEffect(() => clearPreloaded, []);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), NOTICE_MS[notice.tone]);
    return () => window.clearTimeout(timer);
  }, [notice]);

  // -------------------------------------------------------------------------------------------
  // Actions
  // -------------------------------------------------------------------------------------------

  const go = (target: number) => {
    if (target >= 0 && target < total && target !== index) onNavigate(target);
  };

  /**
   * A toolbar button's action, after which the viewer has the keys again: the button keeps no
   * focus, so Space goes on closing the viewer instead of pressing the button once more (on
   * the next photo, after a delete).
   */
  const fromToolbar =
    <A extends unknown[]>(action: (...args: A) => void) =>
    (...args: A) => {
      action(...args);
      rootRef.current?.focus({ preventScroll: true });
    };

  const toggleInfo = () => setInfoOpen(!infoOpen);

  const toggleZoom = () => stageRef.current?.toggleZoom();

  /** S and the Select button: add the photo to the selection, or take it out. */
  const toggleSelect = () => {
    onToggleSelect(item.id);
    setAnnouncement(`${item.baseName} ${isSelected ? "deselected" : "selected"}`);
  };

  /** The photo can't be acted on until the camera has confirmed it: say so instead. */
  const waitForCheck = () => {
    if (!checking) return false;
    setNotice({ itemId: item.id, tone: "info", text: `${CHECKING_REASON}. Try again in a moment.` });
    return true;
  };

  const startCrop = () => {
    if (waitForCheck()) return;
    if (!croppable) {
      setNotice({
        itemId: item.id,
        tone: "info",
        text: previewStatus === "error" ? "The preview needs to load before you can crop." : `${CROP_FORMATS_REASON}.`,
      });
      return;
    }
    setZoom({ itemId: item.id, on: false });
    setMode({ itemId: item.id, cropping: true });
  };

  const requestDelete = () => {
    if (waitForCheck()) return;
    if (item.protected) {
      setNotice({ itemId: item.id, tone: "error", text: PROTECTED_REASON });
      return;
    }
    onDelete([item.id]);
  };

  const openOriginal = async () => {
    if (opening || !original) return;
    const target = item;
    const reveal = original === "reveal";
    setOpening(target.id);
    try {
      const result = await api.openOriginal(target.primary, reveal);
      if (result.revealed && !reveal && mounted.current) {
        setNotice({
          itemId: target.id,
          tone: "info",
          text: `OpenPTP only opens photos and videos in other apps, so it showed this file in ${FILE_MANAGER} instead.`,
        });
      }
    } catch (err) {
      const e = asApiError(err, reveal ? `Couldn't show the file in ${FILE_MANAGER}.` : "Couldn't open the file in your default app.");
      if (mounted.current) setNotice({ itemId: target.id, tone: "error", text: e.message });
    } finally {
      if (mounted.current) setOpening((current) => (current === target.id ? null : current));
    }
  };

  const onStatus = useCallback(
    (status: PreviewStatus, size: Size | null) => setPreview({ itemId: item.id, status, size }),
    [item.id],
  );
  const onZoomChange = useCallback((on: boolean) => setZoom({ itemId: item.id, on }), [item.id]);

  const leaveCrop = useCallback(() => setMode({ itemId: item.id, cropping: false }), [item.id]);
  const cropSaved = useCallback(
    (result: CropResult) => {
      setMode({ itemId: item.id, cropping: false });
      onCropSaved(item.id, result);
    },
    [item.id, onCropSaved],
  );

  // -------------------------------------------------------------------------------------------
  // Keyboard
  // -------------------------------------------------------------------------------------------

  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Tab") {
      if (rootRef.current) trapTab(e, rootRef.current);
      return;
    }
    // The crop editor handles its own keys.
    if (cropping || e.defaultPrevented) return;
    if (e.metaKey || e.ctrlKey || e.altKey || e.nativeEvent.isComposing || isEditableTarget(e.target)) return;

    let handled = true;
    switch (e.key) {
      case "Escape":
        onClose();
        break;
      case " ":
        // Space closes the viewer it opened, as Quick Look does. Repeats from holding it down
        // to open the viewer don't count, and focused buttons keep Space for themselves, except
        // the ones that delete or move photos: Space never presses those.
        if (isDestructiveTarget(e.target)) {
          if (!e.repeat) onClose();
        } else if (e.repeat || isActivatableTarget(e.target)) handled = false;
        else onClose();
        break;
      case "ArrowLeft":
        go(index - 1);
        break;
      case "ArrowRight":
        go(index + 1);
        break;
      case "Home":
        go(0);
        break;
      case "End":
        go(total - 1);
        break;
      case "Delete":
      case "Backspace":
        if (canDelete) requestDelete();
        else handled = false;
        break;
      default:
        switch (e.key.toLowerCase()) {
          case "i":
            toggleInfo();
            break;
          case "c":
            startCrop();
            break;
          case "s":
            toggleSelect();
            break;
          case "z":
            toggleZoom();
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

  const file = primaryFile(item);
  const openButton =
    original === "reveal" ? (
      <button type="button" className="pv-btn pv-btn--primary" onClick={openOriginal} disabled={isOpening}>
        {isOpening ? <Spinner size={15} /> : <FolderOpen size={15} aria-hidden="true" />}
        {isOpening ? "Copying…" : revealLabel}
      </button>
    ) : (
      <button type="button" className="pv-btn pv-btn--primary" onClick={openOriginal} disabled={isOpening}>
        {isOpening ? <Spinner size={15} /> : <ExternalLink size={15} aria-hidden="true" />}
        {isOpening ? "Opening…" : "Open in default app"}
      </button>
    );
  const placeholder = previewable ? undefined : (
    <StateCard
      icon={item.kind === "video" && original === "open" ? <Film size={22} /> : <ImageOff size={22} />}
      title={
        original === "reveal"
          ? "Preview isn't available for this file."
          : item.kind === "video"
            ? "Video preview isn't available."
            : file && item.kind === "photo"
              ? `Preview isn't available for ${fileTypeLabel(file)} files.`
              : "Preview isn't available for this file."
      }
      actions={openButton}
    >
      {original === "reveal"
        ? isOpening
          ? "Copying it from the camera first."
          : REVEAL_REASON
        : isOpening
          ? "Copying it from the camera first. Long videos can take a while."
          : "Open it in your default app."}
    </StateCard>
  );

  return (
    <div
      ref={rootRef}
      className="pv-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={cropping ? `Crop ${item.baseName}` : "Photo viewer"}
      tabIndex={-1}
      data-mode={cropping ? "crop" : "view"}
      onKeyDown={onKeyDown}
      onKeyUp={(e) => {
        // Belt and braces with the key press: a button is pressed when Space is released.
        if (e.key === " " && isDestructiveTarget(e.target)) e.preventDefault();
      }}
      onFocus={(e) => {
        // While cropping, the editor handles the keys, so focus belongs inside it.
        if (cropping && e.target === e.currentTarget) {
          e.currentTarget.querySelector<HTMLElement>(".pv-crop")?.focus({ preventScroll: true });
        }
      }}
    >
      <header className="pv-topbar" data-tauri-drag-region="deep">
        <div className="pv-title" aria-live="polite" aria-atomic="true">
          {cropping ? <span className="pv-title-mode">Crop</span> : null}
          <span className="pv-title-name">{item.baseName}</span>
          <span className="pv-title-meta">{position}</span>
          {capturedAt ? <span className="pv-title-meta">{capturedAt}</span> : null}
          {item.protected ? (
            <span className="pv-title-meta pv-title-protected">
              <Lock size={12} aria-hidden="true" />
              Protected
            </span>
          ) : null}
          {selected.size > 0 ? (
            <span className="pv-title-meta pv-title-selected" data-testid="viewer-selected-count">
              {formatNumber(selected.size)} selected
            </span>
          ) : null}
        </div>

        {cropping ? (
          <p className="pv-topbar-hint">Enter saves, Esc cancels</p>
        ) : (
          <div
            className="pv-toolbar"
            role="group"
            aria-label="Photo actions"
            // A click doesn't focus these buttons (as on macOS), so the viewer keeps the keys.
            onMouseDown={(e) => {
              if (e.target instanceof Element && e.target.closest("button")) e.preventDefault();
            }}
          >
            {original ? (
              <IconButton
                label={original === "reveal" ? revealLabel : "Open in default app"}
                disabled={isOpening}
                onClick={fromToolbar(() => void openOriginal())}
              >
                {isOpening ? <Spinner size={16} /> : original === "reveal" ? <FolderOpen size={16} /> : <ExternalLink size={16} />}
              </IconButton>
            ) : null}
            <IconButton label="Info" shortcut="I" pressed={infoOpen} onClick={fromToolbar(toggleInfo)}>
              <Info size={16} />
            </IconButton>
            <IconButton
              label={zoomed ? "Fit to window" : "Zoom to 100%"}
              shortcut="Z"
              pressed={zoomed}
              disabled={previewStatus !== "loaded"}
              disabledReason={previewable ? "Zoom is available once the preview has loaded" : "Nothing to zoom"}
              onClick={fromToolbar(toggleZoom)}
            >
              {zoomed ? <ZoomOut size={16} /> : <ZoomIn size={16} />}
            </IconButton>
            <IconButton
              ref={cropButtonRef}
              label="Crop"
              shortcut="C"
              disabled={!croppable}
              disabledReason={
                checking ? CHECKING_REASON : previewStatus === "error" && isCroppable(item) ? "The preview needs to load first" : CROP_FORMATS_REASON
              }
              onClick={fromToolbar(startCrop)}
            >
              <Crop size={16} />
            </IconButton>
            <span className="pv-toolbar-sep" aria-hidden="true" />
            {/* The grid's tick, for the photo shown: select the ones to act on, then close. */}
            <button
              type="button"
              className="pv-select-btn pv-tip"
              aria-label="Select"
              aria-pressed={isSelected}
              aria-keyshortcuts="S"
              data-tip={isSelected ? "Selected. Press S to deselect it" : "Select this photo (S)"}
              data-testid="viewer-select"
              onClick={fromToolbar(toggleSelect)}
            >
              {isSelected ? <CircleCheck size={16} aria-hidden="true" /> : <Circle size={16} aria-hidden="true" />}
              Select
            </button>
            <span className="pv-toolbar-sep" aria-hidden="true" />
            <IconButton
              label="Copy to computer"
              disabled={checking}
              disabledReason={CHECKING_REASON}
              onClick={fromToolbar(() => onCopy([item.id]))}
            >
              <Copy size={16} />
            </IconButton>
            {canDelete ? (
              <IconButton
                label="Move to computer"
                disabled={checking}
                disabledReason={CHECKING_REASON}
                data-destructive=""
                onClick={fromToolbar(() => onMove([item.id]))}
              >
                <FolderInput size={16} />
              </IconButton>
            ) : null}
            {canDelete ? (
              <IconButton
                label="Delete from camera"
                shortcut="Delete"
                keyShortcuts="Delete Backspace"
                tone="danger"
                disabled={item.protected || checking}
                disabledReason={checking ? CHECKING_REASON : "Protected on the camera"}
                data-destructive=""
                onClick={fromToolbar(requestDelete)}
              >
                <Trash size={16} />
              </IconButton>
            ) : null}
            <span className="pv-toolbar-sep" aria-hidden="true" />
            <IconButton label="Close" shortcut="Esc" keyShortcuts="Escape Space" tipAlign="end" onClick={onClose}>
              <X size={16} />
            </IconButton>
          </div>
        )}
      </header>

      {cropping ? (
        <CropEditor
          key={item.id}
          item={item}
          session={session}
          canDelete={canDelete}
          settings={settings}
          initialPreviewSize={previewSize}
          onCancel={leaveCrop}
          onSaved={cropSaved}
        />
      ) : (
        <div className="pv-body">
          <div className="pv-main">
            <div className="pv-stage-area">
              <ImageStage
                key={item.id}
                ref={stageRef}
                item={item}
                session={session}
                previewable={previewable}
                loadDelay={loadDelay}
                placeholder={placeholder}
                onStatus={onStatus}
                onZoomChange={onZoomChange}
              />
              {isSelected ? (
                <div className="pv-selected-badge" data-testid="viewer-selected-badge">
                  <CircleCheck size={15} aria-hidden="true" />
                  Selected
                </div>
              ) : null}
              {index > 0 ? (
                <button
                  type="button"
                  className="pv-nav pv-nav--prev pv-tip"
                  data-tip="Previous (Left arrow)"
                  data-tip-align="start"
                  aria-label="Previous photo"
                  aria-keyshortcuts="ArrowLeft"
                  onClick={() => go(index - 1)}
                >
                  <ChevronLeft size={22} aria-hidden="true" />
                </button>
              ) : null}
              {index < total - 1 ? (
                <button
                  type="button"
                  className="pv-nav pv-nav--next pv-tip"
                  data-tip="Next (Right arrow)"
                  data-tip-align="end"
                  aria-label="Next photo"
                  aria-keyshortcuts="ArrowRight"
                  onClick={() => go(index + 1)}
                >
                  <ChevronRight size={22} aria-hidden="true" />
                </button>
              ) : null}
              {notice && notice.itemId === item.id ? (
                <div className="pv-notice" data-tone={notice.tone} role={notice.tone === "error" ? "alert" : "status"}>
                  <span>{notice.text}</span>
                  <button type="button" className="pv-notice-close" aria-label="Dismiss" onClick={() => setNotice(null)}>
                    <X size={14} aria-hidden="true" />
                  </button>
                </div>
              ) : null}
            </div>
            {total > 1 ? (
              <Filmstrip items={items} index={index} session={session} selected={selected} onNavigate={onNavigate} />
            ) : null}
          </div>
          {infoOpen ? <InfoPanel item={item} metadata={metadata} previewSize={previewSize} /> : null}
        </div>
      )}

      <div className="pv-sr-only" aria-live="polite">
        {announcement}
      </div>
    </div>
  );
}
