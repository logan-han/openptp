import { afterEach, describe, expect, it, vi } from "vitest";

import { Run, describeError, recordProblems, startSelftestIfEnabled, withTimeout, type SelftestReport } from "./selftest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));

function noProblems() {
  return { errors: [] as string[], warnings: [] as string[] };
}

afterEach(() => {
  vi.useRealTimers();
  invoke.mockReset();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe("self-test steps", () => {
  it("records passing and failing steps with their details", async () => {
    const sent: SelftestReport[] = [];
    const run = new Run(noProblems(), 1000, async (report) => {
      sent.push(report);
    });
    expect(
      await run.step("connect", async (d) => {
        d.model = "OpenPTP Demo Camera";
      }),
    ).toBe(true);
    expect(
      await run.step("load", async (d) => {
        d.items = 0;
        throw { kind: "notConnected", message: "No camera is connected.", detail: "session 7" };
      }),
    ).toBe(false);

    const report = run.report();
    expect(report.ok).toBe(false);
    expect(report.running).toBeNull();
    expect(report.steps.map((s) => [s.name, s.ok, s.error])).toEqual([
      ["connect", true, null],
      ["load", false, "notConnected: No camera is connected. (session 7)"],
    ]);
    expect(report.steps[0].details).toEqual({ model: "OpenPTP Demo Camera" });
    // Details gathered before a failure are kept.
    expect(report.steps[1].details).toEqual({ items: 0 });
    // The watchdog's copy says which step was running.
    expect(sent.map((r) => r.running)).toEqual(["connect", "load"]);
    expect(sent[1].steps).toHaveLength(1);
  });

  it("passes only when every step passed", async () => {
    const run = new Run(noProblems(), 1000, async () => undefined);
    expect(run.report().ok).toBe(false);
    await run.step("one", async () => undefined);
    await run.step("two", async () => undefined);
    expect(run.report().ok).toBe(true);
  });

  it("fails a step that hangs", async () => {
    vi.useFakeTimers();
    const run = new Run(noProblems(), 5000, async () => undefined);
    const result = run.step("hang", () => new Promise<void>(() => undefined));
    await vi.advanceTimersByTimeAsync(5000);
    expect(await result).toBe(false);
    expect(run.report().steps[0].error).toBe("the step didn't finish within 5 s");
  });

  it("keeps going when progress can't be sent", async () => {
    const run = new Run(noProblems(), 1000, () => Promise.reject(new Error("no IPC")));
    expect(await run.step("one", async () => undefined)).toBe(true);
  });

  it("carries the problems seen in the page", async () => {
    const problems = { errors: ["error: boom (app.js:1:2)"], warnings: [] as string[] };
    const run = new Run(problems, 1000, async () => undefined);
    problems.errors.push("unhandled rejection: nope");
    problems.warnings.push("IPC custom protocol failed");
    expect(run.report().windowErrors).toEqual(["error: boom (app.js:1:2)", "unhandled rejection: nope"]);
    expect(run.report().consoleWarnings).toEqual(["IPC custom protocol failed"]);
  });
});

describe("recordProblems", () => {
  it("records errors, rejections, CSP violations and console output until stopped", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const recorder = recordProblems();
    window.dispatchEvent(new ErrorEvent("error", { message: "boom", filename: "app.js", lineno: 3, colno: 9 }));
    const rejection = new Event("unhandledrejection") as Event & { reason: unknown };
    rejection.reason = { kind: "io", message: "Couldn't save.", detail: null };
    window.dispatchEvent(rejection);
    const violation = new Event("securitypolicyviolation") as Event & { effectiveDirective: string; blockedURI: string };
    violation.effectiveDirective = "img-src";
    violation.blockedURI = "https://example.com/x.jpg";
    document.dispatchEvent(violation);
    console.error("OpenPTP UI error", new Error("render failed"));
    console.warn("IPC custom protocol failed");
    recorder.stop();
    console.error("after stopping");
    window.dispatchEvent(new ErrorEvent("error", { message: "late" }));

    expect(recorder.problems.errors).toEqual([
      "error: boom (app.js:3:9)",
      "unhandled rejection: io: Couldn't save.",
      "CSP: img-src blocked https://example.com/x.jpg",
      "console.error: OpenPTP UI error render failed",
    ]);
    expect(recorder.problems.warnings).toEqual(["IPC custom protocol failed"]);
    expect(error).toHaveBeenCalledTimes(2);
    expect(warn).toHaveBeenCalledTimes(1);
    error.mockRestore();
    warn.mockRestore();
  });
});

describe("describeError", () => {
  it("reads API errors, errors and anything else", () => {
    expect(describeError({ kind: "io", message: "Couldn't save.", detail: null })).toBe("io: Couldn't save.");
    expect(describeError(new Error("the body isn't a JPEG"))).toBe("the body isn't a JPEG");
    expect(describeError("plain")).toBe("plain");
    expect(describeError(undefined)).toBe("undefined");
  });
});

describe("withTimeout", () => {
  it("settles with the work when it's quick enough", async () => {
    await expect(withTimeout(Promise.resolve(3), 100, "slow")).resolves.toBe(3);
    await expect(withTimeout(Promise.reject(new Error("broken")), 100, "slow")).rejects.toThrow("broken");
  });

  it("rejects with the message when the work is too slow", async () => {
    vi.useFakeTimers();
    const slow = withTimeout(new Promise(() => undefined), 100, "too slow");
    const settled = expect(slow).rejects.toThrow("too slow");
    await vi.advanceTimersByTimeAsync(100);
    await settled;
  });
});

describe("startSelftestIfEnabled", () => {
  it("does nothing outside Tauri", () => {
    startSelftestIfEnabled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("stops after asking when the self-test is off", async () => {
    (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
    invoke.mockResolvedValue({ enabled: false, destinationDir: null });
    startSelftestIfEnabled();
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith("selftest_config"));
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
