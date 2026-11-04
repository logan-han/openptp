import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { CameraSummary } from "../../lib/types";
import { appStore } from "../../store";
import { cameraDetails } from "../../test/fixtures";
import { ConnectScreen, SLOW_LINK_WARNING } from "./ConnectScreen";

const initial = appStore.getState();
const gr: CameraSummary = cameraDetails().summary;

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
    expect(help).toContain("Charge-only cables don't work.");
    expect(help).toContain("The GR IV's USB connection setting is MTP or PTP.");
    expect(screen.getByRole("button", { name: "Try the demo camera" })).toBeTruthy();
  });

  it("lists cameras with serial and link speed, warning about slow links", () => {
    appStore.setState({ cameras: [{ ...gr, slowLink: true, usbSpeed: "USB 1.1 (12 Mbit/s)" }], camerasLoaded: true });
    render(<ConnectScreen />);
    const card = screen.getByTestId("camera-card").textContent ?? "";
    expect(card).toContain("RICOH GR IV");
    expect(card).toContain("Serial 123 · USB 1.1 (12 Mbit/s)");
    expect(screen.getByTestId("slow-link-warning").textContent).toBe(SLOW_LINK_WARNING);
    expect(screen.getByRole("button", { name: "Connect to RICOH GR IV" })).toBeTruthy();
  });

  it("offers to release the camera when another app holds it", () => {
    appStore.setState({
      cameras: [gr],
      camerasLoaded: true,
      connectError: { cameraId: gr.id, auto: true, error: { kind: "exclusiveAccess", message: "Another app is using the camera.", detail: null } },
    });
    render(<ConnectScreen />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Couldn't connect to RICOH GR IV");
    expect(screen.getByRole("button", { name: "Release camera and connect" })).toBeTruthy();
    expect(screen.getByRole("checkbox", { name: "Do this automatically" })).toBeTruthy();
  });

  it("shows permission help as a copyable block", () => {
    appStore.setState({
      cameras: [gr],
      camerasLoaded: true,
      connectError: {
        cameraId: gr.id,
        auto: true,
        error: { kind: "permissionDenied", message: "OpenPTP doesn't have permission to use the camera.", detail: "sudo udevadm trigger" },
      },
    });
    render(<ConnectScreen />);
    expect(screen.getByTestId("permission-help").textContent).toBe("sudo udevadm trigger");
    expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
  });

  it("explains other errors with a Retry", () => {
    appStore.setState({
      cameras: [gr],
      camerasLoaded: true,
      connectError: { cameraId: gr.id, auto: false, error: { kind: "timeout", message: "The camera didn't answer in time.", detail: "GetDeviceInfo timed out after 5 s" } },
    });
    render(<ConnectScreen />);
    const panel = screen.getByTestId("connect-error").textContent ?? "";
    expect(panel).toContain("The camera didn't answer in time.");
    expect(screen.getByRole("button", { name: "Details" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });
});
