# Troubleshooting

- [The AppImage doesn't open (Linux)](#the-appimage-doesnt-open-linux)
- [Camera not detected](#camera-not-detected)
- ["Image Capture is using the camera" (macOS)](#image-capture-is-using-the-camera-macos)
- [Permission denied (Linux)](#permission-denied-linux)
- [Camera in use by another app (Linux)](#camera-in-use-by-another-app-linux)
- [Camera stuck or not responding](#camera-stuck-or-not-responding)
- [Camera disconnects straight after connecting](#camera-disconnects-straight-after-connecting)
- [Copy only cameras](#copy-only-cameras)
- [A photo isn't deleted](#a-photo-isnt-deleted)
- [Copied photos show as new](#copied-photos-show-as-new)
- [Reading the camera takes a while](#reading-the-camera-takes-a-while)
- [Not enough room on the disk](#not-enough-room-on-the-disk)
- [A copy didn't match](#a-copy-didnt-match)
- [Slow transfers](#slow-transfers)
- [Logs and the read-only probe](#logs-and-the-read-only-probe)
- [Reporting a bug](#reporting-a-bug)

## The AppImage doesn't open (Linux)

Run it from a terminal to see why. A message that ends in `GLIBC_2.38' not found` (or a higher number) means the system is too old for this version of OpenPTP, which needs Ubuntu 24.04, Debian 13, Fedora 40 or newer. Update the system, or go back to [OpenPTP 0.1.1](https://github.com/logan-han/openptp/releases/tag/v0.1.1), whose x86_64 AppImage also runs on Ubuntu 22.04, and choose **Later** when it offers a newer version.

## Camera not detected

OpenPTP lists a camera as soon as the computer sees it on USB. If nothing shows up:

1. **Switch the camera on.**
2. **Try another cable.** Many USB cables only carry power. A charge-only cable may charge the camera, but the computer never sees it.
3. **Plug straight into the computer**, not through a hub, dock or monitor, and try another port.
4. **Check the camera's USB mode**, if it has that setting. Set it to MTP or PTP, and if one doesn't work, try the other. In a mass-storage (card reader) mode the camera shows up as a drive instead, and OpenPTP doesn't list it.

To check whether the computer sees the camera at all:

- macOS: open System Information and look under USB, or run `ioreg -p IOUSB -w0` and look for the camera's name.
- Linux: run `lsusb` and look for the camera's maker. Each line also shows the bus and device numbers and the USB vendor and product IDs.

If the camera appears there but not in OpenPTP, see the sections below, then [the logs](#logs-and-the-read-only-probe).

## "Image Capture is using the camera" (macOS)

**What's happening.** `ptpcamerad` is the macOS background service behind Image Capture, Photos and every app that imports from cameras. It claims each camera the moment it's plugged in and starts reading its contents. While it holds the camera, no other app can open it.

**What OpenPTP does.** When OpenPTP finds the camera taken, it says so and offers **Release camera and connect**. That stops `ptpcamerad`, which runs as you so no admin password is needed, and opens the camera immediately. macOS restarts the service about a second later, but by then OpenPTP has the camera. To release it automatically every time, tick **Do this automatically** next to that button, or turn on **Release the camera from Image Capture automatically** in Settings. Once you disconnect in OpenPTP, macOS can use the camera again.

OpenPTP only ever stops your own `ptpcamerad`. When another app holds the camera, such as a photo editor that is importing from it, OpenPTP names that app and leaves it alone: quit it, then connect again. Also quit Photos and Image Capture while they're importing from the camera, or they will hold on to it.

**Doing it by hand.** To see what's holding the camera:

```sh
ioreg -l -w0 | grep -i UsbExclusiveOwner
```

To stop the service yourself, run this and connect in OpenPTP within a second:

```sh
killall -9 ptpcamerad
```

**Why not switch `ptpcamerad` off for good?** You'll find suggestions to disable it with `launchctl`. It isn't recommended:

- System Integrity Protection blocks unloading it, so the workarounds mean editing launchd overrides or turning SIP off.
- Disabling it breaks Image Capture, importing from cameras and iPhones in Photos, and scanners, for every app.
- macOS updates can quietly undo it, or make it fail in new ways.

OpenPTP only pauses the service for the moment it needs and leaves the rest of macOS alone.

**Stopping Photos from opening.** Open Image Capture with the camera connected, select the camera and set **Connecting this camera opens** (bottom left of the window) to **No application**. This stops Photos launching, not `ptpcamerad` claiming the camera.

## Permission denied (Linux)

Linux only lets root open USB devices unless a udev rule says otherwise. OpenPTP's rule gives the person signed in at the computer access to cameras.

- **Installed from the .deb or .rpm?** The rule is already in place. Unplug the camera and plug it back in.
- **Using the AppImage?** Install the rule once by hand: [packaging/linux/README.md](../packaging/linux/README.md).
- **Signed in over SSH or remote desktop?** The rule applies to the session at the computer, not to remote sessions.
- **Distro without systemd-logind?** Use the group-based rule described in [packaging/linux/README.md](../packaging/linux/README.md#systems-without-systemd-logind).
- **A camera the rule doesn't cover?** The rule matches cameras with a standard Still Image (PTP) interface and the MTP devices libmtp knows, which misses some cameras that only offer MTP. OpenPTP's permission message then shows one command line that adds a rule for your camera's maker (its USB vendor ID) and reloads the rules, with a **Copy** button: run it in a terminal, then unplug the camera and plug it back in.

To check the rule worked, find the camera's bus and device numbers with `lsusb`, then run `getfacl /dev/bus/usb/001/007` (with your numbers). Your user should be listed with `rw-`.

## Camera in use by another app (Linux)

Desktop file managers mount cameras automatically: GNOME Files and other GTK desktops through gvfs, KDE's Dolphin through KIO. A mounted camera can't be opened by OpenPTP. OpenPTP offers **Release camera and connect**, which unmounts this camera from gvfs and stops your file manager's helper (`gvfsd-gphoto2`, `gvfsd-mtp` or a KIO worker) if it still has the camera open (tick **Do this automatically**, or turn on **Release the camera from the file manager automatically** in Settings, to skip the question). Other cameras and phones stay mounted. It doesn't stop KDE's KIO daemon (`kiod`), which serves more than cameras, or any other app: OpenPTP names what holds the camera instead. If that doesn't work:

- **GNOME and other gvfs desktops**: click the eject button next to the camera in the Files sidebar, or unmount it from a terminal:

  ```sh
  gio mount -l                    # find the camera's address (gphoto2://... or mtp://...)
  gio mount -u "gphoto2://..."    # unmount that address
  gio mount -s gphoto2            # or unmount every gphoto2 mount
  gio mount -s mtp                # and every MTP mount
  ```

  If it's still busy, stop the gvfs helpers (they start again when needed): `pkill -f gvfsd-gphoto2; pkill -f gvfsd-mtp`.
- **KDE Plasma**: close Dolphin windows showing the camera and release it from the Disks & Devices popup in the panel. If it stays busy, restart the KIO daemon with `pkill kiod6` (`kiod5` on Plasma 5).
- **Anything else**: find which process holds the camera with `fuser -v /dev/bus/usb/001/007` (bus and device numbers from `lsusb`), close that app and try again.

## Camera stuck or not responding

PTP cameras handle one request at a time. If an app was stopped half way through reading from the camera (for example `ptpcamerad` being killed mid-scan, or a crash), the camera can be left part way through sending a file, and every answer after that arrives one step late. Not every camera accepts a reset over USB (some refuse it), so:

1. **OpenPTP recovers automatically.** When it opens the camera it clears out anything left over from an earlier request. If the camera still doesn't answer, OpenPTP asks it to reset and, as a last resort, resets the USB connection.
2. **If OpenPTP still reports the camera isn't responding**, disconnect in OpenPTP, unplug the cable, switch the camera off and on again, and plug it back in.
3. **If the camera itself is frozen**, take the battery out for a few seconds.

Avoid unplugging the cable or switching the camera off while OpenPTP is moving or deleting files. OpenPTP never deletes a photo before its copy is safe, but an interrupted delete can leave the camera needing a power cycle.

## Camera disconnects straight after connecting

Some cameras drop off USB for a moment just after they are plugged in or a computer opens them, then come back on their own, sometimes many seconds later. So OpenPTP only shows a camera that has just been plugged in once it has stayed on USB for a moment (about 1.5 seconds). When a camera goes away within a few seconds of connecting, OpenPTP shows **Waiting for the camera…** instead of an error, and connects again as soon as the camera is back. **Stop waiting** goes back to the connect screen.

If the camera doesn't come back, unplug it, check the cable and the camera's USB mode, and plug it in again. If it keeps dropping off after it has come back, OpenPTP says the camera was disconnected: see [Camera stuck or not responding](#camera-stuck-or-not-responding).

## Copy only cameras

Some cameras only allow copying over USB: their firmware doesn't let a computer delete or move photos, whichever app you use. OpenPTP reads the list of operations each camera supports when it connects, and when deleting isn't among them it shows **Copy only** next to the camera's name. You can browse, preview, copy and crop as usual, but OpenPTP doesn't offer Move, Delete or **Delete the original from the camera after saving**. A short note explains this the first time you connect the camera, and clicking **Copy only** shows it again.

- Copy what you want to keep, then delete the photos, or format the card, in the camera itself.
- If the camera has a USB connection setting, the other mode (MTP or PTP) may allow deleting.
- A firmware update for the camera may change what it allows.

## A photo isn't deleted

On a camera that allows deleting, a delete can still fail for single photos:

- **Protected photos** (the camera's protect flag, shown as a lock on the tile) are copied but not deleted, and the transfer summary says so. Remove the protection on the camera first.
- **A locked SD card** (the write-protect switch on the card) can't be changed. Slide the switch to unlock it.
- **A photo that changed on the camera** since OpenPTP listed it isn't deleted: right before each delete, OpenPTP checks with the camera that the file is still the one it listed. Press Refresh and try again.
- **A camera that turns down a delete** even though it said it could: OpenPTP keeps the photo, says the camera doesn't allow deleting files over USB, and doesn't ask it to delete the rest either. Delete them in the camera itself.

## Copied photos show as new

OpenPTP marks the photos it has copied to this computer itself, going by the camera, the file's name, its size and when it was taken. Photos copied with another app, on another computer or with OpenPTP 0.1 have no mark yet. Select them and press **Copy**: the ones already in the folder are recognised, skipped and marked, without being copied again.

- A file you changed in the camera since, by rotating or rating it, can be a different size, so it counts as new.
- A camera without a serial number is only recognised on the USB port it was last connected to.
- A photo stays marked after you move its copy somewhere else or delete it. You can still select it and copy it again.

The mark says that OpenPTP copied a photo, not that the copy is still there. Check your copies before you format a card.

## Reading the camera takes a while

A camera answers one request at a time and describes each file separately, so reading a card with thousands of photos takes a while: about 18 seconds for 1,354 files on one camera. You don't have to wait. Photos show up newest first as they're read, with a line over the grid saying how far OpenPTP has got ("Reading camera… 400 of 1,354"), and you can open, select, copy, move, delete and crop them straight away.

OpenPTP remembers what it read. When you connect a camera again and its internal memory or a card lists exactly the same files and free space as last time, those photos show at once, without being read again. If anything there has changed, such as a photo taken or deleted since, OpenPTP reads it again, newest first. **Refresh** always reads the whole camera again.

## Not enough room on the disk

Before a transfer starts, OpenPTP works out how much room it needs, leaving out photos that are already in the folder, and says so when the disk has less. Free some room, or click the folder at the bottom of the window to choose another one.

**Copy anyway** or **Move anyway** starts regardless. That can be right on macOS, which clears out files it can fetch or make again when a disk fills up. If the disk does run out, the photos that didn't fit stay on the camera, and the summary says how many.

## A copy didn't match

When you move photos, OpenPTP reads each copy back from the disk before it deletes the original. "The copy didn't match the photo when OpenPTP read it back from the disk" means the disk returned something other than what the camera sent. The copy is thrown away and the photo stays on the camera.

That points to the disk, its cable or its enclosure rather than the camera. Copy to another disk, and check that one with Disk Utility on macOS or `smartctl` on Linux before you trust it with anything else.

## Slow transfers

Many cameras connect at USB 2.0 High Speed (480 Mbit/s), so transfers top out around 35 to 40 MB/s whatever port they're plugged into. At that rate a 30 MB RAW file takes about a second. Cameras with USB 3 can go faster on a USB 3 cable and port.

If OpenPTP warns about a slow connection, the camera has fallen back to USB 1.1 (about 1 MB/s). That's almost always the cable or the port:

- Use a short, good-quality USB data cable.
- Plug straight into the computer instead of a hub, dock or monitor.
- Try another port.

Thumbnails and previews share the same USB link as transfers, so scrolling through a big grid while a large move is running slows both down a little.

## Logs and the read-only probe

OpenPTP writes a log file that helps with camera problems. **Settings > Diagnostics** shows its exact path and the latest lines, with **Copy diagnostics** to paste them into a bug report. The copy leaves out the camera's serial number.

| System | Log folder |
|---|---|
| macOS | `~/Library/Logs/life.han.openptp/` |
| Linux | `~/.local/share/life.han.openptp/logs/` |

There is one file a day, `openptp.log.YYYY-MM-DD` (the date is UTC), and OpenPTP keeps the last 14. For more detail, quit OpenPTP and start it from a terminal with `RUST_LOG` set: `RUST_LOG=debug /Applications/OpenPTP.app/Contents/MacOS/openptp` on macOS, `RUST_LOG=debug openptp` on Linux.

Logs contain file and folder names from the camera and your computer, but never photo contents. Check them before sharing.

For deeper camera problems, the read-only probe prints what the camera reports about itself: USB details, supported operations, storages and the first files. It never writes to or deletes from the camera, and it doesn't print the serial number. It needs a source checkout and Rust (see [DEVELOPMENT.md](DEVELOPMENT.md)):

```sh
cargo run -p openptp-core --example probe -- --list 20
```

On macOS, quit OpenPTP first, then build the probe and run it straight after stopping `ptpcamerad` so it can open the camera:

```sh
cargo build -p openptp-core --example probe
killall -9 ptpcamerad; ./target/debug/examples/probe --list 20
```

## Reporting a bug

For anything about a camera, fill in a [camera report](https://github.com/logan-han/openptp/issues/new?template=camera-report.yml). It asks for what helps: the camera and its firmware, the USB mode, your system, and what **Copy diagnostics** gives you. A report that OpenPTP works with your camera helps too.

For anything else, [open an issue](https://github.com/logan-han/openptp/issues/new) and say:

- the OpenPTP version, and your operating system and version
- what you did, what you expected, and what happened instead
- the latest lines from **Settings > Diagnostics**, or the log file

Issues are public. The log has file and folder names from the camera and your computer, so check it before you paste it.
