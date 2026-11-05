import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { PhotoItem } from "../../lib/types";
import { appStore } from "../../store";
import { cameraDetails, shot } from "../../test/fixtures";
import { CatalogContent } from "./CatalogContent";
import { FilterBar } from "./FilterBar";

const initial = appStore.getState();

function loading(scanned: number, items: PhotoItem[] = [], total: number | null = null, unconfirmed: string[] = []) {
  appStore.setState({
    camera: cameraDetails(),
    catalog: {
      ...initial.catalog,
      status: "loading",
      items,
      fileCount: items.length,
      unconfirmed: new Set(unconfirmed),
      progress: { scanned, total, currentFolder: "DCIM/100MEDIA" },
    },
  });
}

beforeEach(() => appStore.setState(initial, true));
afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
});

describe("catalogue progress", () => {
  it("counts what the camera has listed so far while nothing can be shown yet", () => {
    loading(1);
    const { rerender } = render(<CatalogContent />);
    expect(screen.getByTestId("catalog-progress").textContent).toBe("Reading camera… 1 item, DCIM/100MEDIA");
    loading(1204);
    rerender(<CatalogContent />);
    expect(screen.getByTestId("catalog-progress").textContent).toBe("Reading camera… 1,204 items, DCIM/100MEDIA");
    loading(400, [], 1354);
    rerender(<CatalogContent />);
    expect(screen.getByTestId("catalog-progress").textContent).toBe("Reading camera… 400 of 1,354, DCIM/100MEDIA");
  });

  it("shows the photos read so far with a slim line instead of placeholders", () => {
    loading(400, [shot("IMG_0002", "jpeg"), shot("IMG_0001", "pair")], 1354);
    render(<CatalogContent />);
    expect(screen.queryByTestId("catalog-loading")).toBeNull();
    expect(screen.getByTestId("photo-grid")).toBeTruthy();
    expect(screen.getByTestId("catalog-progress-text").textContent).toBe("Reading camera… 400 of 1,354");
    const bar = screen.getByTestId("catalog-progress-line").querySelector<HTMLElement>(".catalog-progress-bar");
    expect(bar?.style.transform).toBe(`scaleX(${400 / 1354})`);
  });

  it("says it is checking for changes while the photos shown come from what OpenPTP remembered", () => {
    const cached = shot("IMG_0001", "jpeg");
    loading(0, [cached], null, [cached.id]);
    render(<CatalogContent />);
    const line = screen.getByTestId("catalog-progress-line");
    expect(screen.getByTestId("catalog-progress-text").textContent).toBe("Checking for changes…");
    expect(line.hasAttribute("data-checking")).toBe(true);
  });

  it("keeps the item count out of the filter bar until the camera has been read", () => {
    loading(1, [shot("IMG_0001", "jpeg")]);
    const { rerender } = render(<FilterBar />);
    expect(screen.queryByTestId("item-count")).toBeNull();
    // The kind counts show as the photos come in.
    expect(screen.getByTestId("kind-jpeg").textContent).toBe("JPEG1");
    appStore.setState({ catalog: { ...appStore.getState().catalog, status: "ready", progress: null, loadedOnce: true } });
    rerender(<FilterBar />);
    expect(screen.getByTestId("item-count").textContent).toBe("1 item");
  });

  it("doesn't rule a kind out before the camera has been read to the end", () => {
    loading(1, [shot("IMG_0001", "jpeg")]);
    const { rerender } = render(<FilterBar />);
    expect((screen.getByTestId("kind-video") as HTMLButtonElement).disabled).toBe(false);
    appStore.setState({ catalog: { ...appStore.getState().catalog, status: "ready", progress: null, loadedOnce: true } });
    rerender(<FilterBar />);
    expect((screen.getByTestId("kind-video") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("no matches", () => {
  it("says how many items the filters hide", () => {
    appStore.setState({
      camera: cameraDetails(),
      catalog: { ...initial.catalog, status: "ready", items: [shot("IMG_0001", "jpeg")], fileCount: 1, loadedOnce: true },
      kindFilter: "video",
    });
    const { rerender } = render(<CatalogContent />);
    expect(screen.getByTestId("no-matches").textContent).toContain("1 item is hidden by the filters above.");
    appStore.setState({
      catalog: {
        ...appStore.getState().catalog,
        items: [shot("IMG_0001", "jpeg"), shot("IMG_0002", "jpeg")],
        fileCount: 2,
      },
    });
    rerender(<CatalogContent />);
    expect(screen.getByTestId("no-matches").textContent).toContain("2 items are hidden by the filters above.");
  });
});
