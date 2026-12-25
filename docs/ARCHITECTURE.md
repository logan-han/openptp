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
  camera/release.rs   free one camera from this user's ptpcamerad (macOS) / gvfs or KIO (Linux)
  catalog.rs          files -> grid items (RAW+JPEG pairing, sorting), all at once or streamed
  imaging/            pure byte-in/byte-out image code: crop, EXIF, RAW previews, thumbs, fixtures
  cache.rs            on-disk cache (thumbs, previews, metadata, originals, saved listings)
  media.rs            MediaService: thumbnail/preview/original/metadata pipelines
  history.rs          which files were copied from each camera before
  naming.rs           destination folders, filename sanitising, conflict resolution
  transfer.rs         copy/move jobs, delete, whether the disk has room (transfer/room.rs)
  editing.rs          crop-and-save orchestration
  settings.rs         Settings (JSON in the app config dir)
  demo.rs             generated demo photos
src-tauri/src/
  lib.rs              builder: logging, state, hotplug, openptp:// protocol, plugins, commands
  commands.rs         #[tauri::command]s (the UI contract)
  protocol.rs         openptp://localhost/<session>/{thumb,preview}/<handle>
  state.rs            AppState: settings, media cache and the logic behind each command
  state/link.rs       CameraLink: the connection, session numbers, file index, jobs, hotplug
  state/job.rs        runs one transfer to the end, even if it panics
  awake.rs            keeps the computer from sleeping by itself while a transfer runs
  events.rs           cameras-changed, camera-disconnected
  logging.rs          daily log files in the app log folder, panic hook
  system.rs           OS description for diagnostics
  throttle.rs         progress limited to ten updates a second
  panic_guard.rs      a panicking command rejects instead of hanging
  selftest.rs         OPENPTP_SELFTEST: temporary folders, the report, the watchdog
  updates.rs          whether this copy updates itself, app_info, log_update_problem
src-tauri/tauri.linux.conf.json   Linux package and program name `openptp`
src-tauri/tauri.updater.conf.json signed updater bundles, for release builds only
src/
  lib/types.ts        TS mirror of model.rs/settings.rs
  lib/backend/        Backend interface; tauri.ts (real) and mock.ts (in-browser fake)
  lib/api.ts          picks the backend
  store/              one zustand store; pure logic (filters, selection, streamed shots, progress, copy-only notes) in store/logic/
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
- **Commands**: `src-tauri/src/commands.rs`. Tauri maps snake_case args to camelCase in JS. Errors reject with `ApiError` (`{kind, message, detail}`). `open_original(handle, reveal)` resolves with `{path, revealed}`: the cached original opens in the default app only when the camera's file name and the cached copy's both name a photo, RAW or video format, and anything else (or anything with `reveal`) is shown in Finder or the file manager.
- **Events**: `cameras-changed` (payload `CameraSummary[]`), `camera-disconnected` (`{id, reason}`, where `reason` is `unplugged` when the camera left the USB bus and otherwise the message of the error that showed it was gone).
- **Permissions**: `src-tauri/capabilities/default.json` gives the main window only what the UI uses of Tauri's own: listening to events, dragging and maximising the window from its drag regions, the folder picker, the updater (`updater:default`) and restarting into an update (`process:allow-restart`, not `exit`). OpenPTP's commands and channels need no permission, and opening and revealing files happens in Rust commands.
- **Updates**: `app_info` resolves with `{version, package, updatesOff}`: `package` is the release package this copy runs from (`app`, `appimage`, `deb`, `rpm`, or null for a build from source) and `updatesOff` why it doesn't update itself (`selfTest`, `development`, `flatpak`, `unpackaged`, or null). Only when it is null is `tauri-plugin-updater` registered; the UI then uses its `check` and `downloadAndInstall` and restarts with `tauri-plugin-process`. `log_update_problem(stage, problem)` writes what went wrong to the log. See [Updates](#updates).
- **Streaming**: `load_catalog` and `start_transfer` take a Tauri `Channel` for progress.
- **Catalogue**: `load_catalog([])` lists every media storage; the UI asks for a hidden storage (one that holds no photos, such as a read-only licence store) by id when it is opened. `Catalog.storages` always lists every storage with fresh free space. The app keeps the files of the latest listing of each storage, so commands and media URLs work for every tile the UI shows.
- **Streamed catalogue**: while a storage is read, each `CatalogProgress` carries, besides `scanned`, `total` (the objects the camera listed for the storage, once known; it grows on a camera that lists folder by folder), `newItems` (the items completed since the previous message, newest first, empty when none) and `fromCache`. Items go out in batches of about 50 files or every 250 ms. A RAW+JPEG pair is only sent once both files are known: a photo that could be half of one waits until its partner arrives or the walk has read 8 more files, and a half that comes later still goes out as an item of its own, which the `Catalog` pairs. Every message with items reaches the UI (progress-only messages are limited to ten a second, except the first and the last of each storage), and each item's files are in the app's index before it is sent, so the UI shows it straight away and it can be viewed, selected, copied, moved, deleted and cropped while the rest loads. `fromCache` marks the items of a listing saved on an earlier connection that the camera still matches exactly (see Reconnecting in [Talking to cameras](#talking-to-cameras)): they come in one message per storage, after a progress message whose `scanned` is the `total`, and are as good as items just read. The UI merges items by id as they come. The `Catalog` that `load_catalog` resolves with stays authoritative: it replaces the items of the storages it covered, except handles deleted or moved while the load ran, which never come back. The UI treats a message without the three fields as having none.
- **Copied before**: OpenPTP remembers the files it has copied from each camera (`history.rs`): name, exact size and time taken, one JSON line each in `<app data>/copied/<camera key>.jsonl`, added as each file is done. `CatalogProgress.copied` and `Catalog.copied` are the handles of the listed files that match, sent with the items they belong to, and a `fileDone` event says with `onComputer` whether the computer has a complete copy now (saved, or found there already), which is when the file is remembered. A file without an exact size or a time, and a copy that couldn't be checked, never count: people may format a card because everything on it is marked. The UI marks a shot once all of its files are copied, and the **New** filter hides marked shots. Photos copied from the viewer keep their place in that filter until the viewer closes (`stillNew`), so the photo on screen never leaves because its copy finished.
- **Selection**: the one way to choose photos (the tick on a tile, Cmd/Ctrl-click, Shift-click, the arrow keys, S in the viewer). A selection that only follows the focus (a plain click or an arrow key, as in Finder) is put aside while the viewer is open, so the viewer starts with nothing selected; when it closes, the grid keeps what was selected there, or selects the photo shown when nothing was. Earlier versions kept pick and reject marks in localStorage (`openptp.marks.v1`, `openptp.marks.v2`); the store deletes those keys when it starts.
- **Copy only**: a camera whose `capabilities.canDelete` is false only allows copying over USB, as some cameras' firmware chooses. The UI doesn't offer what deletes: no Move or Delete in the action bar or the viewer, no Delete shortcut and no "delete the original" when cropping. Copy, preview and crop work as usual. The title bar shows "Copy only" next to the camera's name, and a note explains it when the camera connects until **Got it** or Esc dismisses it for that camera. The badge opens the note again, and so does Delete in the grid; the viewer answers Delete with a short notice. Dismissed cameras are kept in localStorage (`openptp.copyOnly.dismissed`, a JSON array of the 50 most recent keys: `sn:<serial>`, or `model:<model>` for a camera without a serial), read and written in try/catch, and in memory for the session when storage refuses. The backend's own `unsupported` errors (`Camera::delete`, a Move's deletes) stay for a camera that turns down a delete it said it supported.
- **A camera that goes away straight after connecting**: within 3 s of a connect, the UI shows "Waiting for the camera…" instead of an error and connects to it again when it comes back (by id, or by serial on another port), once per episode. One that never left the camera list gets one more try after 3 s.
- **Room on the disk**: `start_transfer` rejects with `diskFull` before anything starts when the destination's disk has less free space than the job would use (`transfer::check_room`; files already imported need none). It is an estimate, so the UI offers to start anyway, which sends the same request with `ignoreFreeSpace`. A file that doesn't fit during a job fails with `diskFull` too, and from then on a file bigger than what is left fails without being downloaded.
- **Staying awake**: a transfer holds off idle sleep for as long as it runs (`awake.rs`): a power assertion on macOS, a systemd-logind inhibitor lock on Linux. Without one the transfer still runs.
- **100% zoom**: one pixel of the photo to one pixel of the screen, so the viewer divides the picture's size by `devicePixelRatio` and keeps it on whole screen pixels as it is dragged. The first zoom on a photo asks for `full`, unless the preview is the whole picture already (nothing under 3200 px is scaled down); until it is there, or when it can't be loaded, the preview is scaled up in its place and a note says so. When a photo is about as big as the window at 100%, zooming doubles it instead and the button says "Zoom in".
- **Failures**: `FileFailure` carries `kind`, `message` and `detail` like `CoreError`. `TransferOutcome.failures` explains every `failed` and every `copiedNotDeleted` file.
- **Media URLs**: `openptp://localhost/<session>/thumb/<handle>?v=<cache buster>`, `.../preview/...` and `.../full/...` (`http://openptp.localhost/...` on webviews that need it). Session numbers start from the Unix time in milliseconds and go up on every connect, so URLs never repeat across connects or launches and the webview never shows a stale image. `v` (the UI uses `<size>-<filename>`) is opaque: it is never parsed or validated, and the viewer appends `~retryN` to force a fresh request.
  - 200 `image/jpeg` with `Cache-Control: max-age=31536000, immutable`.
  - `thumb` (long edge 320 px at most) and `preview` (3200 px) are rendered upright. `full` is the picture as the camera saved it, for 100% zoom: a JPEG file's own data or the largest JPEG inside a RAW file, not re-encoded, whose only EXIF is the orientation the webview turns it by. Pictures over 125 megapixels have none, as the webview needs four bytes a pixel.
  - 404 when there is no picture and asking again won't change that (the grid shows a placeholder; the viewer reads a failed preview's body with `fetch` and shows a 404's sentence, such as a photo too large to decode, instead of offering a retry), 409 for an old session, 503 when disconnected, 400 for a path that isn't a media URL, 405 for a method other than GET or HEAD, 500 otherwise.
  - Failures carry a short plain-text body and `Cache-Control: no-store`, so the webview asks again next time. Every response has `Access-Control-Allow-Origin: *`.

## Talking to cameras

What every camera gets, whatever its make. The [device notes](#device-notes-ricoh-gr-iv) record where these rules came from.

- **Finding cameras**: `mtp-rs` lists USB devices with a Still Image interface (class 06/01/01) or an MTP one: vendor class 0xFF with subclass 01 and protocol 01, an interface named "MTP", or a vendor-specific interface with the MTP endpoint layout (bulk in, bulk out, interrupt in).
- **Capabilities** come from DeviceInfo.OperationsSupported on every connect, never from the model. **Always gate delete/move on DeleteObject (0x100B)**: a camera without it is copy only, and the UI leaves deleting out rather than refusing it (Copy only in [Contracts](#contracts)). Downloads use GetPartialObject (0x101B) or GetPartialObject64 (0x95C1) when the camera has one, and thumbnails can fall back to GetThumb (0x100A).
- **GetObjectHandles parent argument**: by the PTP spec `0x00000000` means "all objects in the store, ignoring hierarchy" and `0xFFFFFFFF` means "root only". Android (MTP) treats `0` as root. `mtp-rs`'s `get_object_handles(storage, None, None)` sends `0` and documents it Android-style ("root only"), while `Some(ObjectHandle::ALL)` sends `0xFFFFFFFF` ("recursive" in its docs, root on a PTP camera). The catalogue walk must not depend on either reading: list with `0`, read every ObjectInfo, rebuild the tree from ParentObject, and list every folder that no listed object names as its parent, de-duplicating handles and guarding against cycles. On a flat-listing camera that is one listing in all; on one that lists the root only, the same rule recurses.
- **Newest first**: the walk reads ObjectInfo in descending handle order, since cameras hand out handles as files are written, and passes each file on as soon as it is read, its folder path complete (a parent folder not read yet is read right then). The UI shows the newest photos while the rest loads.
- **Bulk descriptions**: a camera that lists GetObjectPropList (0x9805) is asked for every object's storage, parent, format, name, size, protection and dates, one request per property (ObjectHandle `0xFFFFFFFF`, depth `0xFFFFFFFF`). An object the answers leave something out for is read with GetObjectInfo; any failure, or an answer without a property every object needs, and the session reads each object instead.
- **Reconnecting**: each storage's listing is saved in the app cache (`<camera key>/<storage id>/listing.json`) with a fingerprint: every handle of the first listing, sorted, and the storage's free space. The first time the storage is read on a later connection, the walk lists the handles once and, when the fingerprint is exactly the same, sends the saved files at once without reading any ObjectInfo. Anything else reads the camera afresh; nothing is reused across a mismatch. A refresh, or any other listing after the first on a connection, always reads the camera, since a file can change in ways the fingerprint doesn't show (its protection, say). A listing is saved only when that first listing covered every object and none was left out.
- **Hotplug**: a camera that has just appeared on USB is reported to the UI (and so connected automatically) only once it has stayed for 1.5 s with no camera coming or going meanwhile. Cameras plugged in before OpenPTP first looked, and the connected one, are never held back.
- **Root objects**: cameras give the ParentObject of a root object as `0`, `0xFFFFFFFF`, the storage id or the object's own handle. The walk normalises all of them to `0`.
- **Storages**: storage ids with an empty low half (an empty card slot) are skipped. A store's kind comes from StorageType alone, and its label from the card type its description names, word by word: "CFexpress card", "XQD card", "CFast card", "CF card", "microSD card" or "SD card" ("SSD" is not an SD card). Otherwise a removable store is a "Memory card". A fixed one is "Internal memory" ("Internal SSD" when its description says SSD), unless its description names something else, which is then its label. Labels that repeat are numbered in storage id order, such as "SD card (slot 1)" and "SD card (slot 2)", and one that still repeats gets its storage id. A store that holds no photos (a read-only licence store, say) has `is_media: false` and stays hidden unless `Settings::show_hidden_storages`.
- **Thumbnails**: read the head of the file first (128 KiB of a JPEG, 256 KiB of a RAW file) for EXIF and an embedded thumbnail, and only then ask the camera for GetThumb.
- **RAW previews**: OpenPTP doesn't develop RAW files; it shows and crops the largest JPEG the camera saved inside them. `imaging::locate_previews` finds it from the first 256 KiB (or the first 1 MiB when those don't say), and only that JPEG is read from the camera. The whole file is downloaded when the camera can't read ranges, when nothing says where a preview is (it is then searched for one), or when the located one doesn't decode. See [RAW files](#raw-files) for where each kind keeps it.
- **Stuck sessions**: if a host process died mid data phase, the camera can keep pushing the rest, and every reply is one transaction late. `mtp-rs` drains leftover data on OpenSession (#43). If a session still won't open, OpenPTP sends the Still Image class Device Reset request (0x66), resets the USB port and tries once more.
- **Finding the camera again after a reset**: OpenPTP lists cameras before the reset. Afterwards it accepts only a device with the same serial when the camera has one; without a serial, one with the same id (the same place on the bus), or the only device of the same model that wasn't listed before. Anything else isn't taken for the camera, and OpenPTP keeps looking until it gives up.
- **Data phases of a multiple of 64 KiB**: a camera ends a bulk transfer whose length is a multiple of the packet size with a zero-length packet. `mtp-rs` 0.37's buffered receive (`execute_with_receive`, behind `get_partial_object`, `get_partial_object_64`, `get_thumb` and `get_object_handles`) reads 64 KiB at a time and fails with "Empty response" when that packet arrives as a read of its own, which happens every time a data container (header included, or the payload alone on a camera that sends the header in a transfer of its own) is an exact multiple of 64 KiB: the last window of a file whose size is 65,524 bytes past a multiple of 64 KiB, the head of a file of exactly 65,524 bytes, a listing of exactly 16,380 handles. Its streaming receive expects the packet, so partial reads, thumbnails and listings go through it (`camera/ptp/receive.rs`). GetObjectInfo stays buffered: its dataset is at most about 2.1 KB.
- **Sizes of 4 GiB or more**: ObjectInfo's size field is 32 bits, so such a file reads 0xFFFFFFFF. OpenPTP asks for ObjectSize (0x9803) when the camera lists GetObjectPropValue; without it the file has no exact size (`CameraFile::exact_size`) and the data safety rules below apply. Partial read windows never cross the 4 GiB mark, so a 32-bit GetPartialObject offset never wraps.
- **Cancelled by the camera**: a TransactionCancelled response fails that one file as a camera error ("The camera cancelled the transfer."); only the user's cancel stops a job.

## RAW files

Where each kind keeps its previews, its orientation and its EXIF (`imaging/raw.rs`, `imaging/dng.rs`). The preview itself often has no EXIF, so it is turned by what the file says.

- **DNG, NEF, ARW, PEF, CR2 and most others** are TIFF: the previews are the JPEG-compressed images among IFD0, its chain, the SubIFDs and the EXIF IFD, and IFD0 has the orientation. A NEF gives no pixel sizes for its previews, so when one size is unknown they go by byte length. The raw data of a CR2 is a JPEG stream as well (lossless, which viewers don't decode); tag 0xC640, which only its IFD has, tells it apart.
- **RW2 and RWL** are TIFF with 0x55 as the magic number. IFD0's tag 0x2E is a whole JPEG, which also has the exposure values IFD0 lacks.
- **ORF** is TIFF with a magic number of its own. The preview's place is in the maker note (camera settings 0x2020, start 0x0101, length 0x0102), counted from where the note starts.
- **RAF** starts with a fixed header: a big-endian offset at byte 84 and length at 88 of a complete JPEG, whose EXIF is the only EXIF.
- **CR3** is made of boxes like an MP4 file. `moov` comes first and has the EXIF (`CMT1` is IFD0, `CMT2` the EXIF IFD), a thumbnail (`THMB`) and a track per picture; the one described as `JPEG` is the full-size preview, in `mdat`. A `uuid` box after `moov` has a smaller one (`PRVW`).

## Device notes: Ricoh GR IV

The camera OpenPTP was developed against, from libgphoto2 PRs #1305/#1306 and libmtp #392, with two notes on the GR III. The rules in [Talking to cameras](#talking-to-cameras) cover each quirk.

- USB `25fb:2123`, one interface, class 06/01/01 (Still Image), bulk OUT 0x01, bulk IN 0x81, interrupt IN 0x82, 512-byte packets (USB 2.0 High Speed). Firmware 1.11 and 1.20 seen in the field.
- GetObjectInfo takes about 13 ms an object: reading 1,354 files on internal memory took 18.1 s (firmware 1.20). Handles follow file numbers (`R0001911.JPG` is `0x08190777`, 1911 in the low bits), so descending handles are newest first. The flat listing with parent `0` returned all 1,356 objects (1,354 files and 2 folders); listing each folder again as well, as the walk once did, cost two more listings that returned 1,355 duplicates (`listings=3 handles_listed=2711 duplicates=1355`).
- **Firmware 1.20, first test with OpenPTP**: plugged in, it appeared on the bus, **dropped off about half a second later** (150 ms after OpenPTP had connected) and came back 17 s later, after which the second connect stayed up. That is why a new camera has to settle before it is reported (Hotplug in [Talking to cameras](#talking-to-cameras)), and why the UI waits for a camera that goes within 3 s of connecting instead of reporting an error ([Contracts](#contracts)).
- Firmware 1.20 didn't list DeleteObject (0x100B) in OperationsSupported (`can_delete=false` in the log), so OpenPTP shows it as Copy only.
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

1. Delete from the camera only after the local copy is complete, fsynced, size-verified, read back from the disk with the SHA-256 of what the camera sent, and renamed into place. Right after a write the system would answer that read from memory, so `fsutil::read_back` drops the file from memory first (`msync(MS_INVALIDATE)` on macOS, where `F_NOCACHE` alone still reads cached pages, and `posix_fadvise(POSIX_FADV_DONTNEED)` on Linux). When the folder already has the same file, that one is read back instead, since it is what stays. Copies aren't read back: the camera still has the original.
2. Write `.<name>.openptp-part` then rename; clean up temp files on failure or cancel.
3. Never overwrite unless the user picked Overwrite.
4. Crop never touches the original unless "delete original" was chosen, and only after the crop is on disk and has been read back intact.
5. Read-only diagnostics (`examples/probe.rs`) never write to the camera.
6. Delete files only. PTP DeleteObject on a folder can remove everything in it, and handle 0xFFFFFFFF means every object, so `PtpCamera::delete` refuses both with `InvalidInput`. It refuses the folders a listing found without asking, and asks GetObjectInfo about every other handle right before the delete (rule 12).
7. A cached original from an earlier connection is never the source of a Copy, a Move or a crop that deletes. PTP handles only hold within a session, and a card formatted in the camera with numbering reset (or another card) can give a new photo the old handle, name and size. `MediaService` counts only originals downloaded and size-checked during the current connection, and unchanged since (`connection_original`, `fresh_original`); the app starts a new connection there on every connect (`AppState::connect`). Cache entry names also carry a hash of the file's parent, folder and times, so such a photo gets its own thumbnail, preview and metadata.
8. Never send DeleteObject for a file the catalogue marks protected. Delete, and a crop that deletes its original, report it as protected; a Move copies it and keeps it on the camera.
9. Overwrite never replaces a file a running transfer saved, such as a second file with the same name from another folder or a name that differs only in case: that one gets the next numbered name.
10. SkipIdentical skips without downloading only a same-named, same-sized file whose modification time is the file's capture time, as OpenPTP sets it on every import, and whose first and last 64 KiB match the camera's (ranged reads). When the camera can't read part of a file, or a ranged read fails or comes back short, the file is downloaded instead. Any other same-named, same-sized file is downloaded and compared byte for byte, and when they differ both are kept, the new one under a numbered name.
11. A file without an exact size is kept at the length that arrived, and deleted from the camera only after a ranged read just past its end comes back empty. When the camera can't read there, the copy stays on the computer and the file stays on the camera.
12. Right before any delete (Delete, a Move's delete, a crop that deletes its original) the camera is asked about the file again (GetObjectInfo, `Camera::delete` takes the catalogue entry). Nothing is deleted when its name, size or capture time differ from the entry, which says "This file has changed on the camera since OpenPTP listed it. Refresh and try again.", or when it is protected now. A saved listing or a reused handle can never make OpenPTP delete another file. Sizes are compared when both are exact, capture times to the second when both are known.
13. A listing saved on an earlier connection stands in for reading the camera only for a storage's first listing on a connection, and only when the camera lists exactly the same handles and the storage has exactly the same free space. Anything else, a refresh included, reads the storage afresh, and nothing of the saved listing is used. Its photos can be worked on straight away, since rule 12 still checks each file before it is deleted.

## Updates

OpenPTP updates itself from GitHub Releases. The UI checks `latest.json` (`plugins.updater.endpoints` in `tauri.conf.json`) at launch, at most once a day (the last check is kept in localStorage), and whenever Settings asks. Problems with the daily check go only to the log. **Update** downloads the update, which the updater verifies against `plugins.updater.pubkey` (and, with `requireSignedVersion`, against the version `latest.json` announced), installs it and restarts OpenPTP, which closes the camera cleanly on the way. No update installs while a transfer or a delete runs, and none starts while an update installs. The updater isn't registered at all in the self-test, in development builds, in a Flatpak or in a copy that doesn't run from a release package (`src-tauri/src/updates.rs`). Release builds, the signing key and `latest.json` are in [RELEASING.md](RELEASING.md).

## Concurrency

PTP is one transaction at a time. Every transaction on a camera waits for its turn on a FIFO lock (`PtpCamera::transact`), because `mtp-rs` serialises operations too but its lock isn't fair. Downloads use GetPartialObject windows (when supported) and take a turn per window, so the thumbnails, previews and deletes queued meanwhile go between windows, and cancellation never interrupts a data phase. A GetObject stream, for cameras without partial reads, keeps its turn for its one data phase. A DeviceBusy answer is retried, queueing again each time. The UI limits concurrent thumbnail requests and prioritises visible tiles.

## Platform notes

- **macOS**: `ptpcamerad` claims a camera's Still Image interface at plug-in and starts cataloguing. SIP prevents unloading it; `killall -9 ptpcamerad` works without root, and launchd relaunches it about 1 s later. Exclusive-access errors (`mtp_rs` `is_exclusive_access()`) mean another process holds the camera, usually `ptpcamerad`. The UI explains this and offers "Release camera and connect" (stops `ptpcamerad` and retries the open in a tight loop), or does it every time with the auto-release setting. Before stopping anything, OpenPTP reads `UsbExclusiveOwner` in the IORegistry for this camera (matched by its ids and IOKit location). Only a holder that is this user's `ptpcamerad` (or `PTPCamera`, its name before macOS 10.15), as `pgrep -x -U <uid>` confirms, is stopped. Another app is named in the error ("<App> is using the camera. Quit it, then connect again.") and left alone, and the UI then offers no release. Without a user id OpenPTP stops nothing.
- **Linux**: permission errors need a udev rule (`packaging/linux/60-openptp-camera.rules`, installed by the .deb/.rpm). The error's message explains this and its detail is exactly one command line to paste into a terminal, which adds a rule for the camera's USB vendor id and reloads the rules (`release::linux_permission_help`); the UI shows that detail as a block to copy, and the USB error goes to the log. Busy errors usually mean gvfs/KIO mounted the camera: unmount it in the file manager, or let OpenPTP release it. The release is scoped to the camera being opened: only gphoto2:// or mtp:// mounts that name its `[usb:BBB,DDD]` or end with `_<serial>` are unmounted, and only this user's gvfs backends or camera KIO workers that have its `/dev/bus/usb/BBB/DDD` open are stopped. Any other holder, such as KDE's `kiod`, is named instead. gvfs doesn't come back by itself, so one release per connect is enough. Tauri names Linux packages after the product name in kebab case ("OpenPTP" would be `open-ptp`), so `src-tauri/tauri.linux.conf.json` sets it to `openptp` for Linux and `packaging/linux/openptp.desktop` keeps the menu entry named OpenPTP.
- **Logs** go to Tauri's app log folder for `life.han.openptp` (`~/Library/Logs/life.han.openptp/` on macOS, `~/.local/share/life.han.openptp/logs/` on Linux): `openptp.log.YYYY-MM-DD`, one per UTC day, 14 kept.

## Testing without a camera

- `MockCamera` + `demo.rs` give a realistic fake camera for Rust tests and the in-app demo camera, "OpenPTP Demo Camera", with neutral sample photos.
- `src/lib/backend/mock.ts` runs the whole UI in a normal browser (`pnpm dev`), which Playwright drives. It streams the catalogue as the contract above describes and saves listings as the app does: on a new connection, a storage that lists exactly what it did last time comes from the saved listing, all at once. `?mock=cached` makes OpenPTP remember the camera, unchanged, from an earlier connection, `?mock=dropoff` drops the camera off the bus 150 ms after its first connect, as the device notes describe, and `?mock=nodelete` makes every camera but the demo one copy only. Its fake update server (`mockUpdater.ts`) has nothing newer unless the page asks for an update, a failing check or a failing install.
- `OPENPTP_SELFTEST=<report.json>` runs the real app (backend, webview, IPC, `openptp://`, CSP) through the demo camera in temporary folders and quits with the result; `scripts/linux-selftest.sh` does it on Linux in Docker. See "Self-test" in `docs/DEVELOPMENT.md`.
- `cargo run -p openptp-core --example probe` is the first thing to run against real hardware.
