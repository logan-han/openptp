import type { ReactNode } from "react";

import { isMac, modKeyLabel } from "../../lib/platform";
import { actions, useApp } from "../../store";
import { Dialog } from "../common/Dialog";

function Keys({ keys }: { keys: string[] }) {
  return (
    <span className="keys">
      {keys.map((k, i) => (
        <kbd key={`${k}-${i}`}>{k}</kbd>
      ))}
    </span>
  );
}

const mod = (key: string) => [modKeyLabel, key];

interface ShortcutRow {
  keys: ReactNode;
  label: string;
  /** Deletes from the camera: left out for a camera that only allows copying. */
  deletes?: boolean;
}

const GROUPS: { title: string; rows: ShortcutRow[] }[] = [
  {
    title: "Grid",
    rows: [
      { keys: <Keys keys={["←", "→", "↑", "↓"]} />, label: "Move between photos" },
      { keys: <Keys keys={["Shift", "Arrows"]} />, label: "Extend the selection" },
      { keys: <Keys keys={mod("A")} />, label: "Select every photo shown" },
      { keys: <Keys keys={["Esc"]} />, label: "Clear the selection" },
      { keys: <Keys keys={["Space"]} />, label: "Preview (Enter works too)" },
      { keys: <Keys keys={[isMac ? "⌫" : "Delete"]} />, label: "Delete from the camera (asks first)", deletes: true },
    ],
  },
  {
    title: "Viewer",
    rows: [
      { keys: <Keys keys={["←", "→"]} />, label: "Previous and next photo" },
      { keys: <Keys keys={["Home", "End"]} />, label: "First and last photo" },
      { keys: <Keys keys={["S"]} />, label: "Select or deselect the photo" },
      { keys: <Keys keys={["I"]} />, label: "Show or hide the photo info" },
      { keys: <Keys keys={["Z"]} />, label: "Zoom in and out (double-click works too)" },
      { keys: <Keys keys={["C"]} />, label: "Crop" },
      { keys: <Keys keys={[isMac ? "⌫" : "Delete"]} />, label: "Delete the photo from the camera (asks first)", deletes: true },
      { keys: <Keys keys={["Esc"]} />, label: "Close the viewer, keeping the selection (Space works too)" },
    ],
  },
  {
    title: "Crop",
    rows: [
      { keys: <Keys keys={["Arrows"]} />, label: "Move the crop (with Shift, in bigger steps)" },
      { keys: <Keys keys={["R"]} />, label: "Rotate clockwise (Shift+R anticlockwise)" },
      { keys: <Keys keys={["F"]} />, label: "Flip left to right" },
      { keys: <Keys keys={["X"]} />, label: "Swap portrait and landscape" },
      { keys: <Keys keys={["Enter"]} />, label: "Save the crop" },
      { keys: <Keys keys={["Esc"]} />, label: "Cancel" },
    ],
  },
  {
    title: "App",
    rows: [
      { keys: <Keys keys={mod("R")} />, label: "Refresh from the camera" },
      { keys: <Keys keys={mod(",")} />, label: "Settings" },
      { keys: <Keys keys={["?"]} />, label: "Show these shortcuts" },
    ],
  },
];

export function ShortcutsDialog() {
  // With no camera connected, every shortcut is listed.
  const canDelete = useApp((s) => s.camera?.capabilities.canDelete ?? true);
  return (
    <Dialog title="Keyboard shortcuts" onClose={actions.closeDialog} testId="shortcuts-dialog" focusPanel>
      <div className="shortcuts">
        {GROUPS.map((g) => (
          <section key={g.title} className="shortcuts-group">
            <h3 className="shortcuts-title">{g.title}</h3>
            <dl>
              {g.rows.filter((r) => canDelete || !r.deletes).map((r) => (
                <div key={r.label} className="shortcut-row">
                  <dt>{r.keys}</dt>
                  <dd>{r.label}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
        <p className="shortcuts-note">Shortcuts pause while you're typing in a field or a dialog is open.</p>
      </div>
    </Dialog>
  );
}
