import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { appStore } from "../../store";
import { cameraDetails, shot } from "../../test/fixtures";
import { CatalogContent } from "./CatalogContent";
import { FilterBar } from "./FilterBar";

const initial = appStore.getState();

function loading(scanned: number, loadedOnce: boolean) {
  appStore.setState({
    camera: cameraDetails(),
    catalog: {
      ...initial.catalog,
      status: "loading",
      items: loadedOnce ? [shot("R0000001", "jpeg")] : [],
      loadedOnce,
      progress: { scanned, currentFolder: "DCIM/100RICOH" },
    },
  });
}

beforeEach(() => appStore.setState(initial, true));
afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
});

describe("catalogue progress", () => {
  it("counts what the camera has listed so far, one item or many", () => {
    loading(1, false);
    const { rerender } = render(<CatalogContent />);
    expect(screen.getByTestId("catalog-progress").textContent).toBe("Reading camera… 1 item, DCIM/100RICOH");
    loading(1204, false);
    rerender(<CatalogContent />);
    expect(screen.getByTestId("catalog-progress").textContent).toBe("Reading camera… 1,204 items, DCIM/100RICOH");
  });

  it("shows the count in the filter bar while a refresh runs", () => {
    loading(1, true);
    const { rerender } = render(<FilterBar />);
    expect(screen.getByRole("status").textContent).toBe("Reading camera… 1 item");
    loading(2, true);
    rerender(<FilterBar />);
    expect(screen.getByRole("status").textContent).toBe("Reading camera… 2 items");
  });
});

describe("no matches", () => {
  it("says how many items the filters hide", () => {
    appStore.setState({
      camera: cameraDetails(),
      catalog: { ...initial.catalog, status: "ready", items: [shot("R0000001", "jpeg")], fileCount: 1, loadedOnce: true },
      kindFilter: "video",
    });
    const { rerender } = render(<CatalogContent />);
    expect(screen.getByTestId("no-matches").textContent).toContain("1 item is hidden by the filters above.");
    appStore.setState({
      catalog: {
        ...appStore.getState().catalog,
        items: [shot("R0000001", "jpeg"), shot("R0000002", "jpeg")],
        fileCount: 2,
      },
    });
    rerender(<CatalogContent />);
    expect(screen.getByTestId("no-matches").textContent).toContain("2 items are hidden by the filters above.");
  });
});
