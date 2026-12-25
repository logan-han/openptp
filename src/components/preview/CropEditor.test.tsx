import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { api } from "../../lib/api";
import type { CropRequest, CropResult, ItemMetadata } from "../../lib/types";
import { CropEditor } from "./CropEditor";
import type { CropEditorProps } from "./CropEditor";
import { clearMetadataCache } from "./hooks";
import { SETTINGS, fakeLayout, makeItem, makeMetadata, makePairItem, setNaturalSize } from "./testFixtures";

vi.mock("../../lib/api", async () => {
  const { createApiMock } = await import("./testFixtures");
  return { api: createApiMock() };
});

const mockApi = vi.mocked(api);

const RESULT: CropResult = {
  path: "/Users/me/Pictures/OpenPTP/IMG_1234_crop.jpg",
  width: 4000,
  height: 4000,
  deleted: [],
  deleteFailures: [],
};

function renderEditor(overrides: Partial<CropEditorProps> = {}) {
  const props: CropEditorProps = {
    item: makePairItem(1),
    session: 7,
    canDelete: true,
    settings: SETTINGS,
    initialPreviewSize: { width: 3000, height: 2000 },
    onCancel: vi.fn(),
    onSaved: vi.fn(),
    ...overrides,
  };
  const utils = render(<CropEditor {...props} />);
  return { ...utils, props };
}

function cropBox() {
  return screen.getByRole("group", { name: /^Crop area/ });
}

/** Labels of the focal-length presets on offer. */
function focalButtons(): string[] {
  return screen.queryAllByRole("button", { name: /^\d+ mm$/ }).map((b) => b.textContent ?? "");
}

function lastRequest(): CropRequest {
  const calls = mockApi.cropAndSave.mock.calls;
  expect(calls.length).toBeGreaterThan(0);
  return calls[calls.length - 1][0];
}

function expectRect(actual: CropRequest["rect"], expected: CropRequest["rect"]) {
  expect(actual.x).toBeCloseTo(expected.x, 5);
  expect(actual.y).toBeCloseTo(expected.y, 5);
  expect(actual.width).toBeCloseTo(expected.width, 5);
  expect(actual.height).toBeCloseTo(expected.height, 5);
}

async function saveWithEnter() {
  fireEvent.keyDown(cropBox(), { key: "Enter" });
  await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalled());
}

beforeEach(() => {
  mockApi.cropAndSave.mockResolvedValue(RESULT);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  clearMetadataCache();
});

describe("CropEditor", () => {
  it("starts with the whole photo focused and shows the full-resolution size", () => {
    renderEditor();
    expect(document.activeElement).toBe(cropBox());
    const readout = screen.getByRole("region", { name: "Output size" });
    expect(within(readout).getByText("6,000 x 4,000 px")).toBeTruthy();
    expect(within(readout).getByText(/3:2/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Free" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("saves the default crop with Enter", async () => {
    const { props } = renderEditor();
    await saveWithEnter();
    expect(lastRequest()).toEqual({
      handle: 102,
      rect: { x: 0, y: 0, width: 1, height: 1 },
      rotateQuarterTurns: 0,
      flipHorizontal: false,
      quality: 92,
      destinationDir: "/Users/me/Pictures/OpenPTP",
      fileName: "IMG_1234_crop.jpg",
      deleteHandles: [],
    });
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledWith(RESULT));
  });

  it("sends the rectangle in the rotated and flipped frame", async () => {
    renderEditor();
    fireEvent.click(screen.getByRole("button", { name: "1:1" }));
    // A big nudge right so the crop is off-centre.
    fireEvent.keyDown(cropBox(), { key: "ArrowRight", shiftKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Flip horizontally" }));
    fireEvent.click(screen.getByRole("button", { name: "Rotate right" }));

    const readout = screen.getByRole("region", { name: "Output size" });
    expect(within(readout).getByText("4,000 x 4,000 px")).toBeTruthy();
    expect(within(readout).getByText(/1:1/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Save crop" }));
    await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalled());
    const request = lastRequest();
    // Flipped, a clockwise turn on screen is one quarter turn less for the backend.
    expect(request.rotateQuarterTurns).toBe(3);
    expect(request.flipHorizontal).toBe(true);
    expectRect(request.rect, { x: 0, y: 1 / 15, width: 1, height: 2 / 3 });
  });

  it("rotates and flips from the keyboard", async () => {
    renderEditor();
    fireEvent.keyDown(cropBox(), { key: "r" });
    fireEvent.keyDown(cropBox(), { key: "r" });
    fireEvent.keyDown(cropBox(), { key: "R", shiftKey: true });
    fireEvent.keyDown(cropBox(), { key: "f" });
    await saveWithEnter();
    expect(lastRequest().rotateQuarterTurns).toBe(1);
    expect(lastRequest().flipHorizontal).toBe(true);
  });

  it("frames the photo as a longer lens would, scaled from its own focal length", async () => {
    const item = makePairItem(1);
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { focalLengthMm: 18.7, focalLength35mm: 28 }));
    renderEditor({ item });
    const p35 = await screen.findByRole("button", { name: "35 mm" });
    expect(focalButtons()).toEqual(["35 mm", "50 mm", "85 mm"]);
    expect(screen.getByRole("button", { name: "50 mm" }).getAttribute("data-tip")).toBe("Frame as a 50 mm lens would (from 28 mm)");
    expect(screen.getByRole("button", { name: "85 mm" }).getAttribute("data-tip")).toBe("Frame as an 85 mm lens would (from 28 mm)");

    fireEvent.click(p35);
    expect(p35.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByText("4,800 x 3,200 px")).toBeTruthy();
    await saveWithEnter();
    expectRect(lastRequest().rect, { x: 0.1, y: 0.1, width: 0.8, height: 0.8 });

    fireEvent.click(screen.getByRole("button", { name: "50 mm" }));
    fireEvent.keyDown(cropBox(), { key: "Enter" });
    await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalledTimes(2));
    expectRect(lastRequest().rect, { x: 0.22, y: 0.22, width: 0.56, height: 0.56 });
  });

  it("offers only focal lengths longer than the photo's, up to four times it", async () => {
    const item = makeItem(1);
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { focalLengthMm: 33.3, focalLength35mm: 50 }));
    renderEditor({ item });
    expect(await screen.findByRole("button", { name: "135 mm" })).toBeTruthy();
    expect(focalButtons()).toEqual(["85 mm", "135 mm"]);
    expect(screen.getByRole("button", { name: "135 mm" }).getAttribute("data-tip")).toBe("Frame as a 135 mm lens would (from 50 mm)");
  });

  it("has no focal-length crops until it knows the photo's focal length", async () => {
    const item = makeItem(1);
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { width: 6192, height: 4128, focalLengthMm: 18.7, focalLength35mm: null }));
    renderEditor({ item });
    expect(focalButtons()).toEqual([]);
    // The metadata has arrived (the readout uses its size), and it has no 35 mm equivalent.
    expect(await screen.findByText("6,192 x 4,128 px")).toBeTruthy();
    expect(focalButtons()).toEqual([]);
    expect(screen.getByRole("button", { name: "Original" })).toBeTruthy();
  });

  it("asks for the photo's details again once the preview loads, so the focal crops appear", async () => {
    // A camera without partial reads: the first answer comes while the original downloads.
    const item = makeItem(1);
    const fileOnly: ItemMetadata = { file: item.files[0], exif: null, cropSourceWidth: null, cropSourceHeight: null };
    mockApi.itemMetadata.mockResolvedValueOnce(fileOnly).mockResolvedValue(makeMetadata(item, { focalLength35mm: 28 }));
    const { container } = renderEditor({ item, initialPreviewSize: null });
    await waitFor(() => expect(mockApi.itemMetadata).toHaveBeenCalledTimes(1));
    await act(async () => {});
    expect(focalButtons()).toEqual([]);
    const preview = container.querySelector<HTMLImageElement>("img.pv-crop-img:not(.pv-crop-img--thumb)")!;
    setNaturalSize(preview, 3000, 2000);
    fireEvent.load(preview);
    expect(await screen.findByRole("button", { name: "50 mm" })).toBeTruthy();
    expect(mockApi.itemMetadata).toHaveBeenCalledTimes(2);
  });

  it("turns a size the backend turned twice to the preview's shape, so 1:1 is square", async () => {
    // The frame header lay past the head the backend read, so it turned EXIF sizes that the
    // camera had already written upright.
    const item = makeItem(1, { width: null, height: null });
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { width: 400, height: 600, orientation: 6 }, { width: 600, height: 400 }));
    renderEditor({ item, initialPreviewSize: { width: 400, height: 600 } });
    // Until the backend's size arrives the readout is the preview's, and approximate.
    const readout = screen.getByRole("region", { name: "Output size" });
    await waitFor(() => expect(readout.textContent).not.toContain("approximate"));
    expect(screen.getByText("400 x 600 px")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "1:1" }));
    expect(screen.getByText("400 x 400 px")).toBeTruthy();
    await saveWithEnter();
    const { rect } = lastRequest();
    expect(Math.round(rect.width * 400)).toBe(Math.round(rect.height * 600));
  });

  it("reads out an approximate size when the backend's describes another picture", async () => {
    const pair = makePairItem(1);
    const dngFirst = { ...pair, primary: 103, files: [pair.files[1], pair.files[0]] };
    // The largest preview inside the DNG doesn't decode; the one shown, and cropped, is 1200 x 2000.
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(dngFirst, { width: 6192, height: 4128 }, { width: 3000, height: 4000 }));
    renderEditor({ item: dngFirst, initialPreviewSize: { width: 1200, height: 2000 } });
    expect(await screen.findByText("1,200 x 2,000 px")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Output size" }).textContent).toContain("(approximate)");
  });

  it("swaps a ratio between landscape and portrait", async () => {
    renderEditor();
    const swap = screen.getByRole("button", { name: "Switch to portrait" });
    expect((swap as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "3:2" }));
    fireEvent.click(screen.getByRole("button", { name: "Switch to portrait" }));
    expect(screen.getByRole("button", { name: "Switch to landscape" })).toBeTruthy();
    const text = screen.getByRole("region", { name: "Output size" }).textContent ?? "";
    expect(text).toContain("2:3");
  });

  it("nudges with the arrow keys, 1% or 10% with Shift, and resizes from a focused handle", async () => {
    const item = makePairItem(1);
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { focalLength35mm: 28 }));
    renderEditor({ item });
    fireEvent.click(await screen.findByRole("button", { name: "35 mm" }));
    fireEvent.keyDown(cropBox(), { key: "ArrowLeft" });
    fireEvent.keyDown(cropBox(), { key: "ArrowUp", shiftKey: true });
    await saveWithEnter();
    // 1% left, and 10% up stops at the top edge.
    expectRect(lastRequest().rect, { x: 0.09, y: 0, width: 0.8, height: 0.8 });

    fireEvent.click(screen.getByRole("button", { name: "Free" }));
    const right = screen.getByRole("button", { name: "Right edge" });
    fireEvent.keyDown(right, { key: "ArrowRight" });
    fireEvent.keyDown(right, { key: "ArrowRight" });
    fireEvent.keyDown(cropBox(), { key: "Enter" });
    await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalledTimes(2));
    expectRect(lastRequest().rect, { x: 0.09, y: 0, width: 0.82, height: 0.8 });
  });

  it("only offers to delete the original when the camera can delete", () => {
    renderEditor({ canDelete: false });
    expect(screen.queryByLabelText("Delete the original from the camera after saving")).toBeNull();
  });

  it("deletes every file of the shot when asked, with a clear warning", async () => {
    renderEditor();
    const checkbox = screen.getByLabelText("Delete the original from the camera after saving") as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    expect(screen.queryByRole("note")).toBeNull();
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(true);
    expect(screen.getByRole("note").textContent).toBe(
      "Once the crop is saved, IMG_1234.JPG and IMG_1234.DNG are deleted from the camera. This can't be undone.",
    );
    // Space never presses a button that deletes from the camera.
    const save = screen.getByRole("button", { name: "Save crop and delete original" });
    save.focus();
    expect(fireEvent.keyDown(save, { key: " " })).toBe(false);
    expect(fireEvent.keyUp(save, { key: " " })).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalled());
    expect(lastRequest().deleteHandles).toEqual([102, 103]);
  });

  it("can't delete a protected original", () => {
    const item = makeItem(1, { protected: true });
    renderEditor({ item });
    const checkbox = screen.getByLabelText("Delete the original from the camera after saving") as HTMLInputElement;
    expect(checkbox.disabled).toBe(true);
    expect(screen.getByText("This photo is protected on the camera, so the original can't be deleted.")).toBeTruthy();
  });

  it("shows a failed save inline and keeps the editor as it was", async () => {
    mockApi.cropAndSave.mockRejectedValueOnce({
      kind: "io",
      message: "The destination folder is full.",
      detail: "No space left on device (os error 28)",
    });
    const { props } = renderEditor();
    fireEvent.click(screen.getByRole("button", { name: "1:1" }));
    fireEvent.change(screen.getByLabelText("File name"), { target: { value: "square" } });
    fireEvent.click(screen.getByRole("button", { name: "Save crop" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The destination folder is full.");
    expect(alert.textContent).toContain("No space left on device");
    expect(props.onSaved).not.toHaveBeenCalled();
    expect((screen.getByLabelText("File name") as HTMLInputElement).value).toBe("square");
    expect(screen.getByRole("button", { name: "1:1" }).getAttribute("aria-pressed")).toBe("true");
    expect((screen.getByRole("button", { name: "Save crop" }) as HTMLButtonElement).disabled).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Save crop" }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledWith(RESULT));
    expect(lastRequest().fileName).toBe("square.jpg");
  });

  it("shows progress and ignores Escape while saving", async () => {
    let finish: (r: CropResult) => void = () => {};
    mockApi.cropAndSave.mockImplementationOnce(() => new Promise<CropResult>((resolve) => (finish = resolve)));
    const { props } = renderEditor();
    fireEvent.keyDown(cropBox(), { key: "Enter" });
    const saving = await screen.findByRole("button", { name: "Saving…" });
    expect((saving as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(cropBox(), { key: "Escape" });
    fireEvent.keyDown(cropBox(), { key: "Enter" });
    expect(props.onCancel).not.toHaveBeenCalled();
    expect(mockApi.cropAndSave).toHaveBeenCalledTimes(1);
    await act(async () => finish(RESULT));
    expect(props.onSaved).toHaveBeenCalledWith(RESULT);
  });

  it("hands focus back to the crop area when a click lands on the editor itself", () => {
    // WebKit doesn't focus buttons on click; focus falls to the nearest focusable ancestor.
    const { container } = renderEditor();
    fireEvent.click(screen.getByRole("button", { name: "Rotate right" }));
    container.querySelector<HTMLElement>(".pv-crop")!.focus();
    expect(document.activeElement).toBe(cropBox());
  });

  it("cancels with Escape, even from the file name field", () => {
    const { props } = renderEditor();
    fireEvent.keyDown(screen.getByLabelText("File name"), { key: "Escape" });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
  });

  it("checks the file name and adds .jpg", async () => {
    renderEditor();
    const name = screen.getByLabelText("File name");
    fireEvent.change(name, { target: { value: "  " } });
    fireEvent.keyDown(name, { key: "Enter" });
    expect(screen.getByText("Enter a file name.")).toBeTruthy();
    expect(mockApi.cropAndSave).not.toHaveBeenCalled();

    fireEvent.change(name, { target: { value: "holiday" } });
    expect(screen.getByText("Saved as holiday.jpg. An existing file is never replaced.")).toBeTruthy();
    fireEvent.keyDown(name, { key: "Enter" });
    await waitFor(() => expect(mockApi.cropAndSave).toHaveBeenCalled());
    expect(lastRequest().fileName).toBe("holiday.jpg");
  });

  it("changes the destination for this save only and the quality", async () => {
    mockApi.pickFolder.mockResolvedValueOnce("/Volumes/Photos/Crops");
    renderEditor();
    fireEvent.click(screen.getByRole("button", { name: "Choose another folder for this crop" }));
    await screen.findByText("Crops");
    expect(mockApi.pickFolder).toHaveBeenCalledWith("/Users/me/Pictures/OpenPTP");
    fireEvent.change(screen.getByLabelText("JPEG quality"), { target: { value: "80" } });
    await saveWithEnter();
    expect(lastRequest().destinationDir).toBe("/Volumes/Photos/Crops");
    expect(lastRequest().quality).toBe(80);
  });

  it("keeps the destination when the folder picker is cancelled", async () => {
    mockApi.pickFolder.mockResolvedValueOnce(null);
    renderEditor();
    fireEvent.click(screen.getByRole("button", { name: "Choose another folder for this crop" }));
    await waitFor(() => expect(mockApi.pickFolder).toHaveBeenCalled());
    await saveWithEnter();
    expect(lastRequest().destinationDir).toBe("/Users/me/Pictures/OpenPTP");
  });

  it("uses EXIF sizes once the metadata arrives", async () => {
    const item = makeItem(1);
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { width: 6192, height: 4128 }));
    renderEditor({ item });
    expect(await screen.findByText("6,192 x 4,128 px")).toBeTruthy();
    expect(mockApi.itemMetadata).toHaveBeenCalledWith(102);
  });

  it("explains that RAW crops come from the JPEG inside the file", () => {
    const pair = makePairItem(1);
    const dngFirst = { ...pair, primary: 103, files: [pair.files[1], pair.files[0]] };
    const { unmount } = renderEditor({ item: dngFirst });
    expect(screen.getByText(/cropped from the JPEG inside them, which can be smaller/)).toBeTruthy();
    unmount();
    renderEditor({ item: makeItem(2, { format: "raw", filename: "IMG_1235.ARW" }) });
    expect(screen.getByText(/cropped from the JPEG inside them, which can be smaller/)).toBeTruthy();
  });

  it("reads out the DNG preview's size once the backend knows it", async () => {
    const pair = makePairItem(1);
    const dngFirst = { ...pair, primary: 103, files: [pair.files[1], pair.files[0]] };
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(dngFirst, { width: 6192, height: 4128 }, { width: 3000, height: 2000 }));
    renderEditor({ item: dngFirst });
    expect(await screen.findByText("3,000 x 2,000 px")).toBeTruthy();
    expect(screen.getByText("RAW files are cropped from the JPEG inside them.")).toBeTruthy();
  });

  describe("with layout", () => {
    let restore: () => void = () => {};
    beforeEach(() => {
      // 1000 x 700 inside the padding; a 3:2 frame is drawn 1000 x 666.7.
      restore = fakeLayout({ ".pv-crop-stage": { width: 1056, height: 756 } });
    });
    afterEach(() => restore());

    it("resizes by dragging a handle and moves by dragging the crop", async () => {
      renderEditor();
      const right = screen.getByRole("button", { name: "Right edge" });
      fireEvent.pointerDown(right, { pointerId: 1, button: 0, clientX: 1028, clientY: 378 });
      fireEvent.pointerMove(right, { pointerId: 1, clientX: 978, clientY: 390 });
      fireEvent.pointerMove(right, { pointerId: 1, clientX: 928, clientY: 400 });
      fireEvent.pointerUp(right, { pointerId: 1, clientX: 928, clientY: 400 });
      // 100 display px of 1000 is 10% of the frame.
      expect(screen.getByText("5,400 x 4,000 px")).toBeTruthy();

      fireEvent.pointerDown(cropBox(), { pointerId: 2, button: 0, clientX: 500, clientY: 300 });
      fireEvent.pointerMove(cropBox(), { pointerId: 2, clientX: 600, clientY: 280 });
      fireEvent.pointerUp(cropBox(), { pointerId: 2, clientX: 600, clientY: 280 });
      await saveWithEnter();
      // Moving right is stopped by the frame edge; nothing to move vertically.
      expectRect(lastRequest().rect, { x: 0.1, y: 0, width: 0.9, height: 1 });
    });

    it("keeps a locked aspect while dragging a corner", async () => {
      renderEditor();
      fireEvent.click(screen.getByRole("button", { name: "1:1" }));
      const corner = screen.getByRole("button", { name: "Bottom-right corner" });
      fireEvent.pointerDown(corner, { pointerId: 1, button: 0, clientX: 861, clientY: 711 });
      fireEvent.pointerMove(corner, { pointerId: 1, clientX: 761, clientY: 611 });
      fireEvent.pointerUp(corner, { pointerId: 1, clientX: 761, clientY: 611 });
      await saveWithEnter();
      const { rect } = lastRequest();
      // Square in pixels: width in a 6000-wide frame equals height in a 4000-tall one (to the
      // API's six decimals).
      expect(rect.width * 6000).toBeCloseTo(rect.height * 4000, 2);
      expect(rect.height).toBeCloseTo(0.85, 5);
    });
  });
});
