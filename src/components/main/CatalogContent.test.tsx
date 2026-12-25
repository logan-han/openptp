import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { PhotoItem } from "../../lib/types";
import { appStore } from "../../store";
import { cameraDetails, shot } from "../../test/fixtures";
import { CatalogContent } from "./CatalogContent";
import { FilterBar } from "./FilterBar";

const initial = appStore.getState();

function loading(scanned: number, items: PhotoItem[] = [], total: number | null = null) {
  appStore.setState({
    camera: cameraDetails(),
    catalog: {
      ...initial.catalog,
      status: "loading",
      items,
      fileCount: items.length,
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

describe("the New filter", () => {
  it("counts what hasn't been copied, and can't be turned on when that is nothing", () => {
    const [a, b] = [shot("IMG_0001", "jpeg"), shot("IMG_0002", "pair")];
    const ready = (copied: number[]) =>
      appStore.setState({
        camera: cameraDetails(),
        catalog: { ...initial.catalog, status: "ready", items: [a, b], fileCount: 3, loadedOnce: true, copied: new Set(copied) },
      });
    ready([a.primary, b.primary]);
    const { rerender } = render(<FilterBar />);
    const button = screen.getByTestId("new-only") as HTMLButtonElement;
    // The pair's RAW hasn't been copied yet.
    expect(button.textContent).toBe("New1");
    button.click();
    rerender(<FilterBar />);
    expect(button.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByTestId("kind-pair").textContent).toBe("RAW+JPEG1");
    expect(screen.getByTestId("kind-jpeg").textContent).toBe("JPEG0");
    expect(screen.getByTestId("item-count").textContent).toBe("1 of 2");
    // Once the rest is copied the filter stays on until it is turned off.
    ready([a, b].flatMap((i) => i.files.map((f) => f.handle)));
    rerender(<FilterBar />);
    expect(button.disabled).toBe(false);
    button.click();
    rerender(<FilterBar />);
    expect(button.disabled).toBe(true);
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

  it("says when there is nothing new, and shows everything again on request", () => {
    const copied = shot("IMG_0001", "jpeg");
    appStore.setState({
      camera: cameraDetails(),
      catalog: {
        ...initial.catalog,
        status: "ready",
        items: [copied],
        fileCount: 1,
        loadedOnce: true,
        copied: new Set(copied.files.map((f) => f.handle)),
      },
      newOnly: true,
    });
    const { rerender } = render(<CatalogContent />);
    expect(screen.getByTestId("nothing-new").textContent).toContain("Everything here has been copied to this computer.");
    screen.getByTestId("show-everything").click();
    rerender(<CatalogContent />);
    expect(screen.queryByTestId("nothing-new")).toBeNull();
    expect(appStore.getState().newOnly).toBe(false);
  });
});
