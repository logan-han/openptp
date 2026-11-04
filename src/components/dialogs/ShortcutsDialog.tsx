import type { ReactNode } from "react";

import { isMac, modKeyLabel } from "../../lib/platform";
import { actions } from "../../store";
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

const GROUPS: { title: string; rows: { keys: ReactNode; label: string }[] }[] = [
  {
    title: "Browsing",
    rows: [
      { keys: <Keys keys={["←", "→", "↑", "↓"]} />, label: "Move between photos" },
      { keys: <Keys keys={["Shift", "Arrows"]} />, label: "Extend the selection" },
      { keys: <Keys keys={mod("A")} />, label: "Select every photo shown" },
      { keys: <Keys keys={["Esc"]} />, label: "Clear the selection" },
      { keys: <Keys keys={["Space"]} />, label: "Preview (Enter works too)" },
    ],
  },
  {
    title: "Culling",
    rows: [
      { keys: <Keys keys={["P"]} />, label: "Pick" },
      { keys: <Keys keys={["X"]} />, label: "Reject" },
      { keys: <Keys keys={["U"]} />, label: "Clear the mark" },
      { keys: <Keys keys={[isMac ? "⌫" : "Delete"]} />, label: "Delete from the camera (asks first)" },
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
  return (
    <Dialog title="Keyboard shortcuts" onClose={actions.closeDialog} testId="shortcuts-dialog" focusPanel>
      <div className="shortcuts">
        {GROUPS.map((g) => (
          <section key={g.title} className="shortcuts-group">
            <h3 className="shortcuts-title">{g.title}</h3>
            <dl>
              {g.rows.map((r) => (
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
