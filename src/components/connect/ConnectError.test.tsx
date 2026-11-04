import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { ApiError } from "../../lib/types";
import { ConnectError } from "./ConnectError";

afterEach(cleanup);

/**
 * As the core reports it on Linux (`claim_error` in camera/ptp.rs): the explanation, then
 * exactly the commands that fix it, on one line.
 */
const LINUX_DENIED: ApiError = {
  kind: "permissionDenied",
  message:
    "Your user isn't allowed to access the camera over USB. Linux needs a udev rule for this camera's maker (USB vendor 1209). The OpenPTP .deb and .rpm packages install one for standard PTP and MTP cameras; for other installs, or a camera that rule doesn't cover, run the command, then unplug the camera and plug it back in.",
  detail: `echo 'SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="1209", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/60-openptp-camera-1209.rules > /dev/null && sudo udevadm control --reload-rules`,
};

describe("ConnectError for a permission problem", () => {
  it("on Linux shows the explanation as text and only the commands to paste", () => {
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={LINUX_DENIED} platform="linux" />);
    const panel = screen.getByTestId("connect-error-permission");
    expect(panel.querySelector("p")?.textContent).toBe(LINUX_DENIED.message);
    const block = screen.getByTestId("permission-help");
    expect(block.textContent).toBe(LINUX_DENIED.detail);
    for (const command of (block.textContent ?? "").split(" && ")) expect(command).toMatch(/^(echo|sudo) /);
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

describe("ConnectError for a camera another program holds", () => {
  it("offers to release the system's camera service", () => {
    const error: ApiError = {
      kind: "exclusiveAccess",
      message: "macOS's Image Capture service (ptpcamerad) is using the camera.",
      detail: "Held by ptpcamerad (pid 523).",
    };
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={error} />);
    expect(screen.getByTestId("connect-error-exclusive")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Release camera and connect" })).toBeTruthy();
  });

  it("names an app that holds the camera and only asks to quit it, since releasing can't stop apps", () => {
    const error: ApiError = {
      kind: "exclusiveAccess",
      message: "Photo Editor is using the camera. Quit it, then connect again.",
      detail: "Held by Photo Editor (pid 812). USB error: kIOReturnExclusiveAccess",
    };
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={error} />);
    const panel = screen.getByTestId("connect-error-app");
    expect(panel.querySelector("p")?.textContent).toBe(error.message);
    expect(screen.queryByRole("button", { name: "Release camera and connect" })).toBeNull();
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText(error.detail!)).toBeTruthy();
  });
});

describe("ConnectError for a permission problem without commands", () => {
  it("on Linux keeps a technical detail under Details, never as something to run", () => {
    const error: ApiError = {
      kind: "permissionDenied",
      message: "Your user isn't allowed to access the camera over USB.",
      detail: "USB error: Access denied (insufficient permissions)",
    };
    render(<ConnectError cameraId="usb-1" cameraName="Example Camera X1" error={error} platform="linux" />);
    expect(screen.queryByTestId("permission-help")).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByText(error.detail!)).toBeTruthy();
  });
});
