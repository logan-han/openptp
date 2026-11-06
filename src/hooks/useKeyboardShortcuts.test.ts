import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { appStore } from "../store";
import { cameraDetails, shot } from "../test/fixtures";
import { handleShortcut, isTypingTarget } from "./useKeyboardShortcuts";

function el(html: string): HTMLElement {
  const host = document.createElement("div");
  host.innerHTML = html;
  return host.firstElementChild as HTMLElement;
}

describe("isTypingTarget", () => {
  it("treats text fields, selects, sliders and editable content as typing", () => {
    expect(isTypingTarget(el('<input type="text">'))).toBe(true);
    expect(isTypingTarget(el('<input type="number">'))).toBe(true);
    expect(isTypingTarget(el('<input type="range">'))).toBe(true);
    expect(isTypingTarget(el("<textarea></textarea>"))).toBe(true);
    expect(isTypingTarget(el("<select></select>"))).toBe(true);
    const editable = el("<div></div>");
    Object.defineProperty(editable, "isContentEditable", { value: true });
    expect(isTypingTarget(editable)).toBe(true);
  });

  it("lets shortcuts through from tiles, buttons and checkboxes", () => {
    expect(isTypingTarget(el('<div role="gridcell" tabindex="0"></div>'))).toBe(false);
    expect(isTypingTarget(el("<button>Copy</button>"))).toBe(false);
    expect(isTypingTarget(el('<input type="checkbox">'))).toBe(false);
    expect(isTypingTarget(null)).toBe(false);
  });
});

describe("the grid's keys on a camera that only allows copying", () => {
  const initial = appStore.getState();
  const a = shot("IMG_0001", "jpeg", "2026-11-04T10:00:00");
  const b = shot("IMG_0002", "jpeg", "2026-11-04T09:00:00");

  function setup(copyOnlyNote: boolean) {
    const camera = cameraDetails();
    appStore.setState({
      camera: { ...camera, capabilities: { ...camera.capabilities, canDelete: false } },
      catalog: { ...initial.catalog, status: "ready", items: [a, b], fileCount: 2, loadedOnce: true },
      selection: { selected: new Set([a.id]), anchorId: a.id, focusId: a.id },
      copyOnlyNote,
    });
  }

  function press(key: string): KeyboardEvent {
    const e = new KeyboardEvent("keydown", { key, cancelable: true });
    handleShortcut(e);
    return e;
  }

  beforeEach(() => {
    window.localStorage.clear();
    appStore.setState(initial, true);
  });
  afterEach(() => {
    appStore.setState(initial, true);
    window.localStorage.clear();
  });

  it("closes the copy-only note with Esc before clearing the selection", () => {
    setup(true);
    expect(press("Escape").defaultPrevented).toBe(true);
    expect(appStore.getState().copyOnlyNote).toBe(false);
    expect(appStore.getState().selection.selected.size).toBe(1);
    press("Escape");
    expect(appStore.getState().selection.selected.size).toBe(0);
  });

  it("brings the note back with Delete or Backspace, and asks nothing", () => {
    setup(false);
    for (const key of ["Delete", "Backspace"]) {
      appStore.setState({ copyOnlyNote: false });
      expect(press(key).defaultPrevented).toBe(true);
      expect(appStore.getState().copyOnlyNote).toBe(true);
      expect(appStore.getState().pendingDelete).toBeNull();
      expect(appStore.getState().deleting).toBe(false);
    }
    expect(appStore.getState().toasts).toEqual([]);
  });
});
