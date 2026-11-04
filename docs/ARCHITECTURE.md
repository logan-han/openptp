# OpenPTP architecture

OpenPTP is a desktop app (macOS + Linux) for getting photos off any camera that speaks PTP or MTP over USB: browse what's on the camera, preview, **move** (copy, verify, delete), delete bad shots in place, and crop before saving. Think OpenMTP, but for cameras.

It was developed against the Ricoh GR IV, whose USB quirks are collected in [Device notes: Ricoh GR IV](#device-notes-ricoh-gr-iv). The code handles each quirk by what a camera does, not by which model it is, so every camera that behaves the same way gets the same treatment ([Talking to cameras](#talking-to-cameras)).

## Why this exists

Many cameras have no USB mass-storage mode. They speak PTP (Picture Transfer Protocol), often with MTP extensions, over a USB Still Image interface, or MTP over a vendor-specific one. Windows has a full MTP shell integration; macOS only offers Image Capture/Photos (via `ptpcamerad`), and Linux relies on gvfs/KIO, which can be slow and flaky (libmtp issue #392, for example: DNG transfers from the GR IV fail in MTP mode).

## Stack

| Layer | Tech |
|---|---|
| USB + PTP | [`mtp-rs`](https://github.com/vdavid/mtp-rs) 0.37, pure Rust on `nusb` (no libusb/libgphoto2) |
| Core logic | `crates/openptp-core` (Rust library, no UI) |
| App shell | Tauri 2 (`src-tauri`) |
| UI | React 19 + TypeScript + Vite, zustand, @tanstack/react-virtual, lucide-react |

## Layout

```
crates/openptp-core/src/
  model.rs            shared serde types (mirrored in src/lib/types.ts)
  error.rs            CoreError { kind, message, detail } (serialised to the UI)
  cancel.rs           CancelToken
  camera/mod.rs       Camera trait (async) + OpenOptions
  camera/ptp.rs       PtpCamera: real cameras via mtp-rs PtpDevice/PtpSession
  camera/mock.rs      MockCamera: a folder on disk (demo mode, tests)
  camera/discovery.rs list_cameras, open_camera, watch_cameras (hotplug)
  camera/release.rs   free the camera from ptpcamerad (macOS) / gvfs (Linux)
  catalog.rs          files -> grid items (RAW+JPEG pairing, sorting)
  imaging/            pure byte-in/byte-out image code: crop, EXIF, DNG previews, thumbs, fixtures
  cache.rs            on-disk cache (thumbs, previews, metadata, originals)
  media.rs            MediaService: thumbnail/preview/original/metadata pipelines
  naming.rs           destination folders, filename sanitising, conflict resolution
  transfer.rs         copy/move jobs, delete
  editing.rs          crop-and-save orchestration
  settings.rs         Settings (JSON in the app config dir)
  demo.rs             generated demo photos
src-tauri/src/
  lib.rs              builder: logging, state, hotplug, openptp:// protocol, commands
  commands.rs         #[tauri::command]s (the UI contract)
  protocol.rs         openptp://localhost/<session>/{thumb,preview}/<handle>
  state.rs            AppState: settings, media cache and the logic behind each command
  state/link.rs       CameraLink: the connection, session numbers, file index, jobs, hotplug
  state/job.rs        runs one transfer to the end, even if it panics
  events.rs           cameras-changed, camera-disconnected
  logging.rs          daily log files in the app log folder, panic hook
  system.rs           OS description for diagnostics
  throttle.rs         progress limited to ten updates a second
  panic_guard.rs      a panicking command rejects instead of hanging
  selftest.rs         OPENPTP_SELFTEST: temporary folders, the report, the watchdog
src-tauri/tauri.linux.conf.json   Linux package and program name `openptp`
src/
  lib/types.ts        TS mirror of model.rs/settings.rs
  lib/backend/        Backend interface; tauri.ts (real) and mock.ts (in-browser fake)
  lib/api.ts          picks the backend
  store/              one zustand store; pure logic (filters, selection, marks) in store/logic/
  components/connect/ connect screen and its error panels
  components/main/    title bar, filter bar, action bar (grid/ holds the virtualised grid)
  components/panels/  transfer panel and toasts (dialogs/ holds settings, diagnostics, shortcuts)
  components/viewer/  hosts the viewer over the grid
  components/preview/ viewer + crop editor (contract in preview/types.ts)
  styles/tokens.css   design tokens
  selftest.ts         drives the real backend when the app runs as a self-test
e2e/                  Playwright tests against the mock backend
```

## Contracts

- **Rust <-> UI types**: `model.rs` + `settings.rs` are the source of truth, `src/lib/types.ts` mirrors them (camelCase via serde).
- **Commands**: `src-tauri/src/commands.rs`. Tauri maps snake_case args to camelCase in JS. Errors reject with `ApiError` (`{kind, message, detail}`).
- **Events**: `cameras-changed` (payload `CameraSummary[]`), `camera-disconnected` (`{id, reason}`).
- **Streaming**: `load_catalog` and `start_transfer` take a Tauri `Channel` for progress.
- **Catalogue**: `load_catalog([])` lists every media storage; the UI asks for a hidden storage (one that holds no photos, such as a read-only licence store) by id when it is opened. `Catalog.storages` always lists every storage with fresh free space. The app keeps the files of the latest listing of each storage, so commands and media URLs work for every tile the UI shows.
- **Failures**: `FileFailure` carries `kind`, `message` and `detail` like `CoreError`. `TransferOutcome.failures` explains every `failed` and every `copiedNotDeleted` file.
- **Media URLs**: `openptp://localhost/<session>/thumb/<handle>?v=<cache buster>` and `.../preview/...` (`http://openptp.localhost/...` on webviews that need it). Session numbers start from the Unix time in milliseconds and go up on every connect, so URLs never repeat across connects or launches and the webview never shows a stale image. `v` (the UI uses `<size>-<filename>`) is opaque: it is never parsed or validated, and the viewer appends `~retryN` to force a fresh request.
  - 200 `image/jpeg` with `Cache-Control: max-age=31536000, immutable`.
  - 404 when there is no picture (the UI shows a placeholder), 409 for an old session, 503 when disconnected, 400 for a path that isn't a media URL, 405 for a method other than GET or HEAD, 500 otherwise.
  - Failures carry a short plain-text body and `Cache-Control: no-store`, so the webview asks again next time. Every response has `Access-Control-Allow-Origin: *`.

## Talking to cameras

What every camera gets, whatever its make. The [device notes](#device-notes-ricoh-gr-iv) record where these rules came from.

- **Finding cameras**: `mtp-rs` lists USB devices with a Still Image interface (class 06/01/01) or an MTP one: vendor class 0xFF with subclass 01 and protocol 01, an interface named "MTP", or a vendor-specific interface with the MTP endpoint layout (bulk in, bulk out, interrupt in).
- **Capabilities** come from DeviceInfo.OperationsSupported on every connect, never from the model. **Always gate delete/move on DeleteObject (0x100B)** and explain when the camera can't delete over USB. Downloads use GetPartialObject (0x101B) or GetPartialObject64 (0x95C1) when the camera has one, and thumbnails can fall back to GetThumb (0x100A).
- **GetObjectHandles parent argument**: by the PTP spec `0x00000000` means "all objects in the store, ignoring hierarchy" and `0xFFFFFFFF` means "root only". Android (MTP) treats `0` as root. `mtp-rs`'s `get_object_handles(storage, None, None)` sends `0` and documents it Android-style ("root only"), while `Some(ObjectHandle::ALL)` sends `0xFFFFFFFF` ("recursive" in its docs, root on a PTP camera). The catalogue walk must not depend on either reading: list with `0`, read every ObjectInfo, rebuild the tree from ParentObject, and recurse into every association it hasn't expanded, de-duplicating handles and guarding against cycles.
- **Root objects**: cameras give the ParentObject of a root object as `0`, `0xFFFFFFFF`, the storage id or the object's own handle. The walk normalises all of them to `0`.
- **Storages**: storage ids with an empty low half (an empty card slot) are skipped. Removable stores are labelled "SD card", and fixed ones "Internal memory" unless the camera gives them another description. A store that holds no photos (a read-only licence store, say) has `is_media: false` and stays hidden unless `Settings::show_hidden_storages`.
- **Thumbnails**: read the head of the file first (128 KiB of a JPEG, 256 KiB of a DNG or other TIFF-based RAW file) for EXIF and an embedded thumbnail, and only then ask the camera for GetThumb.
- **Stuck sessions**: if a host process died mid data phase, the camera can keep pushing the rest, and every reply is one transaction late. `mtp-rs` drains leftover data on OpenSession (#43). If a session still won't open, OpenPTP sends the Still Image class Device Reset request (0x66), resets the USB port and tries once more.

## Device notes: Ricoh GR IV

The camera OpenPTP was developed against, from libgphoto2 PRs #1305/#1306 and libmtp #392, with two notes on the GR III. The rules in [Talking to cameras](#talking-to-cameras) cover each quirk.

- USB `25fb:2123`, one interface, class 06/01/01 (Still Image), bulk OUT 0x01, bulk IN 0x81, interrupt IN 0x82, 512-byte packets (USB 2.0 High Speed). Firmware 1.11 seen in the field.
- Has a USB connection setting (MTP or PTP); both present the same Still Image interface.
- Storages: internal memory (53 GB, e.g. `0x00080001`), SD card (`0x00010001`), and on the GR III a read-only "Software License" store (generic hierarchical) that is not media.
- Files live in `DCIM/1xxRICOH/` (e.g. `R0001234.JPG`, `R0001234.DNG`, `.MOV`). One user had 1,910 files in internal memory.
- **Root objects report ParentObject = 0xFFFFFFFF** (the "ask for root" sentinel) instead of 0.
- **Refuses the class Device Reset request (0x66)** with a pipe error. If a host process died mid data phase, the camera keeps pushing the rest, and every reply is one transaction late, so only draining or a USB port reset clears it.
- **Killing `ptpcamerad` mid-catalogue** (see [Platform notes](#platform-notes)) is exactly what strands a data phase on this camera.
- **GetObjectHandles follows the PTP spec**: `ptpcamerad`'s listing returned 1,912 handles for 1,910 files + `DCIM` + `102RICOH`, so a flat listing with parent `0` works.
- A GR DNG keeps a 256x171 RGB thumbnail in IFD0 (about 131 KB), which is why the thumbnail pipeline reads the first 256 KiB of RAW files.
- The GR III (MTP mode) did *not* list DeleteObject (0x100B) or SendObject, so it can't delete over USB. GetPartialObject (0x101B) and GetThumb (0x100A) were supported.

## Data safety rules

1. Delete from the camera only after the local copy is complete, fsynced, size-verified and renamed into place.
2. Write `.<name>.openptp-part` then rename; clean up temp files on failure or cancel.
3. Never overwrite unless the user picked Overwrite.
4. Crop never touches the original unless "delete original" was chosen, and only after the crop is on disk.
5. Read-only diagnostics (`examples/probe.rs`) never write to the camera.
6. Delete files only. PTP DeleteObject on a folder can remove everything in it, and handle 0xFFFFFFFF means every object, so `PtpCamera::delete` refuses both with `InvalidInput`. It checks the folders the catalogue walk found and asks GetObjectInfo about any handle the walk didn't see.

## Concurrency

PTP is one transaction at a time. `mtp-rs` sessions serialise operations internally. Downloads use GetPartialObject windows (when supported) so previews and thumbnails can interleave with a running transfer and cancellation never interrupts a data phase. The UI limits concurrent thumbnail requests and prioritises visible tiles.

## Platform notes

- **macOS**: `ptpcamerad` claims a camera's Still Image interface at plug-in and starts cataloguing. SIP prevents unloading it; `killall -9 ptpcamerad` works without root, and launchd relaunches it about 1 s later. Exclusive-access errors (`mtp_rs` `is_exclusive_access()`) mean `ptpcamerad` holds the camera. The UI explains this and offers "Release camera and connect" (stops `ptpcamerad` and retries the open in a tight loop), or does it every time with the auto-release setting. `UsbExclusiveOwner` in the IORegistry names the holder.
- **Linux**: permission errors need a udev rule (`packaging/linux/60-openptp-camera.rules`, installed by the .deb/.rpm). For a camera that rule doesn't match, the error's detail carries a one-line rule for the camera's USB vendor id (`release::linux_permission_help`). Busy errors usually mean gvfs/KIO mounted the camera: unmount it in the file manager, or let OpenPTP stop `gvfsd-gphoto2`/`gvfsd-mtp`. Tauri names Linux packages after the product name in kebab case ("OpenPTP" would be `open-ptp`), so `src-tauri/tauri.linux.conf.json` sets it to `openptp` for Linux and `packaging/linux/openptp.desktop` keeps the menu entry named OpenPTP.
- **Logs** go to Tauri's app log folder for `life.han.openptp` (`~/Library/Logs/life.han.openptp/` on macOS, `~/.local/share/life.han.openptp/logs/` on Linux): `openptp.log.YYYY-MM-DD`, one per UTC day, 14 kept.

## Testing without a camera

- `MockCamera` + `demo.rs` give a realistic fake camera for Rust tests and the in-app demo camera, "OpenPTP Demo Camera", with neutral sample photos.
- `src/lib/backend/mock.ts` runs the whole UI in a normal browser (`pnpm dev`), which Playwright drives.
- `OPENPTP_SELFTEST=<report.json>` runs the real app (backend, webview, IPC, `openptp://`, CSP) through the demo camera in temporary folders and quits with the result; `scripts/linux-selftest.sh` does it on Linux in Docker. See "Self-test" in `docs/DEVELOPMENT.md`.
- `cargo run -p openptp-core --example probe` is the first thing to run against real hardware.
