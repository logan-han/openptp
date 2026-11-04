import { cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api } from "../../lib/api";
import type { ItemMetadata } from "../../lib/types";
import { clearMetadataCache, isPartialMetadata, useItemMetadata, type MetadataState } from "./hooks";
import { makeItem, makeMetadata, makeVideoItem } from "./testFixtures";

vi.mock("../../lib/api", async () => {
  const { createApiMock } = await import("./testFixtures");
  return { api: createApiMock() };
});

const mockApi = vi.mocked(api);

afterEach(() => {
  cleanup();
  clearMetadataCache();
  vi.clearAllMocks();
});

function Probe({ previewLoaded = false, onState }: { previewLoaded?: boolean; onState(s: MetadataState): void }) {
  onState(useItemMetadata(7, 102, true, previewLoaded));
  return null;
}

const item = makeItem(1);
const fileOnly: ItemMetadata = { file: item.files[0], exif: null, cropSourceWidth: null, cropSourceHeight: null };

describe("useItemMetadata", () => {
  it("keeps a full answer for the session", async () => {
    mockApi.itemMetadata.mockResolvedValue(makeMetadata(item, { focalLength35mm: 28 }));
    let last: MetadataState | null = null;
    const first = render(<Probe onState={(s) => (last = s)} />);
    await waitFor(() => expect(last?.status).toBe("ready"));
    first.unmount();
    render(<Probe onState={(s) => (last = s)} />);
    expect(last!.data?.exif?.focalLength35mm).toBe(28);
    await new Promise((r) => setTimeout(r, 200));
    expect(mockApi.itemMetadata).toHaveBeenCalledTimes(1);
  });

  it("doesn't keep an answer without EXIF or a size, and asks again once the preview has loaded", async () => {
    mockApi.itemMetadata.mockResolvedValueOnce(fileOnly).mockResolvedValue(makeMetadata(item, { focalLength35mm: 28 }));
    let last: MetadataState | null = null;
    const view = render(<Probe onState={(s) => (last = s)} />);
    await waitFor(() => expect(last?.status).toBe("ready"));
    expect(last!.data?.exif).toBeNull();
    // The preview has brought the original into the backend's cache.
    view.rerender(<Probe previewLoaded onState={(s) => (last = s)} />);
    await waitFor(() => expect(last!.data?.exif?.focalLength35mm).toBe(28));
    expect(mockApi.itemMetadata).toHaveBeenCalledTimes(2);
  });

  it("asks again after a partial answer when shown again later", async () => {
    mockApi.itemMetadata.mockResolvedValueOnce(fileOnly).mockResolvedValue(makeMetadata(item, { focalLength35mm: 28 }));
    let last: MetadataState | null = null;
    const first = render(<Probe onState={(s) => (last = s)} />);
    await waitFor(() => expect(last?.status).toBe("ready"));
    first.unmount();
    render(<Probe onState={(s) => (last = s)} />);
    await waitFor(() => expect(last!.data?.exif?.focalLength35mm).toBe(28));
    expect(mockApi.itemMetadata).toHaveBeenCalledTimes(2);
  });

  it("tells partial answers from files that have no EXIF to give", () => {
    expect(isPartialMetadata(fileOnly)).toBe(true);
    expect(isPartialMetadata({ ...fileOnly, cropSourceWidth: 6000, cropSourceHeight: 4000 })).toBe(false);
    expect(isPartialMetadata(makeMetadata(item))).toBe(false);
    const video = makeVideoItem(1);
    expect(isPartialMetadata({ file: video.files[0], exif: null, cropSourceWidth: null, cropSourceHeight: null })).toBe(false);
  });
});
