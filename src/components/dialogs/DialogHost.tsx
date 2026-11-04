import { useApp } from "../../store";
import { ConfirmDeleteDialog } from "./ConfirmDeleteDialog";
import { DiagnosticsDialog } from "./DiagnosticsDialog";
import { SettingsDialog } from "./SettingsDialog";
import { ShortcutsDialog } from "./ShortcutsDialog";
import "./dialogs.css";

/** Whichever dialog is open; the delete confirmation can stack on top of the viewer. */
export function DialogHost() {
  const dialog = useApp((s) => s.dialog);
  // The settings form starts from the stored settings: start it again once they've loaded.
  const settingsLoaded = useApp((s) => s.settingsLoaded);
  return (
    <>
      {dialog === "settings" ? <SettingsDialog key={settingsLoaded ? "loaded" : "defaults"} /> : null}
      {dialog === "diagnostics" ? <DiagnosticsDialog /> : null}
      {dialog === "shortcuts" ? <ShortcutsDialog /> : null}
      <ConfirmDeleteDialog />
    </>
  );
}
