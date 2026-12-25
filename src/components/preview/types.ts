import type { CropResult, PhotoItem, Settings } from "../../lib/types";

/**
 * Contract between the app shell (renders the viewer) and the preview/crop feature
 * (src/components/preview/**). The shell owns state and confirmations; the viewer owns
 * everything inside the full-screen overlay, including the crop editor, which talks to
 * `api.cropAndSave` / `api.previewUrl` / `api.thumbnailUrl` / `api.itemMetadata` itself.
 */
export interface PreviewModalProps {
  /** The current filtered + sorted grid list, for prev/next navigation. */
  items: PhotoItem[];
  /** Index into `items` of the shown item. */
  index: number;
  /** CameraDetails.session, for media URLs. */
  session: number;
  /**
   * Camera supports DeleteObject. When false (a camera that only allows copying), Move, Delete
   * and the crop editor's "delete the original" aren't offered, and the Delete key only says
   * where to delete instead.
   */
  canDelete: boolean;
  /** Handles of the files that have been copied to this computer. */
  copied: ReadonlySet<number>;
  /** Ids of the selected photos: the grid's selection, which the viewer adds to and takes from. */
  selected: ReadonlySet<string>;
  settings: Settings;
  onNavigate(index: number): void;
  onClose(): void;
  /** Select the photo, or deselect it when it is selected. */
  onToggleSelect(itemId: string): void;
  /** Shell runs the job with the current destination settings and shows progress. */
  onCopy(itemIds: string[]): void;
  onMove(itemIds: string[]): void;
  /** Shell confirms (if settings.confirmDelete), deletes, and updates `items`/`index`. */
  onDelete(itemIds: string[]): void;
  /** Called after a successful crop save (shell shows a toast; if originals were deleted it
   *  removes them from the grid using result.deleted). */
  onCropSaved(itemId: string, result: CropResult): void;
}
