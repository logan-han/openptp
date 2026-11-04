import { Check, Lock, X } from "lucide-react";
import { memo, type CSSProperties } from "react";

import { api } from "../../lib/api";
import { formatCameraDateTime } from "../../lib/format";
import { hasPrimaryModifier } from "../../lib/platform";
import type { Mark, PhotoItem } from "../../lib/types";
import { actions } from "../../store";
import { classifyItem, itemBadge, itemDate, primaryFile } from "../../store/logic/items";
import { Thumbnail, type FormatKind } from "./Thumbnail";

function formatKind(item: PhotoItem): FormatKind {
  const cls = classifyItem(item);
  if (cls === "video") return "video";
  if (cls === "raw") return "raw";
  if (cls === "other") return item.kind === "photo" ? "photo" : "other";
  return "photo";
}

const MARK_WORDS: Record<Mark, string> = { pick: "picked", reject: "rejected" };

interface TileProps {
  item: PhotoItem;
  session: number;
  selected: boolean;
  /** The roving tab stop. */
  tabbable: boolean;
  mark: Mark | undefined;
  wellSize: number;
  height: number;
  /** Small tiles: the caption shows the name only (the badge is still in the label). */
  compact?: boolean;
  priority: number;
}

export const Tile = memo(function Tile({ item, session, selected, tabbable, mark, wellSize, height, compact, priority }: TileProps) {
  const primary = primaryFile(item);
  const url = api.thumbnailUrl(session, item.primary, `${primary.size}-${primary.filename}`);
  const badge = itemBadge(item);
  const label = [
    item.baseName,
    badge,
    formatCameraDateTime(itemDate(item), "no date"),
    mark ? MARK_WORDS[mark] : null,
    item.protected ? "protected" : null,
  ]
    .filter(Boolean)
    .join(", ");
  const wellStyle: CSSProperties = { width: wellSize, height: wellSize };

  return (
    <div
      role="gridcell"
      className="tile"
      data-id={item.id}
      data-testid="tile"
      data-name={item.baseName}
      data-selected={selected ? "true" : undefined}
      data-mark={mark}
      aria-selected={selected}
      aria-label={label}
      tabIndex={tabbable ? 0 : -1}
      style={{ height }}
      onClick={(e) => actions.clickItem(item.id, { toggle: hasPrimaryModifier(e), range: e.shiftKey })}
      onDoubleClick={() => actions.openViewer(item.id)}
    >
      <div className="tile-well" style={wellStyle}>
        <Thumbnail url={url} priority={priority} kind={formatKind(item)} label={badge} />
        <span
          className="tile-check"
          aria-hidden="true"
          onClick={(e) => {
            e.stopPropagation();
            actions.toggleItem(item.id);
          }}
          onDoubleClick={(e) => e.stopPropagation()}
        >
          {selected ? <Check size={12} strokeWidth={3} /> : null}
        </span>
        {mark ? (
          <span className={`tile-mark is-${mark}`} aria-hidden="true">
            {mark === "pick" ? <Check size={12} strokeWidth={3} /> : <X size={12} strokeWidth={3} />}
          </span>
        ) : null}
        {item.protected ? (
          <span className="tile-lock" title="Protected on the camera">
            <Lock size={11} aria-hidden />
          </span>
        ) : null}
      </div>
      <div className="tile-caption">
        <span className="tile-name">{item.baseName}</span>
        {compact ? null : <span className={`badge${item.hasRaw && item.hasJpeg ? " is-pair" : ""}`}>{badge}</span>}
      </div>
    </div>
  );
});
