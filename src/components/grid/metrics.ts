// Grid layout maths. Tiles stretch to fill the row so the grid is flush on both sides.

export interface GridSpacing {
  /** Left/right padding of the grid. */
  padX: number;
  /** Horizontal gap between tiles. */
  gapX: number;
  /** Vertical gap between rows of tiles. */
  gapY: number;
  /** Padding inside a tile, around the image well (room for the selection ring). */
  tilePad: number;
  /** Space between the well and the caption. */
  captionGap: number;
  captionHeight: number;
}

export interface GridMetrics {
  columns: number;
  tileWidth: number;
  wellSize: number;
  tileHeight: number;
  rowHeight: number;
}

export function gridMetrics(width: number, targetSize: number, s: GridSpacing): GridMetrics {
  const target = Math.max(48, targetSize);
  const inner = Math.max(0, width - 2 * s.padX);
  const columns = Math.max(1, Math.floor((inner + s.gapX) / (target + s.gapX)));
  const tileWidth = inner > 0 ? Math.max(48, Math.floor((inner - s.gapX * (columns - 1)) / columns)) : target;
  const wellSize = Math.max(0, tileWidth - 2 * s.tilePad);
  const tileHeight = s.tilePad * 2 + wellSize + s.captionGap + s.captionHeight;
  return { columns, tileWidth, wellSize, tileHeight, rowHeight: tileHeight + s.gapY };
}
