import { Copy, FolderOpen, FolderInput, Trash2, X } from "lucide-react";
import { useMemo } from "react";

import { formatBytes, plural } from "../../lib/format";
import { FOLDER_LAYOUT_LABELS, shortenPath } from "../../lib/paths";
import { describeItems, fileCount, totalBytes } from "../../store/logic/items";
import { actions, isTransferRunning, useAppShallow, useView } from "../../store";
import { destructiveButton } from "../common/destructive";

export const NO_DELETE_REASON = "This camera can't delete files over USB, so photos can only be copied.";
const BUSY_REASON = "Wait for the current transfer or delete to finish.";

/** Bottom bar: what's selected, where it goes, and what to do with it. */
export function ActionBar() {
  const view = useView();
  const { selected, canDelete, busy, destinationDir, layout } = useAppShallow((s) => ({
    selected: s.selection.selected,
    canDelete: s.camera?.capabilities.canDelete ?? false,
    busy: isTransferRunning(s.transfer) || s.deleting,
    destinationDir: s.settings.destinationDir,
    layout: s.settings.folderLayout,
  }));

  const selectedItems = useMemo(
    () => (selected.size ? view.visible.filter((i) => selected.has(i.id)) : []),
    [selected, view.visible],
  );
  const picked = useMemo(() => view.visible.filter((i) => view.marksById[i.id] === "pick"), [view]);
  const rejected = useMemo(() => view.visible.filter((i) => view.marksById[i.id] === "reject"), [view]);

  const ids = (items: readonly { id: string }[]) => items.map((i) => i.id);
  const moveTitle = !canDelete ? NO_DELETE_REASON : busy ? BUSY_REASON : "Copy to the folder, check each file, then delete it from the camera";
  const deleteTitle = !canDelete ? NO_DELETE_REASON : busy ? BUSY_REASON : "Delete from the camera";

  let info;
  let buttons;
  if (selectedItems.length > 0) {
    const files = fileCount(selectedItems);
    info = (
      <span className="actionbar-summary" data-testid="selection-summary">
        <strong>{describeItems(selectedItems)} selected</strong>
        <span className="dim tabular">
          {files !== selectedItems.length ? ` · ${plural(files, "file")}` : ""} · {formatBytes(totalBytes(selectedItems))}
        </span>
      </span>
    );
    buttons = (
      <>
        <button
          type="button"
          className={`btn${canDelete ? "" : " btn-primary"}`}
          disabled={busy}
          title={busy ? BUSY_REASON : "Copy to the folder and keep them on the camera"}
          onClick={() => void actions.startTransfer("copy", ids(selectedItems))}
        >
          <Copy size={14} aria-hidden />
          Copy
        </button>
        <button
          type="button"
          className={`btn${canDelete ? " btn-primary" : ""}`}
          aria-disabled={!canDelete || busy}
          title={moveTitle}
          data-testid="move-button"
          {...destructiveButton}
          onClick={() => {
            if (canDelete && !busy) void actions.startTransfer("move", ids(selectedItems));
          }}
        >
          <FolderInput size={14} aria-hidden />
          Move
        </button>
        <button
          type="button"
          className="btn btn-danger-quiet"
          aria-disabled={!canDelete || busy}
          title={deleteTitle}
          data-testid="delete-button"
          {...destructiveButton}
          onClick={() => {
            if (canDelete && !busy) actions.requestDelete(ids(selectedItems));
          }}
        >
          <Trash2 size={14} aria-hidden />
          Delete
        </button>
        <button type="button" className="btn btn-ghost" title="Clear the selection (Esc)" onClick={actions.clearSelection}>
          <X size={14} aria-hidden />
          Clear
        </button>
      </>
    );
  } else if (picked.length > 0 || rejected.length > 0) {
    info = (
      <span className="actionbar-summary dim">
        {[picked.length ? `${plural(picked.length, "pick")}` : null, rejected.length ? `${plural(rejected.length, "reject")}` : null]
          .filter(Boolean)
          .join(" · ")}
      </span>
    );
    buttons = (
      <>
        {rejected.length > 0 && canDelete ? (
          <button
            type="button"
            className="btn btn-danger-quiet"
            disabled={busy}
            title={busy ? BUSY_REASON : "Delete every rejected photo shown from the camera"}
            {...destructiveButton}
            onClick={() => actions.requestDelete(ids(rejected))}
          >
            <Trash2 size={14} aria-hidden />
            Delete {rejected.length} rejected
          </button>
        ) : null}
        {picked.length > 0 ? (
          canDelete ? (
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              title={busy ? BUSY_REASON : "Move every picked photo shown to the folder"}
              {...destructiveButton}
              onClick={() => void actions.startTransfer("move", ids(picked))}
            >
              <FolderInput size={14} aria-hidden />
              Move {picked.length} picked
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              title={busy ? BUSY_REASON : NO_DELETE_REASON}
              onClick={() => void actions.startTransfer("copy", ids(picked))}
            >
              <Copy size={14} aria-hidden />
              Copy {picked.length} picked
            </button>
          )
        ) : null}
      </>
    );
  } else {
    // Nothing to select (an empty camera, or everything filtered out): no hint.
    info =
      view.visible.length > 0 ? (
        <span className="actionbar-hint" data-testid="actionbar-hint">
          Select photos, or press <kbd>Space</kbd> to preview
        </span>
      ) : null;
    buttons = null;
  }

  return (
    <footer className="actionbar" data-testid="actionbar">
      <div className="actionbar-info">{info}</div>
      <button
        type="button"
        className="destination-chip"
        title={`${destinationDir ? `${destinationDir}, ${FOLDER_LAYOUT_LABELS[layout].toLowerCase()}` : "No folder chosen"}. Click to choose another folder.`}
        onClick={() => void actions.pickDestination()}
        data-testid="destination-chip"
      >
        <FolderOpen size={14} aria-hidden />
        <span className="destination-path">{destinationDir ? shortenPath(destinationDir) : "Choose a folder"}</span>
        <span className="destination-layout">{FOLDER_LAYOUT_LABELS[layout]}</span>
      </button>
      <div className="actionbar-actions">{buttons}</div>
    </footer>
  );
}
