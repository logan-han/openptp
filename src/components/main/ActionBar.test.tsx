import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { appStore } from "../../store";
import { DEFAULT_SETTINGS } from "../../store/appStore";
import { applyMark, itemMarkKeys, markScope } from "../../store/logic/marks";
import { cameraDetails, shot } from "../../test/fixtures";
import { ActionBar, NO_DELETE_REASON } from "./ActionBar";

const initial = appStore.getState();
const pair = shot("IMG_0001", "pair", "2026-11-04T10:00:00");
const jpeg = shot("IMG_0002", "jpeg", "2026-11-04T09:00:00");

function setup(overrides: Partial<ReturnType<typeof appStore.getState>> = {}) {
  appStore.setState({
    camera: cameraDetails(),
    settings: { ...DEFAULT_SETTINGS, destinationDir: "/Users/sam/Pictures/OpenPTP" },
    catalog: { ...initial.catalog, status: "ready", items: [pair, jpeg], fileCount: 3, loadedOnce: true },
    ...overrides,
  });
  return render(<ActionBar />);
}

beforeEach(() => appStore.setState(initial, true));
afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
});

describe("ActionBar", () => {
  it("summarises the selection, mentioning files when pairs are involved", () => {
    setup({ selection: { selected: new Set([pair.id, jpeg.id]), anchorId: pair.id, focusId: pair.id } });
    expect(screen.getByTestId("selection-summary").textContent).toBe("2 photos selected · 3 files · 60 MB");
    for (const name of ["Copy", "Move", "Delete", "Clear"]) expect(screen.getByRole("button", { name: new RegExp(`^${name}`) })).toBeTruthy();
    expect(screen.getByTestId("destination-chip").textContent).toBe("~/Pictures/OpenPTPBy date");
  });

  it("leaves out the file count when every item is a single file", () => {
    setup({ selection: { selected: new Set([jpeg.id]), anchorId: jpeg.id, focusId: jpeg.id } });
    expect(screen.getByTestId("selection-summary").textContent).toBe("1 photo selected · 10 MB");
  });

  it("disables Move and Delete with the reason when the camera can't delete", () => {
    const cam = cameraDetails();
    setup({
      camera: { ...cam, capabilities: { ...cam.capabilities, canDelete: false } },
      selection: { selected: new Set([jpeg.id]), anchorId: jpeg.id, focusId: jpeg.id },
    });
    for (const id of ["move-button", "delete-button"]) {
      const b = screen.getByTestId(id);
      expect(b.getAttribute("aria-disabled")).toBe("true");
      expect(b.getAttribute("title")).toBe(NO_DELETE_REASON);
    }
  });

  it("offers quick actions for marks, else a hint", () => {
    const scope = markScope(cameraDetails().summary);
    setup({ marks: applyMark(applyMark({}, itemMarkKeys(scope, pair), "reject"), itemMarkKeys(scope, jpeg), "pick") });
    expect(screen.getByRole("button", { name: "Delete 1 rejected" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Move 1 picked" })).toBeTruthy();
    cleanup();
    setup({ marks: {} });
    expect(screen.getByTestId("actionbar-hint").textContent).toBe("Select photos, or press Space to preview");
  });

  it("never offers to delete a photo that reuses the name of a rejected one", () => {
    // Rejected on a card that was later formatted in the camera, with numbering reset.
    const scope = markScope(cameraDetails().summary);
    const rejected = shot("IMG_0005", "pair", "2026-01-01T10:00:00");
    const marks = applyMark({}, itemMarkKeys(scope, rejected), "reject");
    const reshot = shot("IMG_0005", "pair", "2026-11-04T09:00:00");
    const resized = shot("IMG_0006", "jpeg", "2026-01-01T10:00:00", { size: 10_000_001 });
    const marksWithSize = applyMark(marks, itemMarkKeys(scope, shot("IMG_0006", "jpeg", "2026-01-01T10:00:00")), "reject");
    setup({
      marks: marksWithSize,
      catalog: { ...initial.catalog, status: "ready", items: [reshot, resized], fileCount: 3, loadedOnce: true },
    });
    expect(screen.queryByRole("button", { name: /rejected$/ })).toBeNull();
    expect(screen.getByTestId("actionbar-hint")).toBeTruthy();
  });

  it("shows a pair as rejected only when both of its files are", () => {
    const scope = markScope(cameraDetails().summary);
    // Pairing was off and only the JPEG was rejected: the RAW beside it must not go with it.
    setup({ marks: applyMark({}, [itemMarkKeys(scope, pair)[0]], "reject") });
    expect(screen.queryByRole("button", { name: /rejected$/ })).toBeNull();
  });

  it("drops the hint when there is nothing to select", () => {
    setup({ catalog: { ...initial.catalog, status: "ready", items: [], fileCount: 0, loadedOnce: true } });
    expect(screen.queryByTestId("actionbar-hint")).toBeNull();
    expect(screen.getByTestId("destination-chip")).toBeTruthy();
  });
});
