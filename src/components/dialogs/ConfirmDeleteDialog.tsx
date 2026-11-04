import { Trash2 } from "lucide-react";
import { useRef, useState } from "react";

import { plural } from "../../lib/format";
import type { PhotoItem } from "../../lib/types";
import { describeItems, fileCount } from "../../store/logic/items";
import { actions, useApp, useView } from "../../store";
import { destructiveButton } from "../common/destructive";
import { Dialog } from "../common/Dialog";

/** "Delete 12 photos (20 files) from the camera?" */
export function deleteQuestion(items: readonly PhotoItem[]): string {
  const files = fileCount(items);
  if (items.length === 1) {
    const [item] = items;
    return `Delete ${item.baseName}${files > 1 ? ` (${plural(files, "file")})` : ""} from the camera?`;
  }
  return `Delete ${describeItems(items)}${files !== items.length ? ` (${plural(files, "file")})` : ""} from the camera?`;
}

export function ConfirmDeleteDialog() {
  const pending = useApp((s) => s.pendingDelete);
  // A fresh body per request, so "Don't ask again" never carries over from a cancelled one.
  return pending ? <ConfirmDeleteBody key={pending.itemIds.join(",")} itemIds={pending.itemIds} /> : null;
}

function ConfirmDeleteBody({ itemIds }: { itemIds: string[] }) {
  const view = useView();
  const [dontAsk, setDontAsk] = useState(false);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const items = itemIds.map((id) => view.byId.get(id)).filter((i): i is PhotoItem => i !== undefined);
  if (items.length === 0) return null;
  const protectedCount = items.filter((i) => i.protected).length;

  return (
    <Dialog
      title={deleteQuestion(items)}
      onClose={actions.cancelDelete}
      dismissOnBackdrop={false}
      initialFocus={confirmRef}
      testId="confirm-delete"
      footer={
        <>
          <label className="check-row inline">
            <input type="checkbox" checked={dontAsk} onChange={(e) => setDontAsk(e.target.checked)} />
            <span>Don't ask again</span>
          </label>
          <span className="spacer" />
          <button type="button" className="btn" onClick={actions.cancelDelete}>
            Cancel
          </button>
          <button
            ref={confirmRef}
            type="button"
            className="btn btn-danger"
            // Enter confirms; a Space meant to close the viewer behind the dialog doesn't.
            {...destructiveButton}
            onClick={() => void actions.confirmDelete(dontAsk)}
          >
            <Trash2 size={14} aria-hidden />
            Delete
          </button>
        </>
      }
    >
      <p>This can't be undone.</p>
      {protectedCount > 0 ? (
        <p className="dialog-note">
          {protectedCount === 1 ? "One of them is" : `${protectedCount} of them are`} protected on the camera, so{" "}
          {protectedCount === 1 ? "it" : "they"} will stay.
        </p>
      ) : null}
    </Dialog>
  );
}
