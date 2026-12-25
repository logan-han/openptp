import { AlertTriangle, FolderCheck, ImageOff, Loader2, RotateCw, SearchX } from "lucide-react";
import { useMemo, useRef } from "react";

import { plural } from "../../lib/format";
import { readFraction, readingText } from "../../store/logic/progress";
import { actions, useApp, useAppShallow, useView } from "../../store";
import { TechnicalDetails } from "../common/controls";
import { PhotoGrid, spacingFromTokens } from "../grid/PhotoGrid";
import { gridMetrics } from "../grid/metrics";
import { useElementSize } from "../../hooks/useElementSize";

/** The middle of the main screen: the grid, or why there's no grid yet. */
export function CatalogContent() {
  const view = useView();
  const { status, error, loadedOnce, storageScope, filtered, allCopied } = useAppShallow((s) => ({
    status: s.catalog.status,
    error: s.catalog.error,
    loadedOnce: s.catalog.loadedOnce,
    storageScope: s.storageScope,
    filtered: s.kindFilter !== "all" || s.newOnly,
    allCopied: s.kindFilter === "all" && s.newOnly,
  }));
  const loading = status === "loading";

  // Placeholders only until the first photos arrive: from then on they can be worked on while
  // the rest of the camera is read.
  if (view.scoped.length === 0 && (loading || !loadedOnce)) {
    if (status === "error" && error) {
      return (
        <div className="catalog-state" role="alert" data-testid="catalog-error">
          <AlertTriangle size={28} className="catalog-state-icon" aria-hidden />
          <h2>Couldn't read the camera</h2>
          <p>{error.message}</p>
          {error.detail ? <TechnicalDetails detail={error.detail} /> : null}
          <div className="actions">
            <button type="button" className="btn btn-primary" onClick={() => void actions.loadCatalog()}>
              <RotateCw size={14} aria-hidden />
              Retry
            </button>
          </div>
        </div>
      );
    }
    return <CatalogLoading />;
  }

  return (
    <>
      {loading ? <ProgressLine /> : null}
      {status === "error" && error ? (
        <div className="catalog-banner" role="alert" data-testid="catalog-error-banner">
          <AlertTriangle size={14} aria-hidden />
          <span>
            {loadedOnce ? "Couldn't refresh" : "Couldn't read everything on the camera"}: {error.message}
          </span>
          <span className="spacer" />
          <button type="button" className="btn btn-ghost" onClick={() => void actions.refresh()}>
            Retry
          </button>
        </div>
      ) : null}
      {view.visible.length > 0 ? (
        <PhotoGrid />
      ) : view.scoped.length > 0 && allCopied && !loading ? (
        <div className="catalog-state" data-testid="nothing-new">
          <FolderCheck size={28} className="catalog-state-icon" aria-hidden />
          <h2>Nothing new to copy</h2>
          <p>Everything here has been copied to this computer.</p>
          <div className="actions">
            <button type="button" className="btn" data-testid="show-everything" onClick={actions.clearFilters}>
              Show everything
            </button>
          </div>
        </div>
      ) : view.scoped.length > 0 && filtered ? (
        <div className="catalog-state" data-testid="no-matches">
          <SearchX size={28} className="catalog-state-icon" aria-hidden />
          <h2>Nothing matches these filters</h2>
          <p>
            {plural(view.scoped.length, "item")} {view.scoped.length === 1 ? "is" : "are"} hidden by the filters above.
          </p>
          <div className="actions">
            <button type="button" className="btn" data-testid="show-everything" onClick={actions.clearFilters}>
              Show everything
            </button>
          </div>
        </div>
      ) : (
        <div className="catalog-state" data-testid="empty-catalog">
          <ImageOff size={28} className="catalog-state-icon" aria-hidden />
          <h2>{storageScope === "all" ? "No photos on the camera" : "This storage is empty"}</h2>
          <p>Photos you take show up here. Press Refresh after shooting more.</p>
        </div>
      )}
    </>
  );
}

/** The slim line over the grid while the camera is read: how far it has got. */
function ProgressLine() {
  const progress = useApp((s) => s.catalog.progress);
  const fraction = readFraction(progress);
  return (
    <div className="catalog-progress-line" data-testid="catalog-progress-line">
      <Loader2 size={12} className="spinner" aria-hidden />
      <span role="status" data-testid="catalog-progress-text">
        {readingText(progress)}
      </span>
      {fraction !== null ? <span className="catalog-progress-bar" style={{ transform: `scaleX(${fraction})` }} aria-hidden /> : null}
    </div>
  );
}

/** Progress text and placeholder tiles while the first photos load. */
function CatalogLoading() {
  const { progress, tileSize } = useAppShallow((s) => ({ progress: s.catalog.progress, tileSize: s.settings.thumbnailSize }));
  const ref = useRef<HTMLDivElement>(null);
  const { width, height } = useElementSize(ref);
  const spacing = useMemo(spacingFromTokens, []);
  const m = gridMetrics(width, tileSize, spacing);
  const rowsShown = Math.max(1, Math.ceil(height / m.rowHeight));
  const count = Math.min(120, m.columns * rowsShown);

  let text = readingText(progress);
  if (progress && progress.scanned > 0 && progress.currentFolder) text += `, ${progress.currentFolder}`;

  return (
    <div className="catalog-loading" data-testid="catalog-loading">
      <div className="catalog-loading-status" role="status" aria-live="polite">
        <Loader2 size={14} className="spinner" aria-hidden />
        <span data-testid="catalog-progress">{text}</span>
      </div>
      <div
        ref={ref}
        className="skeleton-grid"
        aria-hidden="true"
        style={{ flex: 1, gridTemplateColumns: `repeat(${m.columns}, ${m.tileWidth}px)` }}
      >
        {Array.from({ length: count }, (_, i) => (
          <div key={i} className="skeleton-tile" style={{ height: m.tileHeight, animationDelay: `${(i % m.columns) * 60}ms` }}>
            <div className="skeleton-well" style={{ width: m.wellSize, height: m.wellSize }} />
            <div className="skeleton-line" />
          </div>
        ))}
      </div>
    </div>
  );
}
