/**
 * End-to-end self-test of the real app: `OPENPTP_SELFTEST=<report.json> openptp`.
 *
 * When the Rust side runs in self-test mode (`src-tauri/src/selftest.rs`), this drives the real
 * `api` object against the demo camera once the UI has rendered: real commands over IPC, real
 * channels, and `openptp://` media URLs loaded into `<img>` elements and fetched, which checks the
 * media scheme, the CSP and CORS in the webview the app ships with. A last pass goes through the
 * UI itself (connect, grid, viewer, disconnect). Playwright can't do any of this: it runs the UI
 * against the mock backend in a plain browser. Everything happens in a temporary folder the Rust
 * side chose. The report goes to `selftest_finish`, which writes it and quits.
 */
import { invoke } from "@tauri-apps/api/core";

import { PREVIEW_MAX_EDGE, fullSrc, primaryFile, previewSrc, thumbnailSrc } from "./components/preview/media";
import { api, isTauri } from "./lib/api";
import { isApiError } from "./lib/errors";
import { actions, appStore } from "./store";
import {
  DEMO_CAMERA_ID,
  type CameraDetails,
  type CameraFile,
  type Catalog,
  type CatalogProgress,
  type ItemMetadata,
  type PhotoItem,
  type Settings,
  type TransferEvent,
  type TransferOutcome,
  type TransferRequest,
} from "./lib/types";

/** How long the real UI renders on its own before the self-test starts. */
const UI_SETTLE_MS = 1500;
/** A step that takes longer than this fails, so a hang names the step that hung. */
const STEP_TIMEOUT_MS = 60_000;
const IMAGE_TIMEOUT_MS = 30_000;
const TRANSFER_TIMEOUT_MS = 50_000;
/** How long the UI may take to show what a step waits for. */
const UI_TIMEOUT_MS = 20_000;
/** Long edge of grid thumbnails (`THUMB_MAX_EDGE` in openptp-core). */
const THUMB_MAX_EDGE = 320;
const PART_SUFFIX = ".openptp-part";
/** Tauri delivers channel messages this big (JSON) with a fetch rather than a script. */
const LARGE_CHANNEL_MESSAGE = 8192;

/** What `selftest_config` answers. */
interface SelftestConfig {
  enabled: boolean;
  destinationDir: string | null;
}

/** A file found by `selftest_files`. */
interface ListedFile {
  path: string;
  size: number;
  width: number | null;
  height: number | null;
}

type Details = Record<string, unknown>;

export interface StepResult {
  name: string;
  ok: boolean;
  durationMs: number;
  error: string | null;
  details: Details;
}

export interface SelftestReport {
  ok: boolean;
  startedAt: string;
  durationMs: number;
  userAgent: string;
  origin: string;
  /** The step in progress, in reports sent before the end. */
  running: string | null;
  steps: StepResult[];
  /** Script errors, unhandled rejections, CSP violations and console errors: any fails the run. */
  windowErrors: string[];
  /** Console warnings, for information. */
  consoleWarnings: string[];
}

/** What went wrong in the page while the self-test ran. */
export interface Problems {
  errors: string[];
  warnings: string[];
}

/**
 * Start the self-test when the Rust side runs in self-test mode. Does nothing outside Tauri or
 * in a normal run. Problems in the page are recorded from the start, so the report also covers
 * the UI's own startup.
 */
export function startSelftestIfEnabled(): void {
  if (!isTauri()) return;
  const recorder = recordProblems();
  void (async () => {
    let config: SelftestConfig;
    try {
      config = await invoke<SelftestConfig>("selftest_config");
    } catch {
      recorder.stop();
      return;
    }
    if (!config.enabled || !config.destinationDir) {
      recorder.stop();
      return;
    }
    // The self-test drives the backend itself, on the demo camera only. The backend lists no
    // cameras and refuses any other in this mode; the UI must not try one either.
    actions.stopAutoConnect();
    await sleep(UI_SETTLE_MS);
    let report: SelftestReport | { ok: false; error: string; windowErrors: string[] };
    try {
      report = await runSelftest(config.destinationDir, recorder.problems);
    } catch (err) {
      report = {
        ok: false,
        error: `The self-test itself failed: ${describeError(err)}`,
        windowErrors: recorder.problems.errors,
      };
    }
    await invoke("selftest_finish", { report });
  })();
}

// -----------------------------------------------------------------------------------------------
// The steps
// -----------------------------------------------------------------------------------------------

/** What later steps need from earlier ones. */
interface Context {
  destination: string;
  /** The self-test's temporary folder (the destination's parent). */
  root: string;
  camera?: CameraDetails;
  catalog?: Catalog;
  /** A landscape JPEG on internal memory (not square, so turns show): media and crop. */
  jpeg?: PhotoItem;
  /** Its displayed size, from its metadata. */
  jpegSize?: Size;
  /** A JPEG stored on its side that is upright as a portrait. */
  portrait?: PhotoItem;
  /** A shot with a RAW file and no JPEG. */
  rawOnly?: PhotoItem;
}

interface Size {
  width: number;
  height: number;
}

export async function runSelftest(destination: string, problems: Problems): Promise<SelftestReport> {
  const run = new Run(problems);
  const ctx: Context = { destination, root: parentDir(destination) };

  await run.step("ui-rendered", async (d) => {
    const root = document.getElementById("root");
    d.screen = document.querySelector("[data-testid='connect-screen']") ? "connect" : "other";
    d.title = document.title;
    check(root && root.childElementCount > 0, "the React UI didn't render anything into #root");
  });

  await run.step("list-cameras", async (d) => {
    const cameras = await api.listCameras();
    d.count = cameras.length;
    d.cameras = cameras.map((c) => `${c.model} (${c.id})`);
    check(Array.isArray(cameras), "listCameras didn't return a list");
    check(
      cameras.every((c) => !c.isDemo),
      "listCameras lists the demo camera, which the UI offers on its own",
    );
    // Whatever is plugged in, a self-test only ever sees the demo camera.
    check(cameras.length === 0, `the self-test lists real cameras: ${String(d.cameras)}`);
  });

  await run.step("capabilities", async (d) => {
    // The window may only listen to events, drag and maximise itself, open the folder picker,
    // update OpenPTP and restart it (src-tauri/capabilities/default.json). The rest of Tauri's
    // own commands, which the UI never uses, must be refused. Quitting is one of them: were it
    // allowed, the exit status 3 would fail the run.
    const probes: [string, Record<string, unknown>][] = [
      ["plugin:event|emit", { event: "openptp-selftest", payload: null }],
      ["plugin:app|version", {}],
      ["plugin:path|resolve_directory", { directory: 1 }],
      ["plugin:menu|new", { kind: "Menu", options: {} }],
      ["plugin:webview|get_all_webviews", {}],
      ["plugin:process|exit", { code: 3 }],
    ];
    const answers: Record<string, string> = {};
    for (const [command, args] of probes) {
      try {
        await invoke(command, args);
        answers[command] = "allowed";
      } catch (err) {
        answers[command] = describeError(err);
      }
    }
    d.answers = answers;
    const allowed = Object.entries(answers).filter(([, answer]) => !/not allowed/i.test(answer));
    check(allowed.length === 0, `not refused: ${allowed.map(([command, answer]) => `${command} (${answer})`).join(", ")}`);
  });

  await run.step("updates-off", async (d) => {
    // A self-test never checks for or installs an update: the updater isn't even running, and
    // the UI didn't ask it anything.
    const info = await api.appInfo();
    d.version = info.version;
    d.package = info.package;
    d.updatesOff = info.updatesOff;
    check(/^\d+\.\d+\.\d+/.test(info.version), `app_info gave an odd version: ${info.version}`);
    check(info.updatesOff === "selfTest", `updates should be off for the self-test, not ${String(info.updatesOff)}`);
    let answer = "answered";
    try {
      await invoke("plugin:updater|check", {});
    } catch (err) {
      answer = describeError(err);
    }
    d.updaterCheck = answer;
    check(/not found/i.test(answer), `the updater plugin is running: ${answer}`);
    const update = appStore.getState().update;
    d.ui = { check: update.check, install: update.install, available: update.available?.version ?? null };
    check(update.check === "idle" && update.install === "idle" && !update.available, "the UI checked for updates");
  });

  await run.step("event-listeners", async (d) => {
    // The UI subscribes at startup and ignores failures, so check that both events can be heard.
    const unlistenCameras = await api.onCamerasChanged(() => undefined);
    const unlistenGone = await api.onCameraDisconnected(() => undefined);
    unlistenCameras();
    unlistenGone();
    d.events = ["cameras-changed", "camera-disconnected"];
  });

  await run.step("local-storage", async (d) => {
    // The daily update check and the viewer's info panel remember their state in localStorage,
    // which a custom-scheme page may not be given.
    const key = "openptp.selftest";
    const value = `${Date.now()}`;
    localStorage.setItem(key, value);
    d.readBack = localStorage.getItem(key) === value;
    localStorage.removeItem(key);
    check(d.readBack, "localStorage didn't keep a value");
  });

  await run.step("connect-demo", async (d) => {
    const camera = await api.connectCamera(DEMO_CAMERA_ID, false);
    ctx.camera = camera;
    d.model = camera.summary.model;
    d.session = camera.session;
    d.storages = camera.storages.map((s) => `${s.label} (${s.kind}, ${s.isMedia ? "media" : "not media"})`);
    d.canDelete = camera.capabilities.canDelete;
    check(camera.summary.isDemo, "the demo camera doesn't say it's the demo camera");
    check(camera.session > 0, `the session number is ${camera.session}`);
    check(camera.storages.filter((s) => s.isMedia).length >= 2, "the demo camera should have two media storages");
    check(camera.capabilities.canDelete, "the demo camera should be able to delete");
  });

  await run.step("other-cameras-refused", async (d) => {
    const demo = need(ctx.camera, "connect-demo");
    let refusal: unknown = null;
    try {
      await api.connectCamera("usb-ffffffff", false);
    } catch (err) {
      refusal = err;
    }
    d.refusal = refusal === null ? null : describeError(refusal);
    check(isApiError(refusal) && refusal.kind === "invalidInput", `connecting to another camera wasn't refused: ${String(d.refusal)}`);
    // Refused before anything was closed: the demo camera is still the connection.
    const now = await stillOnDemo(ctx);
    d.session = now.session;
    check(now.session === demo.session, `the session changed from ${demo.session} to ${now.session}`);
  });

  await run.step("load-catalog", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const progress: CatalogProgress[] = [];
    const catalog = await api.loadCatalog([], (p) => progress.push(p));
    const streamed = () => new Set(progress.flatMap((p) => (Array.isArray(p.newItems) ? p.newItems.map((i) => i.id) : [])));
    // Channel messages and the command's answer travel separately; give stragglers a moment.
    await waitFor(() => progress.length > 0 && streamed().size >= catalog.items.length, 2000);
    ctx.catalog = catalog;
    d.items = catalog.items.length;
    d.files = catalog.fileCount;
    d.storages = catalog.storages.length;
    d.progressEvents = progress.length;
    d.streamedItems = streamed().size;
    d.fromCache = progress.some((p) => p.fromCache);
    const last = progress.at(-1);
    d.lastProgress = last ? { ...last, newItems: last.newItems?.length } : null;
    check(catalog.session === camera.session, `the catalogue is for session ${catalog.session}, not ${camera.session}`);
    check(catalog.items.length > 0, "the demo camera's catalogue is empty");
    check(
      catalog.fileCount === catalog.items.reduce((n, i) => n + i.files.length, 0),
      "fileCount doesn't match the files of the items",
    );
    check(progress.length > 0, "no progress arrived on the channel");
    const malformed = progress.find(
      (p) =>
        !(p.total === null || typeof p.total === "number") ||
        !Array.isArray(p.newItems) ||
        !Array.isArray(p.copied) ||
        typeof p.fromCache !== "boolean",
    );
    check(malformed === undefined, `a progress message lacks the streaming fields: ${JSON.stringify(malformed ?? null).slice(0, 200)}`);
    // Every shot streamed in before the answer, as the answer has it (the demo camera's pairs
    // are next to each other, so none is sent in halves).
    const ids = streamed();
    const missing = catalog.items.filter((i) => !ids.has(i.id)).map((i) => i.baseName);
    check(missing.length === 0, `shots the progress channel never sent: ${missing.slice(0, 5).join(", ")}`);
    check(ids.size === catalog.items.length, `the progress channel sent ${ids.size} shots for ${catalog.items.length} in the catalogue`);
  });

  await run.step("item-metadata", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const catalog = need(ctx.catalog, "load-catalog");
    const candidates = plainJpegs(catalog).filter((i) => i.storageId === internalStorage(camera));
    check(candidates.length > 0, "the catalogue has no plain JPEG on internal memory");
    let first: ItemMetadata | null = null;
    for (const item of candidates) {
      const meta = await api.itemMetadata(item.primary);
      first ??= meta;
      check(meta.file.handle === item.primary, "the metadata is for another file");
      const width = meta.cropSourceWidth ?? 0;
      const height = meta.cropSourceHeight ?? 0;
      if (width > height && height > 0) {
        ctx.jpeg = item;
        ctx.jpegSize = { width, height };
        break;
      }
    }
    check(first, "no metadata");
    d.file = first.file.filename;
    d.exif = first.exif;
    d.cropSource = `${first.cropSourceWidth}x${first.cropSourceHeight}`;
    check(first.exif, "the JPEG has no EXIF summary");
    // Whatever the demo photos are tagged with, the tags must come through.
    check(first.exif.make?.trim(), `EXIF make ${String(first.exif.make)}`);
    check(first.exif.model?.trim(), `EXIF model ${String(first.exif.model)}`);
    check(first.exif.iso && first.exif.fNumber && first.exif.exposureTime, "EXIF exposure values are missing");
    check(first.exif.capturedAt, "EXIF capture time is missing");
    check(first.cropSourceWidth && first.cropSourceHeight, "the crop source size is unknown");
    check(ctx.jpeg && ctx.jpegSize, "no plain landscape JPEG on internal memory");
    d.landscape = `${primaryFile(ctx.jpeg)?.filename} ${ctx.jpegSize.width}x${ctx.jpegSize.height}`;
  });

  await run.step("thumbnail-img", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const jpeg = need(ctx.jpeg, "item-metadata");
    const source = need(ctx.jpegSize, "item-metadata");
    const url = thumbnailSrc(camera.session, jpeg);
    d.url = url;
    const size = await loadImage(url);
    Object.assign(d, size);
    check(
      Math.max(size.width, size.height) <= THUMB_MAX_EDGE,
      `the thumbnail is ${size.width}x${size.height}, bigger than ${THUMB_MAX_EDGE} px`,
    );
    check(Math.max(size.width, size.height) >= 64, `the thumbnail is only ${size.width}x${size.height}`);
    check(sameAspect(size, source), `the thumbnail is ${size.width}x${size.height}, the photo ${source.width}x${source.height}`);
  });

  await run.step("preview-img", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const jpeg = need(ctx.jpeg, "item-metadata");
    const source = need(ctx.jpegSize, "item-metadata");
    const url = previewSrc(camera.session, jpeg);
    d.url = url;
    const size = await loadImage(url);
    Object.assign(d, size);
    const expected = fitWithin(source, PREVIEW_MAX_EDGE);
    check(
      Math.abs(size.width - expected.width) <= 1 && Math.abs(size.height - expected.height) <= 1,
      `the preview is ${size.width}x${size.height}, expected ${expected.width}x${expected.height}`,
    );
  });

  await run.step("preview-portrait-upright", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const catalog = need(ctx.catalog, "load-catalog");
    // A photo stored on its side (EXIF orientation 5 to 8) that is upright as a portrait.
    let portrait: PhotoItem | undefined;
    for (const item of catalog.items.filter((i) => i.kind === "photo" && i.hasJpeg)) {
      const meta = await api.itemMetadata(item.primary);
      const orientation = meta.exif?.orientation ?? 1;
      if (orientation >= 5 && orientation <= 8 && (meta.cropSourceHeight ?? 0) > (meta.cropSourceWidth ?? 0)) {
        portrait = item;
        d.orientation = orientation;
        break;
      }
    }
    check(portrait, "the demo camera has no portrait photo stored on its side (EXIF orientation 5 to 8)");
    ctx.portrait = portrait;
    d.photo = portrait.baseName;
    const thumb = await loadImage(thumbnailSrc(camera.session, portrait));
    const preview = await loadImage(previewSrc(camera.session, portrait));
    d.thumb = `${thumb.width}x${thumb.height}`;
    d.preview = `${preview.width}x${preview.height}`;
    check(thumb.height > thumb.width, `the portrait thumbnail is ${d.thumb}, not upright`);
    check(preview.height > preview.width, `the portrait preview is ${d.preview}, not upright`);
  });

  await run.step("preview-raw-only", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const catalog = need(ctx.catalog, "load-catalog");
    const raw = catalog.items.find((i) => i.kind === "photo" && i.hasRaw && !i.hasJpeg);
    check(raw, "the demo camera has no RAW-only shot");
    ctx.rawOnly = raw;
    d.file = primaryFile(raw)?.filename;
    const thumb = await loadImage(thumbnailSrc(camera.session, raw));
    const preview = await loadImage(previewSrc(camera.session, raw));
    d.thumb = `${thumb.width}x${thumb.height}`;
    d.preview = `${preview.width}x${preview.height}`;
    check(Math.max(thumb.width, thumb.height) <= THUMB_MAX_EDGE, `the thumbnail is ${d.thumb}`);
    check(Math.max(preview.width, preview.height) >= 1000, `the DNG's preview is only ${d.preview}`);
    check(sameAspect(thumb, preview), `the thumbnail (${d.thumb}) and the preview (${d.preview}) have different shapes`);
  });

  await run.step("full-size-img", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    // What 100% zoom shows is the stored picture, which the webview itself has to turn upright.
    for (const item of [
      need(ctx.jpeg, "item-metadata"),
      need(ctx.portrait, "preview-portrait-upright"),
      need(ctx.rawOnly, "preview-raw-only"),
    ]) {
      const meta = await api.itemMetadata(item.primary);
      const size = await loadImage(fullSrc(camera.session, item));
      const shown = `${size.width}x${size.height}`;
      const expected = `${meta.cropSourceWidth}x${meta.cropSourceHeight}`;
      d[item.baseName] = shown;
      check(shown === expected, `${item.baseName} is ${shown} at full size, expected ${expected}`);
    }
  });

  await run.step("fetch-thumbnail", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const jpeg = need(ctx.jpeg, "item-metadata");
    const url = api.thumbnailUrl(camera.session, jpeg.primary, "selftest-fetch");
    const response = await fetch(url, { cache: "no-store" });
    const body = new Uint8Array(await response.arrayBuffer());
    d.url = url;
    d.status = response.status;
    d.contentType = response.headers.get("content-type");
    d.cacheControl = response.headers.get("cache-control");
    d.bytes = body.length;
    check(response.status === 200, `status ${response.status}`);
    check(d.contentType === "image/jpeg", `content type ${String(d.contentType)}`);
    check(body.length > 100 && body[0] === 0xff && body[1] === 0xd8, "the body isn't a JPEG");
  });

  await run.step("fetch-missing-404", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const url = api.thumbnailUrl(camera.session, 0xfffffff0, "selftest-missing");
    const response = await fetch(url, { cache: "no-store" });
    d.status = response.status;
    d.contentType = response.headers.get("content-type");
    const body = await response.text();
    d.body = body;
    check(response.status === 404, `status ${response.status}, expected 404`);
    // The viewer asks why a preview failed this way, and shows a 404's sentence.
    const problem = await api.mediaProblem(url);
    d.problem = problem;
    check(
      problem !== null && problem.status === 404 && problem.message !== "" && problem.message === body.trim(),
      `the backend's reason came back as ${JSON.stringify(problem)}`,
    );
  });

  await run.step("copy-two-items", async (d) => {
    const catalog = need(ctx.catalog, "load-catalog");
    const pair = pairs(catalog)[0];
    const single = plainJpegs(catalog).find((i) => i.id !== ctx.jpeg?.id);
    check(pair && single, "the catalogue lacks a RAW+JPEG pair and a second plain JPEG");
    const files = [...pair.files, ...single.files];
    const dir = `${ctx.destination}/copy`;
    d.items = [pair.baseName, single.baseName];
    const { outcome, counts } = await transfer({
      handles: files.map((f) => f.handle),
      mode: "copy",
      destinationDir: dir,
      layout: "flat",
      conflict: "rename",
      ignoreFreeSpace: false,
    });
    Object.assign(d, summary(outcome), { events: counts });
    check(outcome.copied === files.length, `copied ${outcome.copied} of ${files.length} files`);
    check(outcome.failed === 0 && !outcome.cancelled, "the copy didn't go cleanly");
    check(counts.started === 1 && counts.progress > 0, "no started or progress events");
    check(counts.fileDone === files.length, `${counts.fileDone} fileDone events for ${files.length} files`);
    const listed = await listFiles(dir);
    d.listed = listed.map((f) => f.path);
    expectCopies(listed, files);
    // They are marked from now on, and nothing else is.
    check(catalog.copied.length === 0, "a new demo camera already has copied photos");
    const reloaded = await api.loadCatalog([], () => undefined);
    d.copied = reloaded.copied.length;
    check(
      sameSet(reloaded.copied, files.map((f) => f.handle)),
      `the catalogue says ${JSON.stringify(reloaded.copied)} were copied, expected ${JSON.stringify(files.map((f) => f.handle))}`,
    );
  });

  await run.step("large-finished-event", async (d) => {
    // Channel messages of 8 KiB or more reach the page by a fetch instead of a script, as the
    // finished event of a big transfer does. Long folder names make this one that big.
    const catalog = need(ctx.catalog, "load-catalog");
    const files = catalog.items.flatMap((i) => i.files);
    const dir = `${ctx.destination}/large/${"a".repeat(200)}/${"b".repeat(200)}`;
    let finishedBytes = 0;
    const { outcome } = await transfer(
      { handles: files.map((f) => f.handle), mode: "copy", destinationDir: dir, layout: "flat", conflict: "rename", ignoreFreeSpace: false },
      (e) => {
        if (e.type === "finished") finishedBytes = JSON.stringify(e).length;
      },
    );
    d.files = files.length;
    d.finishedEventBytes = finishedBytes;
    d.copied = outcome.copied;
    d.failures = outcome.failures.map((f) => `${f.filename}: ${f.kind}: ${f.message}`);
    check(finishedBytes >= LARGE_CHANNEL_MESSAGE, `the finished event is only ${finishedBytes} bytes`);
    check(outcome.copied === files.length, `copied ${outcome.copied} of ${files.length} files`);
    check(outcome.savedPaths.length === files.length, `${outcome.savedPaths.length} saved paths for ${files.length} files`);
  });

  await run.step("move-one-item", async (d) => {
    const camera = await stillOnDemo(ctx);
    const catalog = need(ctx.catalog, "load-catalog");
    const pair = pairs(catalog)[1];
    check(pair, "the catalogue lacks a second RAW+JPEG pair");
    const handles = pair.files.map((f) => f.handle);
    d.item = pair.baseName;
    const { outcome } = await transfer({
      handles,
      mode: "move",
      destinationDir: `${ctx.destination}/move`,
      layout: "flat",
      conflict: "rename",
      ignoreFreeSpace: false,
    });
    Object.assign(d, summary(outcome));
    check(outcome.moved === handles.length, `moved ${outcome.moved} of ${handles.length} files`);
    check(
      sameSet(outcome.removedHandles, handles),
      `removedHandles ${JSON.stringify(outcome.removedHandles)}, expected ${JSON.stringify(handles)}`,
    );
    const listed = await listFiles(`${ctx.destination}/move`);
    expectCopies(listed, pair.files);
    // The camera has let go of them: a fresh catalogue lacks them and their media URLs 404.
    const reloaded = await api.loadCatalog([], () => undefined);
    checkSession(reloaded, camera);
    ctx.catalog = reloaded;
    const still = reloaded.items.flatMap((i) => i.files).filter((f) => handles.includes(f.handle));
    check(still.length === 0, `the camera still lists ${still.map((f) => f.filename).join(", ")}`);
    const status = await fetchStatus(api.thumbnailUrl(camera.session, pair.primary, "selftest-moved"));
    d.movedThumbnailStatus = status;
    check(status === 404, `the moved photo's thumbnail answers ${status}, expected 404`);
  });

  await run.step("delete-one-file", async (d) => {
    const camera = await stillOnDemo(ctx);
    const catalog = need(ctx.catalog, "load-catalog");
    checkSession(catalog, camera);
    const victim = plainJpegs(catalog).find((i) => i.storageId !== internalStorage(camera));
    check(victim, "the catalogue has no plain JPEG on the SD card");
    const handle = victim.primary;
    d.file = primaryFile(victim)?.filename;
    const outcome = await api.deleteFiles([handle]);
    d.deleted = outcome.deleted;
    d.failed = outcome.failed;
    check(sameSet(outcome.deleted, [handle]) && outcome.failed.length === 0, "the file wasn't deleted cleanly");
    const reloaded = await api.loadCatalog([], () => undefined);
    checkSession(reloaded, camera);
    ctx.catalog = reloaded;
    check(!reloaded.items.some((i) => i.files.some((f) => f.handle === handle)), "the camera still lists the deleted file");
  });

  await run.step("delete-protected-refused", async (d) => {
    const camera = await stillOnDemo(ctx);
    const catalog = need(ctx.catalog, "load-catalog");
    checkSession(catalog, camera);
    const locked = catalog.items.find((i) => i.protected);
    check(locked, "the demo camera has no protected photo");
    d.file = primaryFile(locked)?.filename;
    const outcome = await api.deleteFiles([locked.primary]);
    d.deleted = outcome.deleted;
    d.failed = outcome.failed.map((f) => `${f.kind}: ${f.message}`);
    check(outcome.deleted.length === 0, "a protected file was deleted");
    check(outcome.failed[0]?.kind === "writeProtected", "the failure isn't writeProtected");
  });

  await run.step("crop-and-save", async (d) => {
    await stillOnDemo(ctx);
    const jpeg = need(ctx.jpeg, "item-metadata");
    const source = need(ctx.jpegSize, "item-metadata");
    const dir = `${ctx.destination}/crops`;
    const result = await api.cropAndSave({
      handle: jpeg.primary,
      rect: { x: 0.25, y: 0.25, width: 0.5, height: 0.5 },
      rotateQuarterTurns: 1,
      flipHorizontal: false,
      quality: 90,
      destinationDir: dir,
      fileName: null,
      deleteHandles: [],
    });
    // A quarter turn swaps the sides; the rectangle keeps half of each.
    const expected = { width: Math.round(source.height / 2), height: Math.round(source.width / 2) };
    d.source = `${source.width}x${source.height}`;
    d.result = `${result.width}x${result.height}`;
    d.expected = `${expected.width}x${expected.height}`;
    d.path = result.path;
    check(
      Math.abs(result.width - expected.width) <= 1 && Math.abs(result.height - expected.height) <= 1,
      `the crop is ${d.result}, expected ${d.expected}`,
    );
    check(result.deleted.length === 0 && result.deleteFailures.length === 0, "the crop deleted something");
    const listed = await listFiles(dir);
    const saved = listed.find((f) => `${dir}/${f.path}` === result.path);
    d.listed = listed.map((f) => `${f.path} ${f.width}x${f.height}`);
    check(saved, `${result.path} isn't on disk`);
    check(
      saved.width === result.width && saved.height === result.height,
      `the saved file is ${saved.width}x${saved.height}, not ${d.result}`,
    );
  });

  await run.step("settings-round-trip", async (d) => {
    const before = await api.getSettings();
    const wanted: Settings = {
      ...before,
      thumbnailSize: before.thumbnailSize === 200 ? 240 : 200,
      cropSuffix: "_selftest",
      folderLayout: before.folderLayout === "flat" ? "byDate" : "flat",
    };
    const saved = await api.saveSettings(wanted);
    const after = await api.getSettings();
    d.saved = { thumbnailSize: saved.thumbnailSize, cropSuffix: saved.cropSuffix, folderLayout: saved.folderLayout };
    check(stableJson(saved) === stableJson(wanted), "saveSettings didn't store what it was given");
    check(stableJson(after) === stableJson(saved), "getSettings doesn't return what was saved");
  });

  await run.step("diagnostics", async (d) => {
    const diag = await api.diagnostics();
    d.appVersion = diag.appVersion;
    d.os = diag.os;
    d.arch = diag.arch;
    d.logPath = diag.logPath;
    d.cacheDir = diag.cacheDir;
    d.camera = diag.camera?.summary.model ?? null;
    d.recentLogLines = diag.recentLog.length;
    check(diag.appVersion && diag.os && diag.arch, "the version, OS or architecture is missing");
    check(diag.camera?.summary.isDemo, "diagnostics don't show the connected demo camera");
    check(diag.recentLog.length > 0, "diagnostics have no recent log lines");
    check(insideDir(diag.logPath, ctx.root), `the log is outside the self-test folder: ${String(diag.logPath)}`);
    check(insideDir(diag.cacheDir, ctx.root), `the cache is outside the self-test folder: ${String(diag.cacheDir)}`);
  });

  await run.step("cancel-transfer", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const catalog = need(ctx.catalog, "load-catalog");
    const files = catalog.items.filter((i) => i.storageId === internalStorage(camera)).flatMap((i) => i.files);
    check(files.length >= 4, `only ${files.length} files left on internal memory`);
    const dir = `${ctx.destination}/cancelled`;
    let cancelled = false;
    const { outcome, counts } = await transfer(
      { handles: files.map((f) => f.handle), mode: "copy", destinationDir: dir, layout: "flat", conflict: "rename", ignoreFreeSpace: false },
      (e) => {
        if (e.type === "fileDone" && !cancelled) {
          cancelled = true;
          void api.cancelTransfer(e.jobId);
        }
      },
    );
    Object.assign(d, summary(outcome), { files: files.length, events: counts });
    check(outcome.cancelled, "the outcome doesn't say the transfer was cancelled");
    check(outcome.copied >= 1 && outcome.copied < files.length, `copied ${outcome.copied} of ${files.length} files`);
    const listed = await listFiles(dir);
    d.listed = listed.length;
    const parts = listed.filter((f) => f.path.endsWith(PART_SUFFIX));
    check(parts.length === 0, `left behind: ${parts.map((f) => f.path).join(", ")}`);
    check(listed.length === outcome.copied, `${listed.length} files on disk, ${outcome.copied} copied`);
    expectCopies(listed, files.filter((f) => listed.some((l) => l.path === f.filename)));
  });

  await run.step("disconnect", async (d) => {
    const camera = need(ctx.camera, "connect-demo");
    const jpeg = need(ctx.jpeg, "item-metadata");
    await api.disconnectCamera();
    const details = await api.cameraDetails();
    d.cameraDetails = details;
    check(details === null, "cameraDetails still answers after disconnecting");
    const status = await fetchStatus(api.thumbnailUrl(camera.session, jpeg.primary, "selftest-disconnected"));
    d.thumbnailStatus = status;
    check(status === 503, `a thumbnail answers ${status} after disconnecting, expected 503`);
  });

  // The same backend through the React UI: the buttons, grid and viewer a person uses.
  await run.step("ui-connect-demo", async (d) => {
    const demo = need(ctx.camera, "connect-demo");
    const button = [...document.querySelectorAll<HTMLButtonElement>("[data-testid='connect-screen'] button")].find(
      (b) => b.textContent?.includes("Try the demo camera"),
    );
    check(button, "the connect screen has no demo camera button");
    button.click();
    await until(() => tiles().length > 0, UI_TIMEOUT_MS, "the grid didn't show any photos");
    d.camera = document.querySelector("[data-testid='camera-name']")?.textContent ?? null;
    d.count = document.querySelector("[data-testid='item-count']")?.textContent ?? null;
    d.tiles = tiles().length;
    check(d.camera === demo.summary.model, `the title bar shows ${String(d.camera)}, not ${demo.summary.model}`);
  });

  await run.step("ui-grid-thumbnails", async (d) => {
    const catalog = need(ctx.catalog, "load-catalog");
    const settled = (tile: HTMLElement) =>
      tile.querySelector("img.thumb-img.is-loaded") !== null || tile.querySelector("[data-testid='thumb-fallback']") !== null;
    await until(() => tiles().length > 0 && tiles().every(settled), UI_TIMEOUT_MS, "the thumbnails didn't finish loading");
    const shown = tiles();
    const images = shown.flatMap((t) => [...t.querySelectorAll<HTMLImageElement>("img.thumb-img")]);
    const fallbacks = shown.filter((t) => t.querySelector("[data-testid='thumb-fallback']")).map((t) => t.dataset.name);
    const videos = new Set(catalog.items.filter((i) => i.kind === "video").map((i) => i.baseName));
    d.tiles = shown.length;
    d.loaded = images.length;
    d.fallbacks = fallbacks;
    check(images.length > 0, "no thumbnail loaded");
    check(images.every((img) => img.naturalWidth > 0 && img.naturalHeight > 0), "a loaded thumbnail has no size");
    check(
      fallbacks.every((name) => name !== undefined && videos.has(name)),
      `no thumbnail for ${fallbacks.join(", ")}`,
    );
  });

  await run.step("ui-viewer", async (d) => {
    const catalog = need(ctx.catalog, "load-catalog");
    const photos = new Set(catalog.items.filter((i) => i.kind === "photo" && i.hasJpeg).map((i) => i.baseName));
    const tile = tiles().find((t) => t.dataset.name !== undefined && photos.has(t.dataset.name));
    check(tile, "the grid shows no JPEG photo");
    d.photo = tile.dataset.name;
    tile.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    const viewer = () => document.querySelector<HTMLElement>("[role='dialog'][aria-label='Photo viewer']");
    await until(() => viewer()?.querySelector("img.pv-preview[data-loaded]"), UI_TIMEOUT_MS, "the viewer's preview didn't load");
    const preview = viewer()?.querySelector<HTMLImageElement>("img.pv-preview");
    d.title = viewer()?.querySelector(".pv-title-name")?.textContent ?? null;
    d.preview = preview ? `${preview.naturalWidth}x${preview.naturalHeight}` : null;
    check(d.title === d.photo, `the viewer shows ${String(d.title)}, not ${d.photo}`);
    check(preview && Math.max(preview.naturalWidth, preview.naturalHeight) >= 1000, `the preview is only ${String(d.preview)}`);
    viewer()?.querySelector<HTMLButtonElement>("button[aria-label='Close']")?.click();
    await until(() => viewer() === null, UI_TIMEOUT_MS, "the viewer didn't close");
  });

  await run.step("ui-disconnect", async () => {
    const button = document.querySelector<HTMLButtonElement>("[data-testid='titlebar'] button[aria-label='Disconnect']");
    check(button, "the title bar has no Disconnect button");
    button.click();
    await until(
      () => document.querySelector("[data-testid='connect-screen']"),
      UI_TIMEOUT_MS,
      "the connect screen didn't come back",
    );
    check((await api.cameraDetails()) === null, "the camera is still connected");
  });

  await run.step("no-window-errors", async (d) => {
    d.errors = problems.errors.length;
    d.warnings = problems.warnings.length;
    check(problems.errors.length === 0, `the page reported errors: ${problems.errors.join(" | ")}`);
  });

  return run.report();
}

// -----------------------------------------------------------------------------------------------
// Running and reporting steps
// -----------------------------------------------------------------------------------------------

export class Run {
  readonly steps: StepResult[] = [];
  private running: string | null = null;
  private readonly started = performance.now();
  private readonly startedAt = new Date().toISOString();

  constructor(
    private readonly problems: Problems,
    private readonly timeoutMs = STEP_TIMEOUT_MS,
    private readonly progress: (report: SelftestReport) => Promise<unknown> = sendProgress,
  ) {}

  /** Run one step; a thrown error or a timeout fails it. Returns whether it passed. */
  async step(name: string, body: (details: Details) => Promise<void>): Promise<boolean> {
    this.running = name;
    await this.progress(this.report()).catch(() => undefined);
    const details: Details = {};
    const started = performance.now();
    let error: string | null = null;
    try {
      await withTimeout(body(details), this.timeoutMs, `the step didn't finish within ${this.timeoutMs / 1000} s`);
    } catch (err) {
      error = describeError(err);
    }
    this.steps.push({ name, ok: error === null, durationMs: Math.round(performance.now() - started), error, details });
    this.running = null;
    return error === null;
  }

  report(): SelftestReport {
    return {
      ok: this.steps.length > 0 && this.steps.every((s) => s.ok),
      startedAt: this.startedAt,
      durationMs: Math.round(performance.now() - this.started),
      userAgent: navigator.userAgent,
      origin: location.origin,
      running: this.running,
      steps: [...this.steps],
      windowErrors: [...this.problems.errors],
      consoleWarnings: [...this.problems.warnings],
    };
  }
}

function sendProgress(report: SelftestReport): Promise<unknown> {
  return invoke("selftest_progress", { report });
}

/**
 * Record script errors, unhandled rejections, CSP violations and console errors and warnings.
 * The ErrorBoundary reports a crashed view with console.error, so that counts as an error.
 */
export function recordProblems(): { problems: Problems; stop: () => void } {
  const problems: Problems = { errors: [], warnings: [] };
  const onError = (e: ErrorEvent) => {
    const where = e.filename ? ` (${e.filename}:${e.lineno}:${e.colno})` : "";
    problems.errors.push(`error: ${e.message}${where}`);
  };
  const onRejection = (e: PromiseRejectionEvent) =>
    problems.errors.push(`unhandled rejection: ${describeError(e.reason)}`);
  const onViolation = (e: SecurityPolicyViolationEvent) =>
    problems.errors.push(`CSP: ${e.effectiveDirective} blocked ${e.blockedURI || "an inline resource"}`);
  const { error, warn } = console;
  console.error = (...args: unknown[]) => {
    problems.errors.push(`console.error: ${args.map(describeError).join(" ")}`);
    error.apply(console, args);
  };
  console.warn = (...args: unknown[]) => {
    problems.warnings.push(args.map(describeError).join(" "));
    warn.apply(console, args);
  };
  window.addEventListener("error", onError);
  window.addEventListener("unhandledrejection", onRejection);
  document.addEventListener("securitypolicyviolation", onViolation);
  return {
    problems,
    stop: () => {
      window.removeEventListener("error", onError);
      window.removeEventListener("unhandledrejection", onRejection);
      document.removeEventListener("securitypolicyviolation", onViolation);
      console.error = error;
      console.warn = warn;
    },
  };
}

/** Readable text for anything a step can throw. */
export function describeError(err: unknown): string {
  if (isApiError(err)) return `${err.kind}: ${err.message}${err.detail ? ` (${err.detail})` : ""}`;
  if (err instanceof Error) return err.message;
  return String(err);
}

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

/** A value an earlier step should have produced. */
function need<T>(value: T | undefined, step: string): T {
  check(value !== undefined, `needs what "${step}" produces`);
  return value;
}

/**
 * The connection, which must still be the demo camera that "connect-demo" opened. Steps that
 * move, delete or crop call this first, so nothing of theirs can reach another camera.
 */
async function stillOnDemo(ctx: Context): Promise<CameraDetails> {
  const demo = need(ctx.camera, "connect-demo");
  const now = await api.cameraDetails();
  check(
    now !== null && now.summary.isDemo && now.session === demo.session,
    `the backend isn't on the demo camera of session ${demo.session} any more (${now ? `${now.summary.model}, session ${now.session}` : "nothing is connected"})`,
  );
  return now;
}

/** A catalogue must come from the demo camera's session. */
function checkSession(catalog: Catalog, camera: CameraDetails): void {
  check(catalog.session === camera.session, `the catalogue is for session ${catalog.session}, not the demo camera's ${camera.session}`);
}

export function withTimeout<T>(work: Promise<T>, ms: number, message: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(message)), ms);
  });
  return Promise.race([work, timeout]).finally(() => clearTimeout(timer));
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(condition: () => boolean, ms: number): Promise<void> {
  const until = performance.now() + ms;
  while (!condition() && performance.now() < until) await sleep(20);
}

/** Wait for `condition`, failing with `message` after `ms`. */
async function until(condition: () => unknown, ms: number, message: string): Promise<void> {
  await waitFor(() => Boolean(condition()), ms);
  check(condition(), message);
}

/** The grid's tiles on screen (the grid only renders those in or near view). */
function tiles(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>("[data-testid='tile']")];
}

// -----------------------------------------------------------------------------------------------
// Helpers
// -----------------------------------------------------------------------------------------------

/** Load `url` into an `<img>` in the page and decode it. */
function loadImage(url: string): Promise<Size> {
  return withTimeout(
    new Promise<Size>((resolve, reject) => {
      const img = document.createElement("img");
      img.alt = "";
      img.style.cssText = "position:fixed;left:-10000px;top:0;width:8px;height:8px;";
      const done = () => img.remove();
      img.onload = () => {
        img
          .decode()
          .then(() => resolve({ width: img.naturalWidth, height: img.naturalHeight }))
          .catch((err: unknown) => reject(new Error(`the webview loaded ${url} but couldn't decode it: ${describeError(err)}`)))
          .finally(done);
      };
      img.onerror = () => {
        done();
        reject(new Error(`the webview couldn't load ${url}`));
      };
      document.body.appendChild(img);
      img.src = url;
    }),
    IMAGE_TIMEOUT_MS,
    `${url} didn't load within ${IMAGE_TIMEOUT_MS / 1000} s`,
  );
}

async function fetchStatus(url: string): Promise<number> {
  const response = await fetch(url, { cache: "no-store" });
  await response.arrayBuffer();
  return response.status;
}

interface TransferRun {
  jobId: string;
  outcome: TransferOutcome;
  counts: Record<TransferEvent["type"], number>;
}

/** Start a transfer and wait for its `finished` event. */
async function transfer(request: TransferRequest, onEvent?: (e: TransferEvent) => void): Promise<TransferRun> {
  const counts: TransferRun["counts"] = { started: 0, progress: 0, fileDone: 0, finished: 0 };
  let finish: (outcome: TransferOutcome) => void = () => undefined;
  const finished = new Promise<TransferOutcome>((resolve) => {
    finish = resolve;
  });
  const jobId = await api.startTransfer(request, (e) => {
    counts[e.type] += 1;
    onEvent?.(e);
    if (e.type === "finished") finish(e.outcome);
  });
  const outcome = await withTimeout(finished, TRANSFER_TIMEOUT_MS, `${jobId} didn't finish`);
  check(outcome.jobId === jobId, `the outcome is for ${outcome.jobId}, not ${jobId}`);
  return { jobId, outcome, counts };
}

function summary(outcome: TransferOutcome): Details {
  return {
    jobId: outcome.jobId,
    copied: outcome.copied,
    moved: outcome.moved,
    skipped: outcome.skipped,
    failed: outcome.failed,
    cancelled: outcome.cancelled,
    bytes: outcome.bytesTransferred,
    failures: outcome.failures.map((f) => `${f.filename}: ${f.kind}: ${f.message}`),
  };
}

function listFiles(dir: string): Promise<ListedFile[]> {
  return invoke<ListedFile[]>("selftest_files", { dir });
}

/** Every camera file is on disk under its own name with its full size. */
function expectCopies(listed: ListedFile[], files: CameraFile[]): void {
  for (const file of files) {
    const copy = listed.find((l) => l.path === file.filename);
    check(copy, `${file.filename} isn't in the destination`);
    check(copy.size === file.size, `${file.filename} is ${copy.size} bytes on disk, ${file.size} on the camera`);
  }
}

function plainJpegs(catalog: Catalog): PhotoItem[] {
  return catalog.items.filter((i) => i.kind === "photo" && i.hasJpeg && !i.hasRaw && !i.protected);
}

function pairs(catalog: Catalog): PhotoItem[] {
  return catalog.items.filter((i) => i.kind === "photo" && i.hasJpeg && i.hasRaw && !i.protected);
}

function internalStorage(camera: CameraDetails): number | undefined {
  return camera.storages.find((s) => s.kind === "internal")?.id;
}

/** Within 3%: thumbnails are small, so their sides round a long way. */
function sameAspect(a: Size, b: Size): boolean {
  const want = b.width / b.height;
  return Math.abs(a.width / a.height - want) <= 0.03 * want;
}

/** `size` scaled down to fit `maxEdge`, never up (`fit_within` in openptp-core). */
function fitWithin(size: Size, maxEdge: number): Size {
  const long = Math.max(size.width, size.height);
  if (long <= maxEdge) return size;
  return { width: Math.round((size.width * maxEdge) / long), height: Math.round((size.height * maxEdge) / long) };
}

function sameSet(a: readonly number[], b: readonly number[]): boolean {
  return a.length === b.length && a.every((x) => b.includes(x));
}

/** JSON with sorted keys, to compare objects whatever order their fields came in. */
function stableJson(value: object): string {
  return JSON.stringify(value, Object.keys(value).sort());
}

function parentDir(path: string): string {
  const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return cut > 0 ? path.slice(0, cut) : path;
}

function insideDir(path: string | null, dir: string): boolean {
  return path !== null && (path.startsWith(`${dir}/`) || path.startsWith(`${dir}\\`));
}
