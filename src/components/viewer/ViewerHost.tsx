import { useCallback, useEffect } from "react";

import type { CropResult } from "../../lib/types";
import { actions, useApp, useView } from "../../store";
import { resolveViewerIndex } from "../../store/logic/viewer";
import { PreviewModal } from "../preview/PreviewModal";

/**
 * Renders the viewer (PreviewModal, owned by the preview feature) over the grid and wires it
 * to the shell's actions. When the shown photo leaves the list (deleted, moved, or gone after
 * a refresh), the viewer stays at the same position, which now holds the next photo, and
 * closes when nothing is left.
 */
export function ViewerHost() {
  const viewer = useApp((s) => s.viewer);
  const camera = useApp((s) => s.camera);
  const settings = useApp((s) => s.settings);
  const selected = useApp((s) => s.selection.selected);
  const unconfirmed = useApp((s) => s.catalog.unconfirmed);
  const view = useView();

  const index = resolveViewerIndex(viewer, view.order, view.indexById);

  // Re-anchor on the photo now shown, or close when the list emptied.
  useEffect(() => {
    if (!viewer) return;
    if (index < 0) {
      actions.closeViewer();
      return;
    }
    if (view.order[index] !== viewer.itemId || viewer.index !== index) actions.setViewerIndex(index);
  }, [viewer, index, view.order]);

  const onToggleSelect = useCallback((itemId: string) => actions.toggleItem(itemId), []);
  const onCopy = useCallback((ids: string[]) => void actions.startTransfer("copy", ids), []);
  const onMove = useCallback((ids: string[]) => void actions.startTransfer("move", ids), []);
  const onDelete = useCallback((ids: string[]) => actions.requestDelete(ids), []);
  const onCropSaved = useCallback((itemId: string, result: CropResult) => actions.cropSaved(itemId, result), []);

  if (!viewer || !camera || index < 0) return null;
  return (
    <PreviewModal
      items={view.visible}
      index={index}
      session={camera.session}
      canDelete={camera.capabilities.canDelete}
      selected={selected}
      unconfirmed={unconfirmed}
      settings={settings}
      onNavigate={actions.setViewerIndex}
      onClose={actions.closeViewer}
      onToggleSelect={onToggleSelect}
      onCopy={onCopy}
      onMove={onMove}
      onDelete={onDelete}
      onCropSaved={onCropSaved}
    />
  );
}
