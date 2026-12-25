import { Image as ImageIcon } from "lucide-react";

import { formatNumber } from "../../lib/format";
import { THUMBNAIL_SIZE_MAX, THUMBNAIL_SIZE_MIN } from "../../lib/settings";
import type { SortOrder } from "../../lib/types";
import { KIND_FILTERS, KIND_FILTER_LABELS } from "../../store/logic/items";
import { actions, useAppShallow, useView } from "../../store";
import { Segmented, Select, type SegmentOption } from "../common/controls";

const SORT_OPTIONS: { value: SortOrder; label: string }[] = [
  { value: "newestFirst", label: "Newest first" },
  { value: "oldestFirst", label: "Oldest first" },
  { value: "name", label: "Name" },
];

export function FilterBar() {
  const view = useView();
  const { kindFilter, newOnly, sortOrder, thumbnailSize, loading, loadedOnce } = useAppShallow((s) => ({
    kindFilter: s.kindFilter,
    newOnly: s.newOnly,
    sortOrder: s.settings.sortOrder,
    thumbnailSize: s.settings.thumbnailSize,
    loading: s.catalog.status === "loading",
    loadedOnce: s.catalog.loadedOnce,
  }));

  // Counts show as soon as photos stream in. A kind with none is only ruled out once the
  // camera has been read to the end.
  const counting = loadedOnce || view.scoped.length > 0;
  const kindOptions: SegmentOption<(typeof KIND_FILTERS)[number]>[] = KIND_FILTERS.map((k) => ({
    value: k,
    label: KIND_FILTER_LABELS[k],
    name: `${KIND_FILTER_LABELS[k]}, ${view.kindCounts[k]}`,
    count: counting ? view.kindCounts[k] : undefined,
    disabled: loadedOnce && k !== "all" && view.kindCounts[k] === 0,
    testId: `kind-${k}`,
  }));

  const total = view.scoped.length;
  const shown = view.visible.length;
  const countText =
    kindFilter !== "all" || newOnly ? `${formatNumber(shown)} of ${formatNumber(total)}` : `${formatNumber(total)} ${total === 1 ? "item" : "items"}`;

  return (
    <div className="filterbar" role="group" aria-label="Filters and view">
      <Segmented label="Show kinds" options={kindOptions} value={kindFilter} onChange={actions.setKindFilter} />
      <div className="segmented">
        <button
          type="button"
          className="segment"
          aria-pressed={newOnly}
          aria-label={`New, ${formatNumber(view.newCount)}`}
          title="Show only what hasn't been copied to this computer yet"
          disabled={loadedOnce && !newOnly && view.newCount === 0}
          data-testid="new-only"
          onClick={() => actions.setNewOnly(!newOnly)}
        >
          New
          {counting ? <span className="count">{formatNumber(view.newCount)}</span> : null}
        </button>
      </div>
      <div className="filterbar-spacer" />
      {/* While the camera is read, the line above the grid says how far it has got. */}
      {loadedOnce && !loading ? (
        <span className="filterbar-status tabular" data-testid="item-count" aria-live="polite">
          {countText}
        </span>
      ) : null}
      <Select label="Sort order" value={sortOrder} options={SORT_OPTIONS} onChange={actions.setSortOrder} />
      <label className="size-slider" title="Thumbnail size">
        <ImageIcon size={12} aria-hidden />
        <input
          type="range"
          min={THUMBNAIL_SIZE_MIN}
          max={THUMBNAIL_SIZE_MAX}
          step={4}
          value={thumbnailSize}
          aria-label="Thumbnail size"
          onChange={(e) => actions.setThumbnailSize(Number(e.target.value))}
        />
        <ImageIcon size={17} aria-hidden />
      </label>
    </div>
  );
}
