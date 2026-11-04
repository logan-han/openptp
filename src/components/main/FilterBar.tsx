import { Check, Image as ImageIcon, Loader2, X } from "lucide-react";
import type { ReactElement } from "react";

import { formatNumber, plural } from "../../lib/format";
import type { SortOrder } from "../../lib/types";
import { KIND_FILTERS, KIND_FILTER_LABELS, MARK_FILTERS, MARK_FILTER_LABELS, type MarkFilter } from "../../store/logic/items";
import { actions, useAppShallow, useView } from "../../store";
import { Segmented, Select, type SegmentOption } from "../common/controls";

const SORT_OPTIONS: { value: SortOrder; label: string }[] = [
  { value: "newestFirst", label: "Newest first" },
  { value: "oldestFirst", label: "Oldest first" },
  { value: "name", label: "Name" },
];

const MARK_ICONS: Partial<Record<MarkFilter, ReactElement>> = {
  pick: <Check size={12} aria-hidden className="mark-icon pick" />,
  reject: <X size={12} aria-hidden className="mark-icon reject" />,
};

export function FilterBar() {
  const view = useView();
  const { kindFilter, markFilter, sortOrder, thumbnailSize, progress, loading, loadedOnce } = useAppShallow((s) => ({
    kindFilter: s.kindFilter,
    markFilter: s.markFilter,
    sortOrder: s.settings.sortOrder,
    thumbnailSize: s.settings.thumbnailSize,
    progress: s.catalog.progress,
    loading: s.catalog.status === "loading",
    loadedOnce: s.catalog.loadedOnce,
  }));

  const kindOptions: SegmentOption<(typeof KIND_FILTERS)[number]>[] = KIND_FILTERS.map((k) => ({
    value: k,
    label: KIND_FILTER_LABELS[k],
    name: `${KIND_FILTER_LABELS[k]}, ${view.kindCounts[k]}`,
    count: loadedOnce ? view.kindCounts[k] : undefined,
    disabled: loadedOnce && k !== "all" && view.kindCounts[k] === 0,
    testId: `kind-${k}`,
  }));
  const markOptions: SegmentOption<MarkFilter>[] = MARK_FILTERS.map((m) => ({
    value: m,
    label: (
      <>
        {MARK_ICONS[m]}
        {MARK_FILTER_LABELS[m]}
      </>
    ),
    name: `${MARK_FILTER_LABELS[m]}, ${view.markCounts[m]}`,
    count: loadedOnce && (m === "pick" || m === "reject") ? view.markCounts[m] : undefined,
    testId: `mark-${m}`,
  }));

  const total = view.scoped.length;
  const shown = view.visible.length;
  const filtered = kindFilter !== "all" || markFilter !== "all";
  const countText = filtered ? `${formatNumber(shown)} of ${formatNumber(total)}` : `${formatNumber(total)} ${total === 1 ? "item" : "items"}`;

  return (
    <div className="filterbar" role="group" aria-label="Filters and view">
      <Segmented label="Show kinds" options={kindOptions} value={kindFilter} onChange={actions.setKindFilter} />
      <Segmented
        label="Show marks"
        options={markOptions}
        value={markFilter}
        onChange={actions.setMarkFilter}
        className="mark-filter"
      />
      <div className="filterbar-spacer" />
      {!loadedOnce ? null : loading ? (
        <span className="filterbar-status" role="status">
          <Loader2 size={13} className="spinner" aria-hidden />
          {progress && progress.scanned > 0 ? `Reading camera… ${plural(progress.scanned, "item")}` : "Reading camera…"}
        </span>
      ) : (
        <span className="filterbar-status tabular" data-testid="item-count" aria-live="polite">
          {countText}
        </span>
      )}
      <Select label="Sort order" value={sortOrder} options={SORT_OPTIONS} onChange={actions.setSortOrder} />
      <label className="size-slider" title="Thumbnail size">
        <ImageIcon size={12} aria-hidden />
        <input
          type="range"
          min={96}
          max={400}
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
