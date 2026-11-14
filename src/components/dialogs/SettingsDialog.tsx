import { FolderOpen } from "lucide-react";
import { useId, useState, type ReactNode } from "react";

import { api } from "../../lib/api";
import { asApiError } from "../../lib/errors";
import { FOLDER_LAYOUT_LABELS, exampleDestination, shortenPath } from "../../lib/paths";
import { isLinux, isMac } from "../../lib/platform";
import { CROP_QUALITY_MAX, CROP_QUALITY_MIN, DEFAULT_SETTINGS, MIN_CACHE_LIMIT_MB } from "../../lib/settings";
import type { ConflictPolicy, FolderLayout, Settings, Theme } from "../../lib/types";
import { actions, useApp } from "../../store";
import { Dialog } from "../common/Dialog";
import { Segmented, Select } from "../common/controls";
import { AboutSection } from "./AboutSection";

const LAYOUTS: FolderLayout[] = ["byDate", "byYearThenDate", "cameraFolders", "flat"];

const CONFLICTS: { value: ConflictPolicy; label: string; explain: string }[] = [
  {
    value: "skipIdentical",
    label: "Skip it if it's the same file",
    explain:
      "A file OpenPTP imported before (same name, size and time taken) is left alone, and so is one with the same name and the same contents. A different file with the same name is kept alongside, with a number added. Move checks the copy matches before deleting from the camera.",
  },
  {
    value: "rename",
    label: "Keep both",
    explain: "Always save a new copy with a number added, such as IMG_1234-1.JPG.",
  },
  {
    value: "overwrite",
    label: "Replace it",
    explain: "The file from the camera replaces the one in the folder, but never one that a running transfer saved.",
  },
];

const THEMES: { value: Theme; label: string }[] = [
  { value: "system", label: "Match system" },
  { value: "dark", label: "Dark" },
  { value: "light", label: "Light" },
];

/** 1 TB: a sane ceiling, and far inside the numbers JSON carries exactly. */
export const MAX_CACHE_LIMIT_MB = 1_048_576;

function todayKey(): string {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** Problems that would make the backend clamp or reject a value. */
export function settingsProblems(s: Settings): Partial<Record<keyof Settings, string>> {
  const p: Partial<Record<keyof Settings, string>> = {};
  if (!s.destinationDir.trim()) p.destinationDir = "Choose a folder.";
  if (!Number.isInteger(s.cropQuality) || s.cropQuality < CROP_QUALITY_MIN || s.cropQuality > CROP_QUALITY_MAX) p.cropQuality = "Use a quality from 1 to 100.";
  if (!s.cropSuffix.trim()) p.cropSuffix = "The suffix can't be empty.";
  else if (/[/\\]/.test(s.cropSuffix)) p.cropSuffix = "The suffix can't contain slashes.";
  if (!Number.isFinite(s.cacheLimitMb) || s.cacheLimitMb < MIN_CACHE_LIMIT_MB) p.cacheLimitMb = "Keep at least 256 MB.";
  else if (!Number.isInteger(s.cacheLimitMb)) p.cacheLimitMb = "Use a whole number of MB.";
  else if (s.cacheLimitMb > MAX_CACHE_LIMIT_MB) p.cacheLimitMb = "Use at most 1,048,576 MB (1 TB).";
  return p;
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="settings-section">
      <h3 className="settings-section-title">{title}</h3>
      {children}
    </section>
  );
}

function Row({ label, htmlFor, hint, error, children }: { label: string; htmlFor?: string; hint?: ReactNode; error?: string; children: ReactNode }) {
  return (
    <div className="settings-row">
      <label className="settings-label" htmlFor={htmlFor}>
        {label}
      </label>
      <div className="settings-control">
        {children}
        {error ? (
          <p className="settings-error" role="alert">
            {error}
          </p>
        ) : hint ? (
          <p className="settings-hint">{hint}</p>
        ) : null}
      </div>
    </div>
  );
}

export function SettingsDialog() {
  const stored = useApp((s) => s.settings);
  const [draft, setDraft] = useState<Settings>(stored);
  const [saving, setSaving] = useState(false);
  const ids = { layout: useId(), quality: useId(), suffix: useId(), cache: useId(), dest: useId() };
  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => setDraft((d) => ({ ...d, [key]: value }));
  const problems = settingsProblems(draft);
  const invalid = Object.keys(problems).length > 0;

  const pick = async () => {
    try {
      const picked = await api.pickFolder(draft.destinationDir || undefined);
      if (picked) set("destinationDir", picked);
    } catch (err) {
      const e = asApiError(err);
      actions.toast({ tone: "error", message: "Couldn't open the folder picker.", description: e.detail ?? e.message });
    }
  };

  const save = async () => {
    if (invalid || saving) return;
    setSaving(true);
    const ok = await actions.saveSettings({ ...draft, cropSuffix: draft.cropSuffix.trim() });
    setSaving(false);
    if (ok) actions.closeDialog();
  };

  const releaseLabel = isMac
    ? "Release the camera from Image Capture automatically"
    : isLinux
      ? "Release the camera from the file manager automatically"
      : "Release the camera from other apps automatically";
  const releaseHint = isMac
    ? "When macOS's Image Capture service (ptpcamerad) holds the camera, OpenPTP stops it without asking. macOS starts it again later."
    : "When the desktop has the camera mounted (gvfs or KIO), OpenPTP unmounts it without asking.";

  return (
    <Dialog
      title="Settings"
      wide
      onClose={actions.closeDialog}
      testId="settings-dialog"
      footer={
        <>
          <button type="button" className="link-btn" onClick={() => actions.openDialog("diagnostics")}>
            Diagnostics…
          </button>
          <span className="spacer" />
          <button type="button" className="btn" onClick={actions.closeDialog}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={invalid || saving} onClick={() => void save()}>
            {saving ? "Saving…" : "Save"}
          </button>
        </>
      }
    >
      <form
        className="settings-form"
        // settingsProblems checks every field, so Enter saves any value it accepts (such as a
        // cache limit that isn't a multiple of the number field's step).
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <Section title="Saving photos">
          <Row label="Destination folder" htmlFor={ids.dest} error={problems.destinationDir}>
            <div className="settings-inline">
              <span id={ids.dest} className="settings-path selectable" title={draft.destinationDir} data-testid="settings-destination">
                {draft.destinationDir ? shortenPath(draft.destinationDir) : "No folder chosen"}
              </span>
              <button type="button" className="btn" onClick={() => void pick()}>
                <FolderOpen size={14} aria-hidden />
                Choose…
              </button>
            </div>
          </Row>
          <Row
            label="Folder layout"
            htmlFor={ids.layout}
            hint={
              <>
                For example <span className="mono selectable">{exampleDestination(draft.destinationDir || "~", draft.folderLayout, todayKey())}</span>
              </>
            }
          >
            <Select
              id={ids.layout}
              value={draft.folderLayout}
              options={LAYOUTS.map((l) => ({ value: l, label: FOLDER_LAYOUT_LABELS[l] }))}
              onChange={(v) => set("folderLayout", v)}
            />
          </Row>
          <Row label="When a file is already there">
            <div className="settings-radios" role="radiogroup" aria-label="When a file is already there">
              {CONFLICTS.map((c) => (
                <label key={c.value} className="check-row">
                  <input type="radio" name="conflict" checked={draft.conflictPolicy === c.value} onChange={() => set("conflictPolicy", c.value)} />
                  <span>
                    <span className="settings-option">{c.label}</span>
                    <span className="settings-hint">{c.explain}</span>
                  </span>
                </label>
              ))}
            </div>
          </Row>
        </Section>

        <Section title="Browsing">
          <label className="check-row settings-check">
            <input type="checkbox" checked={draft.pairRawJpeg} onChange={(e) => set("pairRawJpeg", e.target.checked)} />
            <span>
              <span className="settings-option">Show RAW + JPEG pairs as one photo</span>
              <span className="settings-hint">Copy, Move and Delete always act on both files of a pair.</span>
            </span>
          </label>
          <label className="check-row settings-check">
            <input type="checkbox" checked={draft.showHiddenStorages} onChange={(e) => set("showHiddenStorages", e.target.checked)} />
            <span>
              <span className="settings-option">Show storages that don't hold photos</span>
              <span className="settings-hint">Such as the read-only store of licence texts some cameras have.</span>
            </span>
          </label>
          <Row label="Theme">
            <Segmented label="Theme" options={THEMES} value={draft.theme} onChange={(v) => set("theme", v)} />
          </Row>
        </Section>

        <Section title="Deleting">
          <label className="check-row settings-check">
            <input type="checkbox" checked={draft.confirmDelete} onChange={(e) => set("confirmDelete", e.target.checked)} />
            <span>
              <span className="settings-option">Ask before deleting from the camera</span>
              <span className="settings-hint">Deleted photos can't be recovered.</span>
            </span>
          </label>
        </Section>

        <Section title="Cropping">
          <Row label="JPEG quality" htmlFor={ids.quality} error={problems.cropQuality} hint="Higher keeps more detail in bigger files. 90 to 95 suits most photos.">
            <div className="settings-inline">
              <input
                type="range"
                min={CROP_QUALITY_MIN}
                max={CROP_QUALITY_MAX}
                value={Number.isFinite(draft.cropQuality) ? draft.cropQuality : DEFAULT_SETTINGS.cropQuality}
                aria-label="JPEG quality"
                onChange={(e) => set("cropQuality", Number(e.target.value))}
              />
              <input
                id={ids.quality}
                className="field-input settings-number"
                type="number"
                min={CROP_QUALITY_MIN}
                max={CROP_QUALITY_MAX}
                value={Number.isFinite(draft.cropQuality) ? draft.cropQuality : ""}
                onChange={(e) => set("cropQuality", e.target.value === "" ? Number.NaN : Number(e.target.value))}
              />
            </div>
          </Row>
          <Row
            label="File name suffix"
            htmlFor={ids.suffix}
            error={problems.cropSuffix}
            hint={
              <>
                Crops are saved as <span className="mono">IMG_1234{draft.cropSuffix.trim() || DEFAULT_SETTINGS.cropSuffix}.jpg</span>
              </>
            }
          >
            <input
              id={ids.suffix}
              className="field-input settings-text"
              type="text"
              value={draft.cropSuffix}
              spellCheck={false}
              onChange={(e) => set("cropSuffix", e.target.value)}
            />
          </Row>
        </Section>

        <Section title="Camera connection">
          <label className="check-row settings-check">
            <input
              type="checkbox"
              checked={draft.autoReleaseSystemHold}
              onChange={(e) => set("autoReleaseSystemHold", e.target.checked)}
            />
            <span>
              <span className="settings-option">{releaseLabel}</span>
              <span className="settings-hint">{releaseHint}</span>
            </span>
          </label>
        </Section>

        <Section title="Cache">
          <Row
            label="Keep up to"
            htmlFor={ids.cache}
            error={problems.cacheLimitMb}
            hint="Originals downloaded for previews and for opening in other apps are kept up to this size, so they open instantly next time."
          >
            <div className="settings-inline">
              <input
                id={ids.cache}
                className="field-input settings-number"
                type="number"
                min={MIN_CACHE_LIMIT_MB}
                max={MAX_CACHE_LIMIT_MB}
                step={256}
                value={Number.isFinite(draft.cacheLimitMb) ? draft.cacheLimitMb : ""}
                onChange={(e) => set("cacheLimitMb", e.target.value === "" ? Number.NaN : Number(e.target.value))}
              />
              <span className="settings-unit">MB</span>
            </div>
          </Row>
        </Section>

        <AboutSection />
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}
