/** Neighbouring thumbnails under the photo; the current one stays in the middle. */
import { Check, Film, ImageOff } from "lucide-react";
import { memo, useState } from "react";

import type { PhotoItem } from "../../lib/types";
import { formatPosition } from "./format";
import { thumbnailSrc } from "./media";

/** Thumbnails shown either side of the current photo. */
export const FILMSTRIP_RADIUS = 20;
/** Thumbnail width plus gap, in CSS px; matches .pv-strip-thumb in preview.css. */
const SLOT = 64;

export interface FilmstripProps {
  items: PhotoItem[];
  index: number;
  session: number;
  /** The selected photos, which carry the grid's tick here too. */
  selected: ReadonlySet<string>;
  onNavigate(index: number): void;
}

export const Filmstrip = memo(function Filmstrip({ items, index, session, selected, onNavigate }: FilmstripProps) {
  const [failed, setFailed] = useState<ReadonlySet<string>>(() => new Set());
  const start = Math.max(0, index - FILMSTRIP_RADIUS);
  const end = Math.min(items.length, index + FILMSTRIP_RADIUS + 1);
  const total = items.length;

  return (
    <nav className="pv-strip" aria-label="Filmstrip">
      <div className="pv-strip-track">
        {items.slice(start, end).map((it, k) => {
          const i = start + k;
          const offset = i - index;
          const isSelected = selected.has(it.id);
          return (
            <button
              key={it.id}
              type="button"
              tabIndex={-1}
              className="pv-strip-thumb"
              style={{ transform: `translateX(${offset * SLOT}px)` }}
              data-current={offset === 0 || undefined}
              data-selected={isSelected || undefined}
              aria-current={offset === 0 ? "true" : undefined}
              aria-label={`${it.baseName}, ${formatPosition(i, total)}${isSelected ? ", selected" : ""}`}
              onClick={() => onNavigate(i)}
            >
              {failed.has(it.id) ? (
                <span className="pv-strip-placeholder" aria-hidden="true">
                  {it.kind === "video" ? <Film size={18} /> : <ImageOff size={18} />}
                </span>
              ) : (
                <img
                  src={thumbnailSrc(session, it)}
                  alt=""
                  loading="lazy"
                  decoding="async"
                  draggable={false}
                  onError={() => setFailed((prev) => new Set(prev).add(it.id))}
                />
              )}
              {it.kind === "video" && !failed.has(it.id) ? (
                <span className="pv-strip-badge" aria-hidden="true">
                  <Film size={12} />
                </span>
              ) : null}
              {isSelected ? (
                <span className="pv-strip-check" aria-hidden="true">
                  <Check size={10} strokeWidth={3} />
                </span>
              ) : null}
            </button>
          );
        })}
      </div>
    </nav>
  );
});
