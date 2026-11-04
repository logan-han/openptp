import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ApiError } from "../../lib/types";
import { ConnectError } from "./ConnectError";

afterEach(cleanup);

/** As the core reports it on Linux: the explanation, then exactly the commands that fix it. */
const LINUX_DENIED: ApiError = {
  kind: "permissionDenied",
  message:
    "Linux only lets your user open a USB camera when a udev rule allows it. Add a rule for this camera's maker (USB vendor 1209) with the commands below, then unplug the camera and plug it back in.",
  detail: [
    `echo 'SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="1209", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/60-openptp-camera-1209.rules`,
    "sudo udevadm control --reload-rules",
  ].join("\n"),
};

describe("ConnectError for a permission problem", () => {
  it("on Linux shows the explanation as text and only the commands to paste", () => {
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={LINUX_DENIED} platform="linux" />);
    const panel = screen.getByTestId("connect-error-permission");
    expect(panel.querySelector("p")?.textContent).toBe(LINUX_DENIED.message);
    const block = screen.getByTestId("permission-help");
    expect(block.textContent).toBe(LINUX_DENIED.detail);
    for (const line of (block.textContent ?? "").split("\n")) expect(line).toMatch(/^(echo|sudo) /);
    expect(block.textContent).not.toContain(LINUX_DENIED.message);
    expect(screen.getByRole("button", { name: "Copy" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
  });

  it("elsewhere keeps the technical detail out of a block to run", () => {
    const error: ApiError = {
      kind: "permissionDenied",
      message: "Your user isn't allowed to access the camera over USB.",
      detail: "USB error: Access denied (insufficient permissions)",
    };
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={error} platform="macos" />);
    expect(screen.queryByTestId("permission-help")).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy" })).toBeNull();
    expect(screen.getByTestId("connect-error-permission").textContent).toContain(error.message);
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText(error.detail!)).toBeTruthy();
  });

  it("on Linux without commands shows no empty block", () => {
    render(
      <ConnectError
        cameraId="usb-1"
        cameraName="Example Camera X1"
        error={{ kind: "permissionDenied", message: "Your user isn't allowed to access the camera over USB.", detail: "  " }}
        platform="linux"
      />,
    );
    expect(screen.queryByTestId("permission-help")).toBeNull();
  });
});
