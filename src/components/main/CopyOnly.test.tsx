import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { appStore } from "../../store";
import { COPY_ONLY_DISMISSED_KEY } from "../../store/logic/copyOnly";
import { cameraDetails } from "../../test/fixtures";
import { COPY_ONLY_BODY, COPY_ONLY_TIP, COPY_ONLY_TITLE } from "../common/copyOnly";
import { TitleBar } from "./TitleBar";

const initial = appStore.getState();
const camera = cameraDetails();
const copyOnlyCamera = { ...camera, capabilities: { ...camera.capabilities, canDelete: false, supportedOperations: [] } };

function setup(overrides: Partial<ReturnType<typeof appStore.getState>> = {}) {
  appStore.setState({ camera: copyOnlyCamera, ...overrides });
  return render(<TitleBar />);
}

const badge = () => screen.getByTestId("copy-only-badge");
const note = () => screen.queryByTestId("copy-only-note");

beforeEach(() => {
  window.localStorage.clear();
  appStore.setState(initial, true);
});
afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
  window.localStorage.clear();
});

describe("the Copy only badge", () => {
  it("only shows for a camera that can't delete over USB", () => {
    setup({ camera });
    expect(screen.queryByTestId("copy-only-badge")).toBeNull();
    cleanup();
    setup();
    expect(badge().textContent).toBe("Copy only");
    // Next to the camera's name, before the firmware and battery.
    expect(screen.getByTestId("camera-name").nextElementSibling?.contains(badge())).toBe(true);
  });

  it("explains itself in its tooltip while the note is closed", () => {
    setup();
    expect(note()).toBeNull();
    expect(badge().getAttribute("title")).toBe(COPY_ONLY_TIP);
    expect(badge().getAttribute("aria-expanded")).toBe("false");
    expect(COPY_ONLY_TIP).toBe(`${COPY_ONLY_TITLE}. ${COPY_ONLY_BODY}`);
  });

  it("shows the note, calmly, with Got it, and remembers the camera once it's dismissed", () => {
    setup({ copyOnlyNote: true });
    const shown = note()!;
    expect(shown.getAttribute("role")).toBe("status");
    expect(shown.textContent).toContain("This camera only allows copying");
    expect(shown.textContent).toContain(
      "It doesn't let computers delete or move photos over USB. Copy what you want to keep, then delete or format in the camera itself.",
    );
    expect(badge().getAttribute("aria-expanded")).toBe("true");
    expect(badge().getAttribute("aria-controls")).toBe(shown.id);
    expect(badge().hasAttribute("title")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Got it" }));
    expect(note()).toBeNull();
    expect(appStore.getState().copyOnlyNote).toBe(false);
    expect(JSON.parse(window.localStorage.getItem(COPY_ONLY_DISMISSED_KEY)!)).toEqual(["sn:123"]);
  });

  it("opens and closes the note when clicked, so it stays at hand", () => {
    setup();
    fireEvent.click(badge());
    expect(note()).not.toBeNull();
    fireEvent.click(badge());
    expect(note()).toBeNull();
  });

  it("closes the note with Esc, handing the focus back to the badge and keeping the key from the grid", () => {
    setup({ copyOnlyNote: true });
    const gotIt = screen.getByRole("button", { name: "Got it" });
    gotIt.focus();
    let reachedWindow = false;
    const onWindowKey = () => {
      reachedWindow = true;
    };
    window.addEventListener("keydown", onWindowKey);
    try {
      act(() => {
        fireEvent.keyDown(gotIt, { key: "Escape" });
      });
    } finally {
      window.removeEventListener("keydown", onWindowKey);
    }
    expect(note()).toBeNull();
    expect(document.activeElement).toBe(badge());
    expect(reachedWindow).toBe(false);
  });
});
