import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { api } from "../../lib/api";
import { revealLabel } from "../../lib/platform";
import type { ItemMetadata, PhotoItem } from "../../lib/types";
import { clearMetadataCache } from "./hooks";
import { INFO_PANEL_KEY, PreviewModal } from "./PreviewModal";
import type { PreviewModalProps } from "./types";
import {
  SETTINGS,
  fakeLayout,
  makeItem,
  makeMetadata,
  makePairItem,
  makeRawOnlyItem,
  makeVideoItem,
  setNaturalSize,
} from "./testFixtures";

vi.mock("../../lib/api", async () => {
  const { createApiMock } = await import("./testFixtures");
  return { api: createApiMock() };
});

const mockApi = vi.mocked(api);

function threeItems(): PhotoItem[] {
  return [makeItem(1), makePairItem(2), makeItem(3)];
}

function renderViewer(overrides: Partial<PreviewModalProps> = {}) {
  const props: PreviewModalProps = {
    items: threeItems(),
    index: 1,
    session: 7,
    canDelete: true,
    copied: new Set(),
    selected: new Set(),
    settings: SETTINGS,
    onNavigate: vi.fn(),
    onClose: vi.fn(),
    onToggleSelect: vi.fn(),
    onCopy: vi.fn(),
    onMove: vi.fn(),
    onDelete: vi.fn(),
    onCropSaved: vi.fn(),
    ...overrides,
  };
  const utils = render(<PreviewModal {...props} />);
  return { ...utils, props };
}

/** Keys go to whatever has focus, as in the app. */
function press(key: string, init: Partial<KeyboardEventInit> = {}) {
  const target = document.activeElement && document.activeElement !== document.body ? document.activeElement : screen.getByRole("dialog");
  fireEvent.keyDown(target, { key, ...init });
}

/** Runs `body` in a 1000 x 700 stage on a screen with `pixelRatio` pixels to a CSS pixel. */
async function inStage(body: () => void | Promise<void>, pixelRatio = 1, stage = { width: 1000, height: 700 }) {
  const restore = fakeLayout({ ".pv-stage": stage });
  const before = window.devicePixelRatio;
  Object.defineProperty(window, "devicePixelRatio", { value: pixelRatio, configurable: true });
  try {
    await body();
  } finally {
    Object.defineProperty(window, "devicePixelRatio", { value: before, configurable: true });
    restore();
  }
}

function fullImg(): HTMLImageElement | null {
  return screen.queryByTestId<HTMLImageElement>("viewer-full");
}

function loadFull(width: number, height: number) {
  const img = fullImg();
  if (!img) throw new Error("the full size wasn't asked for");
  setNaturalSize(img, width, height);
  fireEvent.load(img);
}

const canvasOf = (container: HTMLElement) => container.querySelector<HTMLElement>(".pv-canvas")!;

function previewImg(container: HTMLElement): HTMLImageElement | null {
  return container.querySelector<HTMLImageElement>("img.pv-preview");
}

function loadPreview(container: HTMLElement, width = 3200, height = 2133) {
  const img = previewImg(container);
  if (!img) throw new Error("no preview image");
  setNaturalSize(img, width, height);
  fireEvent.load(img);
}

beforeEach(() => {
  window.localStorage.clear();
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.useRealTimers();
  clearMetadataCache();
});

describe("PreviewModal", () => {
  it("says when every file of the shot has been copied to the computer", () => {
    const items = threeItems();
    const [jpeg, raw] = items[1].files.map((f) => f.handle);
    const { rerender, props } = renderViewer({ items, copied: new Set([jpeg]) });
    expect(screen.queryByTestId("viewer-copied")).toBeNull();
    rerender(<PreviewModal {...props} copied={new Set([jpeg, raw])} />);
    expect(screen.getByTestId("viewer-copied").textContent).toBe("Copied");
  });

  it("shows the photo's name, position and capture time, and takes focus", () => {
    const { container } = renderViewer();
    const dialog = screen.getByRole("dialog");
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(document.activeElement).toBe(dialog);
    const header = container.querySelector("header")!;
    expect(header.getAttribute("data-tauri-drag-region")).toBe("deep");
    expect(within(header).getByText("IMG_1235")).toBeTruthy();
    expect(within(header).getByText("2 of 3")).toBeTruthy();
    expect(within(header).getByText(/4 Nov 2026, 3:42/)).toBeTruthy();
    expect(previewImg(container)?.getAttribute("src")).toBe("openptp://localhost/7/preview/104?v=12345678-IMG_1235.JPG");
    expect(container.querySelector("img.pv-thumb")?.getAttribute("src")).toBe("openptp://localhost/7/thumb/104?v=12345678-IMG_1235.JPG");
  });

  it("navigates with the arrow keys, Home and End", () => {
    const { props } = renderViewer();
    press("ArrowRight");
    expect(props.onNavigate).toHaveBeenLastCalledWith(2);
    press("ArrowLeft");
    expect(props.onNavigate).toHaveBeenLastCalledWith(0);
    press("End");
    expect(props.onNavigate).toHaveBeenLastCalledWith(2);
    press("Home");
    expect(props.onNavigate).toHaveBeenLastCalledWith(0);
    expect(props.onNavigate).toHaveBeenCalledTimes(4);
  });

  it("stops at either end", () => {
    const first = renderViewer({ index: 0 });
    press("ArrowLeft");
    press("Home");
    expect(first.props.onNavigate).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Previous photo" })).toBeNull();
    cleanup();
    const last = renderViewer({ index: 2 });
    press("ArrowRight");
    press("End");
    expect(last.props.onNavigate).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Next photo" })).toBeNull();
  });

  it("navigates with the chevrons and the filmstrip", () => {
    const { props } = renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Next photo" }));
    expect(props.onNavigate).toHaveBeenLastCalledWith(2);
    fireEvent.click(screen.getByRole("button", { name: "Previous photo" }));
    expect(props.onNavigate).toHaveBeenLastCalledWith(0);
    const strip = screen.getByRole("navigation", { name: "Filmstrip" });
    fireEvent.click(within(strip).getByRole("button", { name: "IMG_1236, 3 of 3" }));
    expect(props.onNavigate).toHaveBeenLastCalledWith(2);
    expect(within(strip).getByRole("button", { name: "IMG_1235, 2 of 3" }).getAttribute("aria-current")).toBe("true");
  });

  it("ignores shortcuts with modifier keys", () => {
    const { props } = renderViewer();
    press("ArrowRight", { metaKey: true });
    press("c", { ctrlKey: true });
    press("s", { metaKey: true });
    expect(props.onNavigate).not.toHaveBeenCalled();
    expect(props.onToggleSelect).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
  });

  it("selects and deselects the photo shown with S", () => {
    const { props } = renderViewer();
    const id = props.items[1].id;
    press("s");
    expect(props.onToggleSelect).toHaveBeenLastCalledWith(id);
    press("S");
    expect(props.onToggleSelect).toHaveBeenCalledTimes(2);
  });

  it("shows whether the photo is selected, and toggles it from the toolbar", () => {
    const items = threeItems();
    const { props, rerender } = renderViewer({ items });
    const select = screen.getByRole("button", { name: "Select" });
    expect(select.getAttribute("aria-pressed")).toBe("false");
    expect(select.getAttribute("aria-keyshortcuts")).toBe("S");
    expect(screen.queryByTestId("viewer-selected-badge")).toBeNull();
    expect(screen.queryByTestId("viewer-selected-count")).toBeNull();
    fireEvent.click(select);
    expect(props.onToggleSelect).toHaveBeenLastCalledWith(items[1].id);

    rerender(<PreviewModal {...props} selected={new Set([items[1].id, items[2].id])} />);
    expect(screen.getByRole("button", { name: "Select" }).getAttribute("aria-pressed")).toBe("true");
    const stage = document.querySelector(".pv-stage-area") as HTMLElement;
    expect(within(stage).getByTestId("viewer-selected-badge").textContent).toBe("Selected");
    expect(screen.getByTestId("viewer-selected-count").textContent).toBe("2 selected");
    // The filmstrip ticks the selected ones too.
    const strip = screen.getByRole("navigation", { name: "Filmstrip" });
    expect(within(strip).getByRole("button", { name: "IMG_1236, 3 of 3, selected" })).toBeTruthy();
    expect(within(strip).getByRole("button", { name: "IMG_1234, 1 of 3" })).toBeTruthy();

    // On a photo that isn't selected, the count stays and the badge goes.
    rerender(<PreviewModal {...props} index={0} selected={new Set([items[1].id, items[2].id])} />);
    expect(screen.getByRole("button", { name: "Select" }).getAttribute("aria-pressed")).toBe("false");
    expect(screen.queryByTestId("viewer-selected-badge")).toBeNull();
    expect(screen.getByTestId("viewer-selected-count").textContent).toBe("2 selected");
  });

  it("closes with Escape and the close button", () => {
    const { props } = renderViewer();
    press("Escape");
    expect(props.onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(props.onClose).toHaveBeenCalledTimes(2);
  });

  it("closes with Space, but not on a held-down repeat or from a focused button", () => {
    const { props } = renderViewer();
    // Holding Space down to open the viewer sends repeats it must not act on.
    press(" ", { repeat: true });
    expect(props.onClose).not.toHaveBeenCalled();
    screen.getByRole("button", { name: "Info" }).focus();
    press(" ");
    expect(props.onClose).not.toHaveBeenCalled();
    screen.getByRole("dialog").focus();
    press(" ");
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("takes the keys back when the focus is outside it, on a toast or the transfer card", () => {
    const outside = document.createElement("button");
    outside.textContent = "Show in Finder";
    document.body.appendChild(outside);
    try {
      const { props } = renderViewer();
      outside.focus();
      fireEvent.keyDown(outside, { key: "ArrowRight" });
      expect(props.onNavigate).toHaveBeenCalledWith(2);
      expect(document.activeElement).toBe(screen.getByRole("dialog"));

      // Enter still presses the focused button out there.
      outside.focus();
      fireEvent.keyDown(outside, { key: "Enter" });
      expect(document.activeElement).toBe(outside);

      // In the crop editor, Escape cancels the crop rather than closing the viewer.
      press("c");
      expect(screen.getByRole("button", { name: "Save crop" })).toBeTruthy();
      outside.focus();
      fireEvent.keyDown(outside, { key: "Escape" });
      expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
      expect(props.onClose).not.toHaveBeenCalled();

      // A dialog above the viewer (the delete confirmation) keeps its keys, focused or not.
      const confirm = document.createElement("dialog");
      confirm.setAttribute("open", "");
      document.body.appendChild(confirm);
      outside.blur();
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(props.onClose).not.toHaveBeenCalled();
      confirm.remove();

      // With nothing focused at all, Escape closes the viewer.
      outside.focus();
      outside.blur();
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(props.onClose).toHaveBeenCalledTimes(1);
    } finally {
      outside.remove();
    }
  });

  it("gives the keys back to the viewer after every toolbar button", () => {
    renderViewer();
    const dialog = screen.getByRole("dialog");
    for (const name of ["Info", "Select", "Copy to computer", "Move to computer", "Delete from camera"]) {
      const button = screen.getByRole("button", { name });
      // Focused as a click leaves it in Chromium and WebKitGTK, or as Tab leaves it.
      button.focus();
      fireEvent.click(button);
      expect(document.activeElement, name).toBe(dialog);
    }
  });

  it("doesn't let a click focus a toolbar button", () => {
    renderViewer();
    for (const name of ["Delete from camera", "Move to computer", "Info"]) {
      expect(fireEvent.mouseDown(screen.getByRole("button", { name })), name).toBe(false);
    }
  });

  it("never deletes or moves with Space, even from a focused button: Space closes the viewer", () => {
    const { props } = renderViewer();
    for (const name of ["Delete from camera", "Move to computer"]) {
      const button = screen.getByRole("button", { name });
      button.focus();
      // A button is pressed when Space is released, and only if its press went through.
      expect(fireEvent.keyDown(button, { key: " " }), name).toBe(false);
      expect(fireEvent.keyUp(button, { key: " " }), name).toBe(false);
    }
    expect(props.onDelete).not.toHaveBeenCalled();
    expect(props.onMove).not.toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalledTimes(2);
    // Enter still presses it.
    const del = screen.getByRole("button", { name: "Delete from camera" });
    expect(fireEvent.keyDown(del, { key: "Enter" })).toBe(true);
  });

  it("copies, moves and deletes the shown photo", () => {
    const { props } = renderViewer();
    const id = props.items[1].id;
    fireEvent.click(screen.getByRole("button", { name: "Copy to computer" }));
    expect(props.onCopy).toHaveBeenCalledWith([id]);
    fireEvent.click(screen.getByRole("button", { name: "Move to computer" }));
    expect(props.onMove).toHaveBeenCalledWith([id]);
    fireEvent.click(screen.getByRole("button", { name: "Delete from camera" }));
    expect(props.onDelete).toHaveBeenLastCalledWith([id]);
    press("Delete");
    press("Backspace");
    expect(props.onDelete).toHaveBeenCalledTimes(3);
  });

  it("offers Copy, Select and Crop but not Move or Delete on a camera that only allows copying", () => {
    const { props } = renderViewer({ canDelete: false });
    expect(screen.queryByRole("button", { name: "Move to computer" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete from camera" })).toBeNull();
    for (const name of ["Copy to computer", "Select", "Crop"]) expect(screen.getByRole("button", { name })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Copy to computer" }));
    expect(props.onCopy).toHaveBeenCalledWith([props.items[1].id]);
    expect(screen.queryByRole("status")).toBeNull();

    // Delete says where to delete instead, as information rather than an error.
    press("Delete");
    press("Backspace");
    expect(props.onDelete).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
    const notice = screen.getByRole("status");
    expect(notice.textContent).toBe("This camera only allows copying. Delete photos in the camera itself.");
    expect(notice.closest("[data-tone]")?.getAttribute("data-tone")).toBe("info");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("explains instead of deleting a protected photo", () => {
    const items = [makeItem(1, { protected: true })];
    const { props } = renderViewer({ items, index: 0 });
    expect((screen.getByRole("button", { name: "Delete from camera" }) as HTMLButtonElement).disabled).toBe(true);
    press("Delete");
    expect(props.onDelete).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain("protected on the camera");
    expect(screen.getByText("Protected")).toBeTruthy();
  });

  it("crossfades the preview over the thumbnail once it loads", () => {
    const { container } = renderViewer();
    const img = previewImg(container)!;
    expect(img.hasAttribute("data-loaded")).toBe(false);
    loadPreview(container);
    expect(img.getAttribute("data-loaded")).toBe("true");
    expect(container.querySelector("img.pv-thumb")?.getAttribute("data-hidden")).toBe("true");
  });

  it("shows a spinner only for slow loads", () => {
    vi.useFakeTimers();
    renderViewer();
    expect(screen.queryByRole("img", { name: "Loading preview" })).toBeNull();
    act(() => {
      vi.advanceTimersByTime(350);
    });
    expect(screen.getByRole("img", { name: "Loading preview" })).toBeTruthy();
  });

  it("offers a retry when the preview fails", async () => {
    const { container } = renderViewer();
    fireEvent.error(previewImg(container)!);
    expect(await screen.findByText("Couldn't load the preview.")).toBeTruthy();
    expect(mockApi.mediaProblem).toHaveBeenCalledWith(
      `openptp://localhost/7/preview/104?v=${encodeURIComponent("12345678-IMG_1235.JPG")}`,
    );
    expect(screen.getByText("The camera may be busy or unplugged. Try again in a moment.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(screen.queryByText("Couldn't load the preview.")).toBeNull();
    expect(previewImg(container)?.getAttribute("src")).toBe(
      `openptp://localhost/7/preview/104?v=${encodeURIComponent("12345678-IMG_1235.JPG~retry1")}`,
    );
  });

  it("says why the backend can't show a preview, with no retry that can't help", async () => {
    const tooLarge = "This picture is too large for OpenPTP to preview or crop. Copy it to the computer to open it in another app.";
    mockApi.mediaProblem.mockResolvedValueOnce({ status: 404, message: tooLarge });
    const { container } = renderViewer();
    fireEvent.error(previewImg(container)!);
    expect(await screen.findByText(tooLarge)).toBeTruthy();
    expect(screen.getByText("Couldn't load the preview.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(screen.queryByText(/camera may be busy/)).toBeNull();
  });

  it("offers a retry when the backend's reason is worth trying again for", async () => {
    mockApi.mediaProblem.mockResolvedValueOnce({ status: 500, message: "The camera didn't respond in time." });
    const { container } = renderViewer();
    fireEvent.error(previewImg(container)!);
    expect(await screen.findByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.getByText("The camera may be busy or unplugged. Try again in a moment.")).toBeTruthy();
  });

  it("offers a retry when the backend doesn't say why in time", () => {
    vi.useFakeTimers();
    mockApi.mediaProblem.mockReturnValueOnce(new Promise(() => {}));
    const { container } = renderViewer();
    fireEvent.error(previewImg(container)!);
    expect(screen.queryByText("Couldn't load the preview.")).toBeNull();
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });

  it("waits briefly before requesting the preview while flicking through photos", () => {
    vi.useFakeTimers();
    const { container, props, rerender } = renderViewer();
    rerender(<PreviewModal {...props} index={2} />);
    expect(previewImg(container)).toBeNull();
    expect(container.querySelector("img.pv-thumb")?.getAttribute("src")).toContain("/thumb/106");
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(previewImg(container)?.getAttribute("src")).toContain("/preview/106");
  });

  it("preloads the neighbours once the photo is showing", () => {
    const created: string[] = [];
    class FakeImage {
      decoding = "auto";
      complete = false;
      naturalWidth = 0;
      onerror: (() => void) | null = null;
      set src(value: string) {
        created.push(value);
      }
    }
    vi.stubGlobal("Image", FakeImage);
    try {
      const { container } = renderViewer();
      expect(created).toEqual([]);
      loadPreview(container);
      expect(created).toEqual([
        "openptp://localhost/7/preview/106?v=12345678-IMG_1236.JPG",
        "openptp://localhost/7/preview/102?v=12345678-IMG_1234.JPG",
      ]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("explains videos and opens them in the default app", async () => {
    const video = makeVideoItem(1);
    const { container } = renderViewer({ items: [video], index: 0 });
    expect(screen.getByText("Video preview isn't available.")).toBeTruthy();
    expect(screen.getByText("Open it in your default app.")).toBeTruthy();
    expect(previewImg(container)).toBeNull();
    expect((screen.getByRole("button", { name: "Crop" }) as HTMLButtonElement).disabled).toBe(true);

    const buttons = screen.getAllByRole("button", { name: "Open in default app" });
    expect(buttons).toHaveLength(2);
    fireEvent.click(buttons[1]);
    expect(mockApi.openOriginal).toHaveBeenCalledWith(video.primary, false);
    await waitFor(() => expect(screen.getAllByRole("button", { name: "Open in default app" })[1]).toBeTruthy());
  });

  it("shows a file that isn't a photo or video in the file manager instead, and says why", async () => {
    // Listed as a video by its PTP format code, but named to open in Terminal.
    const disguised = makeVideoItem(1, { filename: "NOTES.terminal" });
    renderViewer({ items: [disguised], index: 0 });
    expect(screen.queryByRole("button", { name: "Open in default app" })).toBeNull();
    expect(screen.getByText("Preview isn't available for this file.")).toBeTruthy();
    expect(screen.getByText(/^OpenPTP only opens photos and videos in other apps/).textContent).toContain(
      "open it from there if you trust it.",
    );
    const buttons = screen.getAllByRole("button", { name: revealLabel });
    expect(buttons).toHaveLength(2);
    fireEvent.click(buttons[1]);
    expect(mockApi.openOriginal).toHaveBeenCalledWith(disguised.primary, true);
    await waitFor(() => expect(screen.getAllByRole("button", { name: revealLabel })).toHaveLength(2));
    expect(screen.queryByText(/showed this file in/)).toBeNull();
  });

  it("says so when the backend shows a file instead of opening it", async () => {
    mockApi.openOriginal.mockResolvedValueOnce({ path: "/cache/IMG_1235.MOV", revealed: true });
    renderViewer({ items: [makeVideoItem(1)], index: 0 });
    fireEvent.click(screen.getAllByRole("button", { name: "Open in default app" })[0]);
    expect((await screen.findByText(/showed this file in .+ instead\.$/)).textContent).toContain("only opens photos and videos");
  });

  it("reports a file that fails to open", async () => {
    mockApi.openOriginal.mockRejectedValueOnce({ kind: "notFound", message: "The file is no longer on the camera.", detail: null });
    renderViewer({ items: [makeVideoItem(1)], index: 0 });
    fireEvent.click(screen.getAllByRole("button", { name: "Open in default app" })[0]);
    expect((await screen.findByRole("alert")).textContent).toContain("The file is no longer on the camera.");
  });

  it("offers the default app for RAW-only shots but still previews them", () => {
    const { container } = renderViewer({ items: [makeRawOnlyItem(1)], index: 0 });
    expect(screen.getByRole("button", { name: "Open in default app" })).toBeTruthy();
    expect(previewImg(container)).not.toBeNull();
    expect((screen.getByRole("button", { name: "Crop" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("toggles the info panel with I and remembers it", async () => {
    const items = threeItems();
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(items[1]));
    renderViewer({ items });
    expect(screen.queryByRole("complementary", { name: "Photo details" })).toBeNull();
    press("i");
    const panel = screen.getByRole("complementary", { name: "Photo details" });
    expect(window.localStorage.getItem(INFO_PANEL_KEY)).toBe("1");
    expect(await within(panel).findByText("f/2.8")).toBeTruthy();
    expect(within(panel).getByText("1/250 s")).toBeTruthy();
    expect(within(panel).getByText("ISO 200")).toBeTruthy();
    expect(within(panel).getByText("+0.7 EV")).toBeTruthy();
    expect(within(panel).getByText("Example Camera X1")).toBeTruthy();
    expect(within(panel).getByText("Example Zoom 16-60mm F2.8")).toBeTruthy();
    expect(within(panel).getByText("18.7 mm")).toBeTruthy();
    expect(within(panel).getByText("28 mm equivalent")).toBeTruthy();
    expect(within(panel).getByText("6,000 x 4,000 px")).toBeTruthy();
    expect(within(panel).getByText("DCIM/102MEDIA")).toBeTruthy();
    expect(within(panel).getByText("IMG_1235.JPG")).toBeTruthy();
    expect(within(panel).getByText("IMG_1235.DNG")).toBeTruthy();
    expect(within(panel).getByText("31.2 MB")).toBeTruthy();
    expect(mockApi.itemMetadata).toHaveBeenCalledWith(104);

    press("I");
    expect(screen.queryByRole("complementary", { name: "Photo details" })).toBeNull();
    expect(window.localStorage.getItem(INFO_PANEL_KEY)).toBe("0");
  });

  it("opens the info panel straight away when it was left open", () => {
    window.localStorage.setItem(INFO_PANEL_KEY, "1");
    renderViewer();
    expect(screen.getByRole("complementary", { name: "Photo details" })).toBeTruthy();
    expect(screen.getByText(/Reading details from the camera/)).toBeTruthy();
  });

  it("asks for the details again once the preview has loaded, when the first answer had none", async () => {
    window.localStorage.setItem(INFO_PANEL_KEY, "1");
    const items = threeItems();
    // A camera without partial reads: nothing is known until the preview brings the original.
    const fileOnly: ItemMetadata = { file: items[1].files[0], exif: null, cropSourceWidth: null, cropSourceHeight: null };
    mockApi.itemMetadata.mockResolvedValueOnce(fileOnly).mockResolvedValue(makeMetadata(items[1]));
    const { container } = renderViewer({ items });
    await waitFor(() => expect(mockApi.itemMetadata).toHaveBeenCalledTimes(1));
    const panel = screen.getByRole("complementary", { name: "Photo details" });
    expect(within(panel).queryByText("f/2.8")).toBeNull();
    loadPreview(container);
    expect(await within(panel).findByText("f/2.8")).toBeTruthy();
    expect(mockApi.itemMetadata).toHaveBeenCalledTimes(2);
  });

  it("shows metadata errors in the panel with a retry", async () => {
    window.localStorage.setItem(INFO_PANEL_KEY, "1");
    const items = threeItems();
    mockApi.itemMetadata
      .mockRejectedValueOnce({ kind: "busy", message: "The camera is busy.", detail: "PTP DeviceBusy (0x2019)" })
      .mockResolvedValueOnce(makeMetadata(items[1]));
    renderViewer({ items });
    const panel = screen.getByRole("complementary", { name: "Photo details" });
    expect((await within(panel).findByRole("alert")).textContent).toContain("The camera is busy.");
    fireEvent.click(within(panel).getByRole("button", { name: "Retry" }));
    expect(await within(panel).findByText("f/2.8")).toBeTruthy();
  });

  it("enters the crop editor with C and leaves it with Escape before closing", () => {
    const { props } = renderViewer();
    press("c");
    expect(screen.getByRole("button", { name: "Save crop" })).toBeTruthy();
    expect(screen.getByRole("dialog").getAttribute("aria-label")).toBe("Crop IMG_1235");
    // Viewer shortcuts are off while cropping.
    press("ArrowRight");
    press("s");
    expect(props.onNavigate).not.toHaveBeenCalled();
    expect(props.onToggleSelect).not.toHaveBeenCalled();
    press("Escape");
    expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
    expect(props.onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Crop" }));
    press("Escape");
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps the crop shortcuts working when focus falls back to the viewer", () => {
    const { props } = renderViewer();
    press("c");
    // Clicking the title bar (or a control WebKit won't focus) focuses the dialog itself.
    screen.getByRole("dialog").focus();
    const box = screen.getByRole("group", { name: /^Crop area/ });
    expect(document.activeElement).toBe(box);
    press("Escape");
    expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("hands a saved crop to the shell and returns to the viewer", async () => {
    const result = { path: "/Users/me/Pictures/OpenPTP/IMG_1235_crop.jpg", width: 6000, height: 4000, deleted: [], deleteFailures: [] };
    mockApi.cropAndSave.mockResolvedValueOnce(result);
    const { props } = renderViewer();
    fireEvent.click(screen.getByRole("button", { name: "Crop" }));
    fireEvent.click(screen.getByRole("button", { name: "Save crop" }));
    await waitFor(() => expect(props.onCropSaved).toHaveBeenCalledWith(props.items[1].id, result));
    expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
  });

  it("won't crop videos or unsupported files", () => {
    renderViewer({ items: [makeVideoItem(1), makeItem(2, { format: "heif", filename: "IMG_1235.HEIC" })], index: 0 });
    press("c");
    expect(screen.queryByRole("button", { name: "Save crop" })).toBeNull();
    expect(screen.getByText("Crop works with JPEG, PNG and RAW photos.").closest("[role='status']")).toBeTruthy();
  });

  it("toggles 100% zoom with Z once the preview has loaded", () =>
    inStage(() => {
      const { container } = renderViewer();
      const zoom = screen.getByRole("button", { name: "Zoom to 100%" }) as HTMLButtonElement;
      expect(zoom.disabled).toBe(true);
      press("z");
      expect(container.querySelector(".pv-stage")?.hasAttribute("data-zoomed")).toBe(false);

      loadPreview(container);
      const canvas = canvasOf(container);
      // Fitted into 968 x 668 (16 px breathing room).
      expect(parseFloat(canvas.style.width)).toBeCloseTo(968, 0);
      press("z");
      expect(container.querySelector(".pv-stage")?.getAttribute("data-zoomed")).toBe("true");
      // The photo is 6000 x 4000; its preview is scaled up until the full size is there.
      expect(canvas.style.width).toBe("6000px");
      expect(screen.getByRole("button", { name: "Fit to window" }).getAttribute("aria-pressed")).toBe("true");
      press("Z");
      expect(container.querySelector(".pv-stage")?.hasAttribute("data-zoomed")).toBe(false);
    }));

  it("loads the full size on the first zoom only, and keeps it", () =>
    inStage(() => {
      const { container } = renderViewer();
      loadPreview(container);
      expect(fullImg()).toBeNull();
      press("z");
      const url = `openptp://localhost/7/full/104?v=${encodeURIComponent("12345678-IMG_1235.JPG")}`;
      expect(fullImg()?.getAttribute("src")).toBe(url);
      expect(fullImg()?.hasAttribute("data-shown")).toBe(false);
      loadFull(6000, 4000);
      expect(fullImg()?.getAttribute("data-shown")).toBe("true");

      // Fitted, the preview is the better one to look at; the next zoom shows the full size at once.
      press("z");
      expect(fullImg()?.hasAttribute("data-shown")).toBe(false);
      press("z");
      expect(fullImg()?.getAttribute("data-shown")).toBe("true");
      expect(fullImg()?.getAttribute("src")).toBe(url);
    }));

  it("shows one pixel of the photo for each pixel of a high-density screen", () =>
    inStage(() => {
      const { container } = renderViewer();
      loadPreview(container);
      press("z");
      expect(canvasOf(container).style.width).toBe("3000px");
      expect(canvasOf(container).style.height).toBe("2000px");
    }, 2));

  it("keeps the spot in the middle when the full size turns out different", () =>
    inStage(() => {
      // Nothing says how big the JPEG inside this RAW file is.
      const items = [makeItem(1, { format: "raw", filename: "IMG_1234.NEF", width: null, height: null })];
      const { container } = renderViewer({ items, index: 0 });
      loadPreview(container);
      // Zoomed in on a spot 1/4 of the way across the 968 x 645 fitted photo.
      fireEvent.doubleClick(container.querySelector(".pv-stage")!, { clientX: 16 + 242, clientY: 350 });
      const canvas = canvasOf(container);
      expect(canvas.style.width).toBe("3200px");
      const middle = () => (500 - parseFloat(/translate3d\(([-\d.]+)px/.exec(canvas.style.transform)![1])) / parseFloat(canvas.style.width);
      const before = middle();
      loadFull(5568, 3712);
      expect(canvas.style.width).toBe("5568px");
      expect(middle()).toBeCloseTo(before, 3);
    }));

  it("says when the full size can't be loaded, and tries again on the next zoom", () =>
    inStage(async () => {
      const tooLarge = "This photo is too large to show at full size.";
      mockApi.mediaProblem.mockResolvedValueOnce(null).mockResolvedValueOnce({ status: 404, message: tooLarge });
      const { container } = renderViewer();
      loadPreview(container);
      press("z");
      fireEvent.error(fullImg()!);
      const note = await screen.findByTestId("viewer-zoom-note");
      expect(note.textContent).toBe("Couldn't load the full size. This is a smaller preview.");
      expect(container.querySelector(".pv-stage")?.getAttribute("data-zoomed")).toBe("true");
      expect(previewImg(container)?.getAttribute("data-loaded")).toBe("true");

      press("z");
      expect(screen.queryByTestId("viewer-zoom-note")).toBeNull();
      press("z");
      expect(fullImg()?.getAttribute("src")).toContain(encodeURIComponent("~retry1"));
      fireEvent.error(fullImg()!);
      await waitFor(() =>
        expect(screen.getByTestId("viewer-zoom-note").textContent).toBe(`${tooLarge} This is a smaller preview.`),
      );
    }));

  it("keeps to the preview when the full size is some other picture", () =>
    inStage(async () => {
      const { container } = renderViewer();
      loadPreview(container);
      press("z");
      loadFull(4000, 6000);
      expect(await screen.findByTestId("viewer-zoom-note")).toBeTruthy();
      expect(fullImg()?.hasAttribute("data-shown")).toBe(false);
      expect(canvasOf(container).style.width).toBe("6000px");
    }));

  it("says so while a slow full size loads", () =>
    inStage(() => {
      vi.useFakeTimers();
      const { container } = renderViewer();
      loadPreview(container);
      press("z");
      expect(screen.queryByTestId("viewer-zoom-note")).toBeNull();
      act(() => {
        vi.advanceTimersByTime(350);
      });
      expect(screen.getByTestId("viewer-zoom-note").textContent).toBe("Loading full size…");
      loadFull(6000, 4000);
      expect(screen.queryByTestId("viewer-zoom-note")).toBeNull();
    }));

  it("just gets closer when the photo is about as big as the window at 100%", () =>
    inStage(
      () => {
        const { container } = renderViewer({ items: [makeRawOnlyItem(1)], index: 0 });
        // The whole picture: the backend only scales down what is bigger than 3200 px.
        loadPreview(container, 1616, 1080);
        const canvas = canvasOf(container);
        const fitted = parseFloat(canvas.style.width);
        fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
        expect(parseFloat(canvas.style.width)).toBeCloseTo(fitted * 2, 3);
        expect(fullImg()).toBeNull();
      },
      1,
      { width: 2000, height: 1400 },
    ));

  it("pans a zoomed photo by dragging, staying inside its edges", () =>
    inStage(() => {
      const { container } = renderViewer();
      loadPreview(container, 3000, 2000);
      const stage = container.querySelector<HTMLElement>(".pv-stage")!;
      fireEvent.doubleClick(stage, { clientX: 500, clientY: 350 });
      const canvas = canvasOf(container);
      // Zoomed around the middle: (1000 - 3000) / 2 and (700 - 2000) / 2.
      expect(canvas.style.transform).toBe("translate3d(-1000px, -650px, 0)");
      fireEvent.pointerDown(stage, { pointerId: 1, button: 0, clientX: 500, clientY: 350 });
      fireEvent.pointerMove(stage, { pointerId: 1, clientX: 5000, clientY: 340 });
      fireEvent.pointerUp(stage, { pointerId: 1, clientX: 5000, clientY: 340 });
      expect(canvas.style.transform).toBe("translate3d(0px, -660px, 0)");
    }));

  it("keeps Tab inside the viewer", () => {
    renderViewer();
    const close = screen.getByRole("button", { name: "Close" });
    // From the dialog itself, Shift+Tab wraps to the last control.
    press("Tab", { shiftKey: true });
    const dialog = screen.getByRole("dialog");
    const focusables = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button")).filter(
      (b) => b.tabIndex >= 0 && !b.disabled,
    );
    expect(document.activeElement).toBe(focusables[focusables.length - 1]);
    press("Tab");
    expect(document.activeElement).toBe(focusables[0]);
    expect(focusables).toContain(close);
  });

  it("asks the shell to close when nothing is left to show", () => {
    const { props } = renderViewer({ items: [], index: 0 });
    expect(props.onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("clamps an index that ran past the end", () => {
    renderViewer({ index: 9 });
    expect(screen.getByText("3 of 3")).toBeTruthy();
  });

  it("gives focus back when it closes", () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    opener.focus();
    const { unmount } = renderViewer();
    expect(document.activeElement).not.toBe(opener);
    unmount();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });
});
