import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { appStore } from "../../store";
import { DEFAULT_SETTINGS } from "../../store/appStore";
import { cameraDetails, shot } from "../../test/fixtures";
import { ActionBar } from "./ActionBar";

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

  it("offers Copy alone on a camera that only allows copying", () => {
    const cam = cameraDetails();
    setup({
      camera: { ...cam, capabilities: { ...cam.capabilities, canDelete: false } },
      selection: { selected: new Set([jpeg.id]), anchorId: jpeg.id, focusId: jpeg.id },
    });
    expect(screen.queryByTestId("move-button")).toBeNull();
    expect(screen.queryByTestId("delete-button")).toBeNull();
    const copy = screen.getByRole("button", { name: /^Copy/ });
    expect(copy.className).toContain("btn-primary");
    expect(copy.getAttribute("aria-disabled")).toBe("false");
    expect(screen.getByRole("button", { name: /^Clear/ })).toBeTruthy();
    // Nothing on the bar says the camera can't do something: the title bar explains it once.
    expect(screen.getByTestId("actionbar").textContent).not.toMatch(/can't|delete/i);
  });

  it("offers nothing but a hint when nothing is selected", () => {
    setup();
    expect(screen.getByTestId("actionbar-hint").textContent).toBe("Select photos, or press Space to preview");
    expect(screen.queryByRole("button", { name: /^(Copy|Move|Delete)/ })).toBeNull();
  });

  it("acts on photos while the rest of the camera is still being read", () => {
    setup({
      selection: { selected: new Set([pair.id, jpeg.id]), anchorId: pair.id, focusId: pair.id },
      catalog: { ...initial.catalog, status: "loading", items: [pair, jpeg], fileCount: 3 },
    });
    for (const name of ["Copy", "Move", "Delete"]) {
      expect(screen.getByRole("button", { name: new RegExp(`^${name}`) }).getAttribute("aria-disabled"), name).toBe("false");
    }
  });

  it("drops the hint when there is nothing to select", () => {
    setup({ catalog: { ...initial.catalog, status: "ready", items: [], fileCount: 0, loadedOnce: true } });
    expect(screen.queryByTestId("actionbar-hint")).toBeNull();
    expect(screen.getByTestId("destination-chip")).toBeTruthy();
  });
});
