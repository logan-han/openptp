import { describe, expect, it } from "vitest";

import { PRIORITY_NEARBY, PRIORITY_VISIBLE, ThumbQueue } from "./thumbQueue";

describe("ThumbQueue", () => {
  it("runs at most maxConcurrent loads at once", () => {
    const q = new ThumbQueue(3);
    const started: number[] = [];
    const tickets = [0, 1, 2, 3, 4].map((i) => q.request(PRIORITY_VISIBLE, () => started.push(i)));
    expect(started).toEqual([0, 1, 2]);
    expect(q.activeCount).toBe(3);
    expect(q.queuedCount).toBe(2);
    tickets[1].release();
    expect(started).toEqual([0, 1, 2, 3]);
    tickets[0].release();
    expect(started).toEqual([0, 1, 2, 3, 4]);
  });

  it("serves visible tiles before nearby ones, oldest first within a priority", () => {
    const q = new ThumbQueue(1);
    const started: string[] = [];
    const blocker = q.request(PRIORITY_VISIBLE, () => started.push("blocker"));
    q.request(PRIORITY_NEARBY, () => started.push("near-1"));
    q.request(PRIORITY_VISIBLE, () => started.push("visible-1"));
    q.request(PRIORITY_VISIBLE, () => started.push("visible-2"));
    blocker.release();
    expect(started).toEqual(["blocker", "visible-1"]);
  });

  it("re-prioritises a queued request when its tile scrolls into view", () => {
    const q = new ThumbQueue(1);
    const started: string[] = [];
    const blocker = q.request(PRIORITY_VISIBLE, () => started.push("blocker"));
    q.request(PRIORITY_NEARBY, () => started.push("a"));
    const b = q.request(PRIORITY_NEARBY, () => started.push("b"));
    b.setPriority(PRIORITY_VISIBLE);
    blocker.release();
    expect(started).toEqual(["blocker", "b"]);
  });

  it("drops queued requests whose tile went away", () => {
    const q = new ThumbQueue(1);
    const started: string[] = [];
    const blocker = q.request(PRIORITY_VISIBLE, () => started.push("blocker"));
    const gone = q.request(PRIORITY_VISIBLE, () => started.push("gone"));
    q.request(PRIORITY_VISIBLE, () => started.push("kept"));
    gone.release();
    expect(q.queuedCount).toBe(1);
    blocker.release();
    expect(started).toEqual(["blocker", "kept"]);
  });

  it("treats release as idempotent", () => {
    const q = new ThumbQueue(2);
    const t = q.request(PRIORITY_VISIBLE, () => undefined);
    t.release();
    t.release();
    expect(q.activeCount).toBe(0);
    q.request(PRIORITY_VISIBLE, () => undefined);
    q.request(PRIORITY_VISIBLE, () => undefined);
    expect(q.activeCount).toBe(2);
  });

  it("survives a start callback that throws", () => {
    const q = new ThumbQueue(1);
    q.request(PRIORITY_VISIBLE, () => {
      throw new Error("tile broke");
    });
    const started: string[] = [];
    q.request(PRIORITY_VISIBLE, () => started.push("next"));
    expect(started).toEqual(["next"]);
  });

  it("forgets the oldest URLs beyond its memory cap", () => {
    const q = new ThumbQueue(3, 2);
    q.markLoaded("a");
    q.markLoaded("b");
    q.markLoaded("a");
    q.markLoaded("c");
    expect(q.isLoaded("b")).toBe(false);
    expect(q.isLoaded("a")).toBe(true);
    expect(q.isLoaded("c")).toBe(true);
  });

  it("remembers loaded and failed URLs until reset", () => {
    const q = new ThumbQueue();
    q.markLoaded("a");
    q.markFailed("b");
    expect(q.isLoaded("a")).toBe(true);
    expect(q.hasFailed("b")).toBe(true);
    q.markLoaded("b");
    expect(q.hasFailed("b")).toBe(false);
    q.reset();
    expect(q.isLoaded("a")).toBe(false);
  });
});
