// Priority queue for thumbnail loads. The camera answers one PTP transaction at a time, so a
// grid that fired 200 <img> requests at once would starve everything else (a running
// transfer, the preview the user just opened). Tiles ask the queue for a slot, set their
// <img> src when granted, and release the slot when the image loads or fails, or when the
// tile scrolls away (a queued request is then dropped without ever reaching the camera).

/** Lower numbers load first. */
export const PRIORITY_VISIBLE = 0;
export const PRIORITY_NEARBY = 1;

export interface ThumbTicket {
  /** Change priority (a tile scrolled into or out of view). */
  setPriority(priority: number): void;
  /** Loaded, failed or no longer needed. Frees the slot or drops the queued request. Idempotent. */
  release(): void;
}

interface Pending {
  seq: number;
  priority: number;
  start: () => void;
  state: "queued" | "active" | "done";
}

export class ThumbQueue {
  private readonly queued = new Set<Pending>();
  private active = 0;
  private seq = 0;
  private readonly loaded = new Set<string>();
  private readonly failed = new Set<string>();

  /**
   * @param maxConcurrent loads in flight at once.
   * @param maxRemembered loaded/failed URLs kept (oldest forgotten first); URLs change with every
   *   camera session, so without a cap a long day of reconnects would only ever grow the sets.
   */
  constructor(
    readonly maxConcurrent = 3,
    private readonly maxRemembered = 6000,
  ) {}

  /** URLs that already loaded once can be shown straight away (the webview has them cached). */
  isLoaded(url: string): boolean {
    return this.loaded.has(url);
  }

  hasFailed(url: string): boolean {
    return this.failed.has(url);
  }

  markLoaded(url: string): void {
    this.failed.delete(url);
    this.remember(this.loaded, url);
  }

  markFailed(url: string): void {
    this.remember(this.failed, url);
  }

  private remember(set: Set<string>, url: string): void {
    set.delete(url);
    set.add(url);
    while (set.size > this.maxRemembered) {
      const oldest = set.values().next().value;
      if (oldest === undefined) break;
      set.delete(oldest);
    }
  }

  /** Forget everything (new camera session: URLs change anyway). */
  reset(): void {
    this.loaded.clear();
    this.failed.clear();
  }

  get activeCount(): number {
    return this.active;
  }

  get queuedCount(): number {
    return this.queued.size;
  }

  /** Ask for a slot. `start` runs (synchronously or later) once the request may load. */
  request(priority: number, start: () => void): ThumbTicket {
    const entry: Pending = { seq: this.seq++, priority, start, state: "queued" };
    this.queued.add(entry);
    this.pump();
    return {
      setPriority: (p: number) => {
        if (entry.state === "queued" && entry.priority !== p) {
          entry.priority = p;
          this.pump();
        }
      },
      release: () => {
        if (entry.state === "queued") {
          this.queued.delete(entry);
        } else if (entry.state === "active") {
          this.active -= 1;
        }
        const wasActive = entry.state === "active";
        entry.state = "done";
        if (wasActive) this.pump();
      },
    };
  }

  private next(): Pending | null {
    let best: Pending | null = null;
    for (const e of this.queued) {
      if (!best || e.priority < best.priority || (e.priority === best.priority && e.seq < best.seq)) best = e;
    }
    return best;
  }

  private pump(): void {
    while (this.active < this.maxConcurrent) {
      const e = this.next();
      if (!e) return;
      this.queued.delete(e);
      e.state = "active";
      this.active += 1;
      try {
        e.start();
      } catch {
        // A broken tile must not wedge the queue.
        e.state = "done";
        this.active -= 1;
      }
    }
  }
}

/** The app-wide queue: at most 3 thumbnails in flight. */
export const thumbQueue = new ThumbQueue(3);
