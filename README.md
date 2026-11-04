<p align="center">
  <img src="packaging/icon/app-icon-1024.png" alt="OpenPTP icon" width="128" height="128">
</p>

# OpenPTP

Move, cull and crop photos on any camera that speaks PTP or MTP over USB, on macOS and Linux. Like [OpenMTP](https://github.com/ganeshrvel/openmtp), but for cameras.

OpenPTP shows everything on the camera and gets your photos onto the computer safely: copy, check, and only then delete from the camera. It also previews photos full screen, deletes bad shots in place and crops before saving.

## Why

Many cameras have no USB mass-storage mode, so they never show up as a drive. Over USB they only speak PTP or MTP, the protocols cameras and phones use to share files. Windows handles those in File Explorer, but macOS and Linux have no good way to move, delete and crop the files on a camera: macOS only offers Image Capture and Photos, and Linux file managers (gvfs, KIO) can be slow and unreliable with cameras. OpenPTP is a proper file manager for your camera.

## Features

- **Browse** all of the camera's storage, memory cards and internal memory alike, in one fast grid.
- **Preview** photos full screen with their exposure details, DNG RAW files included.
- **Move** photos to the computer: copy, verify, then delete from the camera. Or just **Copy**.
- **Delete** bad shots on the camera without copying them first.
- **Cull** with pick and reject marks as you go.
- **Crop** before saving: freely, to a fixed shape such as 1:1 or 16:9, or to frame like a longer lens (35, 50, 85 or 135 mm, full-frame equivalent), worked out from the focal length each photo records.
- **RAW+JPEG pairs** show as one shot and move together.
- **Organise** copies into folders by date, by year then date, in the camera's own folders, or all in one folder.
- **Demo camera**: "OpenPTP Demo Camera" holds sample photos, so you can try everything without a camera.
- **Private**: no network access, no accounts, no telemetry.

## Compatibility

OpenPTP should work with any camera that has a USB Still Image (PTP) or MTP interface. It checks what each camera supports when it connects: on a camera that can't delete over USB, for example, Move and Delete are turned off and OpenPTP says why.

It was developed against the Ricoh GR IV and handles that camera's documented USB quirks (see the [device notes](docs/ARCHITECTURE.md#device-notes-ricoh-gr-iv)). It hasn't been verified on real hardware yet, the GR IV included. Reports for any camera are welcome, whether it works or not: [open an issue](https://github.com/logan-han/openptp/issues) with the camera's model, firmware and USB mode, plus the [probe output](docs/TROUBLESHOOTING.md#logs-and-the-read-only-probe) if something went wrong.

Previews and crops work on JPEG, PNG and DNG files, and RAW+JPEG pairs use the JPEG. Other RAW formats (such as CR3, NEF and ARW) and HEIF show only a thumbnail.

## Screenshots

Everything on the camera in one grid, with RAW+JPEG pairs, picks, a reject and a selection ready to move:

![The grid of photos on the camera, grouped by day, with three picks, one reject and three photos selected](docs/images/grid.png)

The viewer, with the exposure details and the file in the info panel:

![A photo in the full-screen viewer, marked as a pick, with the info panel open](docs/images/viewer.png)

The crop editor framing a shot like a 35 mm lens:

![The crop editor with the 35 mm preset selected and the save panel beside the photo](docs/images/crop.png)

A finished move that kept a protected photo on the camera and says why:

![The transfer summary over the grid: four files moved, and one protected file copied but not deleted from the camera](docs/images/transfer.png)

Connecting while macOS's Image Capture holds the camera:

![The connect screen explaining that Image Capture has the camera, with a button to release it and connect](docs/images/connect.png)

## Install

Download the latest version from [GitHub Releases](https://github.com/logan-han/openptp/releases).

| System | File | Install |
|---|---|---|
| macOS 11 or later (Apple silicon and Intel) | `OpenPTP_<version>_universal.dmg` | Open it and drag OpenPTP to Applications |
| Debian, Ubuntu and derivatives | `openptp_<version>_amd64.deb` or `_arm64.deb` | `sudo apt install ./openptp_<version>_amd64.deb` |
| Fedora, openSUSE and other RPM distros | `openptp-<version>-1.x86_64.rpm` or `.aarch64.rpm` | `sudo dnf install ./openptp-<version>-1.x86_64.rpm` |
| Any other Linux | `openptp_<version>_amd64.AppImage` or `_aarch64.AppImage` | `chmod +x` it and run it, then [add the udev rule](packaging/linux/README.md) |

The x86_64 Linux builds run on distros from 2022 on (glibc 2.35, such as Ubuntu 22.04 and Debian 12). The aarch64 builds need glibc 2.39 (Ubuntu 24.04, Debian 13, Fedora 40 or newer).

On Linux the package and the command are called `openptp` (it shows as OpenPTP in your app menu), so `sudo apt remove openptp` or `sudo dnf remove openptp` uninstalls it.

To build it yourself, see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

### Opening OpenPTP for the first time (macOS)

Release builds aren't notarised by Apple yet, so macOS blocks the first launch:

1. Open OpenPTP from Applications. When macOS says it can't verify OpenPTP, click **Done**.
2. Open **System Settings > Privacy & Security**, scroll down to **Security** and click **Open Anyway** next to the message about OpenPTP. Confirm with your password or Touch ID.

On macOS 14 or earlier you can instead Control-click OpenPTP in Applications and choose **Open**. Or clear the download flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/OpenPTP.app
```

## First connection

### Camera settings

- **USB mode**: if your camera has a USB mode setting, choose MTP or PTP. OpenPTP speaks both; if one gives you trouble, try the other. In a mass-storage (card reader) mode the camera shows up as a drive in Finder or your file manager instead, and OpenPTP won't see it.
- **Cable**: use a USB cable that carries data. A charge-only cable may charge the camera, but the computer never sees it. Plug straight into the computer rather than through a hub.
- Make sure the camera is switched on.

### macOS

macOS's Image Capture service (`ptpcamerad`) claims every camera the moment it's plugged in, which stops other apps from opening it. When that happens OpenPTP says the camera is in use and offers **Release camera and connect**: it stops `ptpcamerad` (no admin password needed) and connects before macOS restarts it. To have OpenPTP do this every time, tick **Do this automatically** there, or turn on **Release the camera from Image Capture automatically** in Settings.

To stop Photos opening every time you plug the camera in, open Image Capture with the camera connected, select the camera in the sidebar and set **Connecting this camera opens** (bottom left of the window) to **No application**. Image Capture still claims the camera, so OpenPTP still needs to release it.

### Linux

- The .deb and .rpm packages install a udev rule that lets your desktop session open the camera without root. If OpenPTP says it doesn't have permission, unplug the camera and plug it back in. If it still says so, run the one-line command its message shows, then unplug the camera and plug it back in once more.
- The AppImage can't install that rule; [add it by hand](packaging/linux/README.md) once.
- If OpenPTP says the camera is in use, your file manager has probably mounted it. **Release camera and connect** unmounts it for you. If that doesn't work, click the eject button next to the camera in the file manager's sidebar, or run `gio mount -s gphoto2; gio mount -s mtp`, then try again.

More help: [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

## Using OpenPTP

Connect the camera, pick it in OpenPTP, and the grid fills with everything on it. Select shots with the mouse or keyboard, then **Move**, **Copy** or **Delete**. Press Space to look closer, mark keepers and rejects as you go, and crop from the viewer. No camera to hand? Click **Try the demo camera** on the connect screen.

### Keyboard shortcuts

Use Cmd on macOS and Ctrl on Linux. In the grid:

| Key | Action |
|---|---|
| Arrow keys | Move between photos |
| Home, End, Page Up, Page Down | Jump through the grid |
| Shift+arrow keys | Extend the selection |
| Space or Enter | Open the viewer |
| Cmd/Ctrl+A | Select all |
| Esc | Clear the selection |
| P | Mark as pick |
| X | Mark as reject |
| U | Clear the mark |
| Delete or Backspace | Delete from the camera |
| Cmd/Ctrl+R | Refresh from the camera |
| Cmd/Ctrl+, | Settings |
| ? | Show all shortcuts |

In the viewer:

| Key | Action |
|---|---|
| Left and Right arrows | Previous and next photo |
| Home, End | First and last photo |
| I | Show or hide photo info |
| Z | Zoom in and out (or double-click) |
| C | Crop |
| P, X, U | Pick, reject, clear the mark |
| Delete or Backspace | Delete from the camera |
| Esc or Space | Close the viewer |

In the crop editor:

| Key | Action |
|---|---|
| Arrow keys | Move the crop (Shift for bigger steps) |
| R, Shift+R | Rotate clockwise, anticlockwise |
| F | Flip left to right |
| X | Swap portrait and landscape |
| Enter | Save the crop |
| Esc | Cancel |

## How Move keeps your photos safe

OpenPTP deletes a photo from the camera only once it's safely on your computer:

1. It copies the file to a hidden temporary file (`.<name>.openptp-part`) in the destination folder.
2. It flushes the data to disk (fsync) and checks the size matches the camera's.
3. It renames the file into place. Existing files are never overwritten unless you choose **Replace it** under **When a file is already there** in Settings.
4. Only then does it delete the camera's copy.

If any step fails or you cancel, the photo stays on the camera and the temporary file is removed. If the same file is already in the destination, Copy skips it and Move checks it matches before deleting from the camera. Protected files and cameras that can't delete over USB keep their photos; OpenPTP says so. OpenPTP only ever deletes files from the camera, never folders. Cropping never changes the original, and **Delete the original from the camera after saving** deletes only after the crop is saved.

## Privacy

OpenPTP works entirely offline. It makes no network requests and has no accounts, telemetry or analytics. Your photos go only where you send them, and logs stay on your computer.

## Troubleshooting and development

- [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md): camera not detected, "Image Capture is using the camera", Linux permissions, slow transfers, logs and bug reports.
- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): building, testing, the demo camera and releasing.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how OpenPTP works, how it talks to cameras, and device notes for the cameras it was developed against.

## Licence

[MIT](LICENSE). OpenPTP is an independent project, not affiliated with or endorsed by any camera maker. Camera names are trademarks of their owners.
