import type { CropResult, Mark, PhotoItem, Settings } from "../../lib/types";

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
  /** Camera supports DeleteObject. When false, hide Delete/Move-style actions. */
  canDelete: boolean;
  marks: Record<string, Mark>;
  settings: Settings;
  onNavigate(index: number): void;
  onClose(): void;
  /** null clears the mark. */
  onMark(itemId: string, mark: Mark | null): void;
  /** Shell runs the job with the current destination settings and shows progress. */
  onCopy(itemIds: string[]): void;
  onMove(itemIds: string[]): void;
  /** Shell confirms (if settings.confirmDelete), deletes, and updates `items`/`index`. */
  onDelete(itemIds: string[]): void;
  /** Called after a successful crop save (shell shows a toast; if originals were deleted it
   *  removes them from the grid using result.deleted). */
  onCropSaved(itemId: string, result: CropResult): void;
}
