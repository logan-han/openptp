import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, type CSSProperties } from "react";

import { PRIORITY_NEARBY, PRIORITY_VISIBLE } from "../../lib/thumbQueue";
import { actions, useAppShallow, useView } from "../../store";
import { isCopied, type ItemGroup } from "../../store/logic/items";
import { buildRows, rowOfItem } from "../../store/logic/layout";
import { readPxToken, useElementSize } from "../../hooks/useElementSize";
import { gridMetrics, type GridSpacing } from "./metrics";
import { Tile } from "./Tile";
import "./grid.css";

/** Height of a day header row (the CSS uses the same value via --group-header-height). */
export const HEADER_HEIGHT = 40;
const CAPTION_HEIGHT = 20;
/** Narrower tiles can't fit a file name and a RAW+JPG badge, so they show just the name. */
export const COMPACT_TILE_WIDTH = 140;

export function spacingFromTokens(): GridSpacing {
  return {
    padX: readPxToken("--space-4", 16),
    gapX: readPxToken("--space-2", 8),
    gapY: readPxToken("--space-2", 8),
    tilePad: readPxToken("--space-1", 4),
    captionGap: readPxToken("--space-1", 4),
    captionHeight: CAPTION_HEIGHT,
  };
}

/** Last header index at or before `index` (headers are sorted). */
function activeHeaderFor(headers: readonly number[], index: number): number {
  let lo = 0;
  let hi = headers.length - 1;
  let found = headers[0] ?? 0;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (headers[mid] <= index) {
      found = headers[mid];
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return found;
}

/** The virtualised photo grid, grouped by day with sticky headers. */
export function PhotoGrid() {
  const view = useView();
  const { tileSize, session, copied, selected, focusId, focusRequest, kindFilter, newOnly, scope, sortOrder } = useAppShallow((s) => ({
    tileSize: s.settings.thumbnailSize,
    session: s.camera?.session ?? 0,
    copied: s.catalog.copied,
    selected: s.selection.selected,
    focusId: s.selection.focusId,
    focusRequest: s.focusRequest,
    kindFilter: s.kindFilter,
    newOnly: s.newOnly,
    scope: s.storageScope,
    sortOrder: s.settings.sortOrder,
  }));

  const scrollRef = useRef<HTMLDivElement>(null);
  const { width, height } = useElementSize(scrollRef);
  const spacing = useMemo(spacingFromTokens, []);
  const metrics = useMemo(() => gridMetrics(width, tileSize, spacing), [width, tileSize, spacing]);
  const rows = useMemo(() => buildRows(view.groups, metrics.columns), [view.groups, metrics.columns]);
  const headers = useMemo(() => rows.flatMap((r, i) => (r.type === "header" ? [i] : [])), [rows]);

  const activeHeaderRef = useRef(0);
  const rangeExtractor = useCallback(
    (range: Range) => {
      const active = activeHeaderFor(headers, range.startIndex);
      activeHeaderRef.current = active;
      const next = new Set([active, ...defaultRangeExtractor(range)]);
      return [...next].sort((a, b) => a - b);
    },
    [headers],
  );

  // The virtualizer only re-reads sizes when getItemKey changes, so it depends on the layout.
  const getItemKey = useCallback((i: number) => rows[i]?.key ?? i, [rows, metrics.rowHeight]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => (rows[i]?.type === "header" ? HEADER_HEIGHT : metrics.rowHeight),
    getItemKey,
    overscan: 3,
    rangeExtractor,
    scrollPaddingStart: HEADER_HEIGHT,
    paddingEnd: spacing.gapY * 2,
  });

  // Tell keyboard navigation how the grid is laid out.
  useEffect(() => {
    const pageRows = Math.max(1, Math.floor((height - HEADER_HEIGHT) / Math.max(1, metrics.rowHeight)));
    actions.setGridMetrics(metrics.columns, pageRows);
  }, [metrics.columns, metrics.rowHeight, height]);

  // A different set of photos starts at the top.
  useLayoutEffect(() => {
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [kindFilter, newOnly, scope, sortOrder]);

  // Keyboard moves: bring the tile into view, then give it DOM focus.
  useEffect(() => {
    if (!focusRequest) return;
    const index = view.indexById.get(focusRequest.id);
    if (index === undefined) return;
    const row = rowOfItem(rows, index);
    if (row >= 0) virtualizer.scrollToIndex(row, { align: "auto" });
    let tries = 0;
    let frame = 0;
    const focusTile = () => {
      const el = scrollRef.current?.querySelector<HTMLElement>(`[data-id="${focusRequest.id}"]`);
      if (el) {
        if (document.activeElement !== el) el.focus({ preventScroll: true });
        return;
      }
      if (tries++ < 8) frame = requestAnimationFrame(focusTile);
    };
    frame = requestAnimationFrame(focusTile);
    return () => cancelAnimationFrame(frame);
    // Only a new request moves focus, not every re-render.
  }, [focusRequest]);

  const items = virtualizer.getVirtualItems();
  const activeHeader = activeHeaderRef.current;
  const visibleRange = virtualizer.range;
  const scrollOffset = virtualizer.scrollOffset ?? 0;

  // Push the stuck header up as the next day's header arrives.
  const nextHeader = headers.find((h) => h > activeHeader);
  const nextStart = nextHeader !== undefined ? virtualizer.measurementsCache[nextHeader]?.start : undefined;
  const push = nextStart !== undefined ? Math.min(0, nextStart - scrollOffset - HEADER_HEIGHT) : 0;

  const tabStopId = focusId && view.indexById.has(focusId) ? focusId : (view.order[0] ?? null);
  const tabStopRendered =
    tabStopId !== null &&
    items.some((vi) => {
      const r = rows[vi.index];
      if (!r || r.type !== "tiles") return false;
      const i = view.indexById.get(tabStopId)!;
      return i >= r.start && i < r.end;
    });

  return (
    <div
      ref={scrollRef}
      className="grid-scroll"
      role="grid"
      aria-label="Photos"
      aria-multiselectable="true"
      aria-rowcount={rows.length}
      tabIndex={tabStopRendered ? -1 : 0}
      data-testid="photo-grid"
      onFocus={(e) => {
        // Tabbing onto the grid itself (its tab stop is scrolled away): hand focus to that tile.
        if (e.target === e.currentTarget && tabStopId) actions.focusItem(tabStopId);
      }}
      onMouseDown={(e) => {
        const t = e.target as HTMLElement;
        if (e.button === 0 && !e.shiftKey && !e.metaKey && !e.ctrlKey && (t === e.currentTarget || t.dataset.gridBlank === "true")) {
          actions.clearSelection();
        }
      }}
    >
      <div className="grid-inner" data-grid-blank="true" style={{ height: virtualizer.getTotalSize() }}>
        {items.map((vi) => {
          const row = rows[vi.index];
          if (!row) return null;
          if (row.type === "header") {
            const group = view.groups[row.groupIndex];
            const sticky = vi.index === activeHeader;
            const style: CSSProperties = sticky
              ? { position: "sticky", top: 0, height: HEADER_HEIGHT, transform: push ? `translateY(${push}px)` : undefined }
              : { position: "absolute", top: 0, height: HEADER_HEIGHT, transform: `translateY(${vi.start}px)` };
            return (
              <GroupHeader
                key={row.key}
                group={group}
                ids={view.order.slice(group.start, group.start + group.count)}
                selected={selected}
                style={style}
                sticky={sticky}
                rowIndex={vi.index}
              />
            );
          }
          const inView = visibleRange !== null && vi.index >= visibleRange.startIndex && vi.index <= visibleRange.endIndex;
          return (
            <div
              key={row.key}
              role="row"
              aria-rowindex={vi.index + 1}
              className="grid-row"
              data-grid-blank="true"
              style={{
                height: metrics.rowHeight,
                transform: `translateY(${vi.start}px)`,
                gridTemplateColumns: `repeat(${metrics.columns}, ${metrics.tileWidth}px)`,
              }}
            >
              {view.visible.slice(row.start, row.end).map((item) => (
                <Tile
                  key={item.id}
                  item={item}
                  session={session}
                  copied={isCopied(item, copied)}
                  selected={selected.has(item.id)}
                  tabbable={item.id === tabStopId}
                  wellSize={metrics.wellSize}
                  height={metrics.tileHeight}
                  compact={metrics.tileWidth < COMPACT_TILE_WIDTH}
                  priority={inView ? PRIORITY_VISIBLE : PRIORITY_NEARBY}
                />
              ))}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function GroupHeader({
  group,
  ids,
  selected,
  style,
  sticky,
  rowIndex,
}: {
  group: ItemGroup;
  ids: string[];
  selected: ReadonlySet<string>;
  style: CSSProperties;
  sticky: boolean;
  rowIndex: number;
}) {
  let count = 0;
  for (const id of ids) if (selected.has(id)) count += 1;
  const all = count === ids.length && ids.length > 0;
  const some = count > 0 && !all;
  return (
    <div
      role="row"
      aria-rowindex={rowIndex + 1}
      className={`group-header${sticky ? " is-sticky" : ""}`}
      style={style}
      data-testid="group-header"
    >
      <div role="rowheader" className="group-header-cell">
        <input
          type="checkbox"
          className="group-check"
          checked={all}
          ref={(el) => {
            if (el) el.indeterminate = some;
          }}
          aria-label={`Select ${group.title}`}
          title={all ? "Deselect this group" : "Select this group"}
          onChange={(e) => actions.setGroupSelected(ids, e.target.checked)}
        />
        <span className="group-title">{group.title}</span>
        <span className="group-summary">· {group.summary}</span>
        {count > 0 ? <span className="group-selected tabular">{count} selected</span> : null}
      </div>
    </div>
  );
}
