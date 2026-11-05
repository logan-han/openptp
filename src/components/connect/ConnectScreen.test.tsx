import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { CameraSummary } from "../../lib/types";
import { appStore } from "../../store";
import { cameraDetails } from "../../test/fixtures";
import { ConnectScreen, SLOW_LINK_WARNING } from "./ConnectScreen";

const initial = appStore.getState();
const camera: CameraSummary = cameraDetails().summary;

afterEach(() => {
  cleanup();
  appStore.setState(initial, true);
});

describe("ConnectScreen", () => {
  it("shows the checklist and the demo camera when nothing is plugged in", () => {
    appStore.setState({ cameras: [], camerasLoaded: true });
    render(<ConnectScreen />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Plug in your camera");
    const help = screen.getByTestId("no-camera").textContent ?? "";
    expect(help).toContain("The camera is switched on.");
    expect(help).toContain("It's plugged in with a USB cable that carries data. Charge-only cables don't work.");
    expect(help).toContain(
      "If your camera has a USB mode setting, choose MTP or PTP (some cameras call it PC connection or image transfer), not mass storage or charging.",
    );
    expect(screen.getByRole("button", { name: "Try the demo camera" })).toBeTruthy();
  });

  it("lists cameras with serial and link speed, warning about slow links", () => {
    appStore.setState({ cameras: [{ ...camera, slowLink: true, usbSpeed: "USB 1.1 (12 Mbit/s)" }], camerasLoaded: true });
    render(<ConnectScreen />);
    const card = screen.getByTestId("camera-card").textContent ?? "";
    expect(card).toContain("Example Camera X1");
    expect(card).toContain("Serial 123 · USB 1.1 (12 Mbit/s)");
    expect(screen.getByTestId("slow-link-warning").textContent).toBe(SLOW_LINK_WARNING);
    expect(screen.getByRole("button", { name: "Connect to Example Camera X1" })).toBeTruthy();
  });

  it("lists every camera by name, without singling any out", () => {
    const other: CameraSummary = {
      ...camera,
      id: "usb-2",
      manufacturer: null,
      model: "Camera (1d6b:0104)",
      serial: null,
      vendorId: 0x1d6b,
      productId: 0x0104,
    };
    appStore.setState({ cameras: [camera, other], camerasLoaded: true });
    render(<ConnectScreen />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Choose a camera");
    const cards = screen.getAllByTestId("camera-card");
    expect(cards.map((c) => c.querySelector(".camera-card-name")?.textContent)).toEqual(["Camera (1d6b:0104)", "Example Camera X1"]);
    expect(cards.flatMap((c) => [...c.querySelectorAll(".camera-card-note")])).toHaveLength(0);
  });

  it("offers to release the camera when another app holds it", () => {
    appStore.setState({
      cameras: [camera],
      camerasLoaded: true,
      connectError: { cameraId: camera.id, auto: true, error: { kind: "exclusiveAccess", message: "Another app is using the camera.", detail: null } },
    });
    render(<ConnectScreen />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Couldn't connect to Example Camera X1");
    expect(screen.getByRole("button", { name: "Release camera and connect" })).toBeTruthy();
    expect(screen.getByRole("checkbox", { name: "Do this automatically" })).toBeTruthy();
  });

  it("explains a permission problem with the core's own words", () => {
    appStore.setState({
      cameras: [camera],
      camerasLoaded: true,
      connectError: {
        cameraId: camera.id,
        auto: true,
        error: { kind: "permissionDenied", message: "Your user isn't allowed to access the camera over USB.", detail: null },
      },
    });
    render(<ConnectScreen />);
    const panel = screen.getByTestId("connect-error-permission");
    expect(panel.querySelector("h3")?.textContent).toBe("OpenPTP isn't allowed to use the camera");
    expect(panel.textContent).toContain("Your user isn't allowed to access the camera over USB.");
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
  });

  it("waits calmly for a camera that went away straight after connecting", () => {
    appStore.setState({
      cameras: [],
      camerasLoaded: true,
      waitingFor: { cameraId: camera.id, model: camera.model, serial: camera.serial, release: false },
    });
    render(<ConnectScreen />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Waiting for the camera…");
    expect(screen.getByText(/^Example Camera X1 disconnected straight after connecting/).textContent).toContain(
      "OpenPTP connects again as soon as it's back.",
    );
    // No checklist of things to fix while it is on its way back, and no error.
    expect(screen.queryByTestId("no-camera")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Stop waiting" }));
    expect(appStore.getState().waitingFor).toBeNull();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Plug in your camera");
  });

  it("explains other errors with a Retry", () => {
    appStore.setState({
      cameras: [camera],
      camerasLoaded: true,
      connectError: { cameraId: camera.id, auto: false, error: { kind: "timeout", message: "The camera didn't answer in time.", detail: "GetDeviceInfo timed out after 5 s" } },
    });
    render(<ConnectScreen />);
    const panel = screen.getByTestId("connect-error").textContent ?? "";
    expect(panel).toContain("The camera didn't answer in time.");
    expect(screen.getByRole("button", { name: "Details" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });
});
