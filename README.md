<p align="center">
  <img src="packaging/icon/app-icon-1024.png" alt="OpenPTP icon" width="128" height="128">
</p>

# OpenPTP

Move, cull and crop photos on any camera that speaks PTP or MTP over USB, on macOS and Linux. Like [OpenMTP](https://github.com/ganeshrvel/openmtp), but for cameras.

OpenPTP shows everything on the camera and gets your photos onto the computer safely: copy, check, and only then delete from the camera. It also previews photos full screen, deletes bad shots in place and crops before saving.

## Why

Many cameras have no USB mass-storage mode, so they never show up as a drive. Over USB they only speak PTP or MTP, the protocols cameras and phones use to share files. Windows handles those in File Explorer, but macOS and Linux have no good way to move, delete and crop the files on a camera: macOS only offers Image Capture and Photos, and Linux file managers (gvfs, KIO) can be slow and unreliable with cameras. OpenPTP is a proper file manager for your camera.

## Features

- **Browse** all of the camera's storage, memory cards and internal memory alike, in one fast grid. Photos show up newest first as the camera is read, so you can start on a big card straight away.
- **Preview** photos full screen with their exposure details, RAW files included, and zoom to 100% to check the focus.
- **Move** photos to the computer: copy, verify, then delete from the camera. Or just **Copy**.
- **Delete** bad shots on the camera without copying them first.
- **Cull** as you go: flick through full screen, press S on each shot you don't want, then close the viewer and delete them together.
- **Crop** before saving: freely, to a fixed shape such as 1:1 or 16:9, or to frame like a longer lens (35, 50, 85 or 135 mm, full-frame equivalent), worked out from the focal length each photo records.
- **RAW+JPEG pairs** show as one shot and move together.
- **New photos** at a glance: what you've already copied carries a mark, and **New** shows only the rest.
- **Organise** copies into folders by date, by year then date, in the camera's own folders, or all in one folder.
- **Demo camera**: "OpenPTP Demo Camera" holds sample photos, so you can try everything without a camera.
- **Private**: no accounts, no telemetry. The only thing it asks the internet is whether there's a new version.

## Compatibility

OpenPTP should work with any camera that has a USB Still Image (PTP) or MTP interface. It checks what each camera supports when it connects. Some cameras only allow copying over USB, whichever app you use: OpenPTP detects this and shows **Copy only**, and you delete or format in the camera itself (see [Using OpenPTP](#using-openptp)).

It was developed against the Ricoh GR IV and handles that camera's documented USB quirks (see the [device notes](docs/ARCHITECTURE.md#device-notes-ricoh-gr-iv)). On a real GR IV (firmware 1.20), browsing, previews and copying work; that camera only allows copying over USB, so it shows Copy only. Reports for any camera are welcome, whether it works or not: [fill in a camera report](https://github.com/logan-han/openptp/issues/new?template=camera-report.yml).

Previews and crops work on JPEG, PNG and RAW files, and RAW+JPEG pairs use the JPEG. A RAW file on its own (DNG, CR2, CR3, NEF, ARW, RAF, ORF, RW2, PEF and others) shows the JPEG the camera saves inside it, and is cropped from that; some cameras save a smaller one there than the RAW itself. HEIF files show only a thumbnail.

## Screenshots

Everything on the camera in one grid, with RAW+JPEG pairs and three photos selected:

![The grid of photos on the camera, grouped by day, with three photos selected](docs/images/grid.png)

The viewer, with the photo selected and the exposure details and the file in the info panel:

![A photo in the full-screen viewer, selected, with the info panel open](docs/images/viewer.png)

The crop editor framing a shot like a 35 mm lens:

![The crop editor with the 35 mm preset selected and the save panel beside the photo](docs/images/crop.png)

A finished move that kept a protected photo on the camera and says why:

![The transfer summary over the grid: four files moved, and one protected file copied but not deleted from the camera](docs/images/transfer.png)

Connecting while macOS's Image Capture holds the camera:

![The connect screen explaining that Image Capture has the camera, with a button to release it and connect](docs/images/connect.png)

## Install

Every release is on [GitHub Releases](https://github.com/logan-han/openptp/releases), and OpenPTP keeps itself up to date once installed (see [Updates](#updates)).

### macOS

OpenPTP runs on macOS 11 or later, on Apple silicon and Intel. With [Homebrew](https://brew.sh):

```sh
brew install --cask logan-han/tap/openptp
```

Or download `OpenPTP_<version>_universal.dmg` from the [latest release](https://github.com/logan-han/openptp/releases/latest), open it and drag OpenPTP to Applications.

### Opening OpenPTP for the first time (macOS)

OpenPTP isn't notarised by Apple, so macOS stops it the first time it opens, whether it came from Homebrew or the disk image. Allow it once:

1. Open OpenPTP from Applications. When macOS says it can't verify OpenPTP, click **Done**.
2. Open **System Settings > Privacy & Security**, scroll down to **Security** and click **Open Anyway** next to the message about OpenPTP. Confirm with your password or Touch ID.

Updates that OpenPTP installs itself don't need this again. On macOS 14 or earlier you can instead Control-click OpenPTP in Applications and choose **Open**, or clear the download flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/OpenPTP.app
```

### SteamOS (Steam Machine, Steam Deck)

In Desktop Mode:

1. Install **Gear Lever** from Discover.
2. Download `openptp_<version>_amd64.AppImage` from the [latest release](https://github.com/logan-han/openptp/releases/latest).
3. Open the AppImage with Gear Lever (drag it onto Gear Lever's window, for example) and add it to the app menu. Gear Lever keeps it in your home folder, which SteamOS updates leave alone.
4. To have Gear Lever keep it up to date too, open OpenPTP in Gear Lever and set its update source to **GitHub**, with the repository `logan-han/openptp` and the file name `openptp_*_amd64.AppImage`.

Camera access usually works straight away: SteamOS's systemd gives the person signed in access to any camera with a standard PTP interface (its `uaccess` rule). If OpenPTP says it doesn't have permission, find the camera with `lsusb` and check its device with `getfacl` (see [Check that it worked](packaging/linux/README.md#check-that-it-worked)). If your user isn't listed, [add the udev rule](packaging/linux/README.md#install-the-rule-by-hand-appimage) and [keep it through SteamOS updates](packaging/linux/README.md#steamos).

### Other Linux

| System | File | Install |
|---|---|---|
| Debian, Ubuntu and derivatives | `openptp_<version>_amd64.deb` or `_arm64.deb` | `sudo apt install ./openptp_<version>_amd64.deb` |
| Fedora, openSUSE and other RPM distros | `openptp-<version>-1.x86_64.rpm` or `.aarch64.rpm` | `sudo dnf install ./openptp-<version>-1.x86_64.rpm` |
| Any other Linux | `openptp_<version>_amd64.AppImage` or `_aarch64.AppImage` | `chmod +x` it and run it, then [add the udev rule](packaging/linux/README.md) |

The .deb and .rpm packages install the udev rule that lets OpenPTP open cameras without root. The x86_64 and aarch64 builds need glibc 2.39 (Ubuntu 24.04, Debian 13, Fedora 40 or newer).

On Linux the package and the command are called `openptp` (it shows as OpenPTP in your app menu), so `sudo apt remove openptp` or `sudo dnf remove openptp` uninstalls it.

To build it yourself, see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

### Updates

OpenPTP looks for a new version once a day when it starts, and **Settings > About** shows the version and checks whenever you ask. When there is one, it shows the release notes: **Update** downloads it, checks that it was signed by the OpenPTP project and installs it, then OpenPTP restarts. **Later** puts it off until the next day's check. OpenPTP never updates while a transfer is running.

- **macOS**: the new version replaces the app in Applications.
- **AppImage**: the new version replaces the AppImage file where it is.
- **.deb and .rpm**: OpenPTP installs the new package, so your system asks for your password.

A copy that Flatpak installed is updated by Flatpak, and a copy built from source doesn't update itself.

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

Connect the camera, choose it in OpenPTP, and the grid fills with everything on it, newest first, as the camera is read. You don't have to wait for it to finish: the photos already shown can be opened, selected, copied, moved, deleted and cropped straight away. When you connect a camera again and nothing on it has changed, everything shows at once from what OpenPTP read last time.

Select photos with the mouse or keyboard (the tick on a photo adds it to the selection), then **Move**, **Copy** or **Delete** them. To cull, press Space to open the viewer and flick through with the arrow keys: **S** (or **Select**) selects the photo shown. Select the bad shots, close the viewer, and the grid shows them selected, ready to delete together. Delete, Copy, Move and Crop in the viewer act on the photo shown. Press **Z** or double-click to see it at 100%, one pixel of the photo to one pixel of the screen, and drag to look around. No camera to hand? Click **Try the demo camera** on the connect screen.

Photos you've copied to this computer carry a small folder mark, now and whenever you connect the camera again. **New**, beside the kinds above the grid, shows only the ones without it, so on a camera you copy from but don't clear you can pick up where you left off: turn on **New**, select everything and press **Copy**. A RAW+JPEG pair counts as new until both of its files have been copied.

Some cameras only allow copying over USB. For those, the title bar shows **Copy only** and OpenPTP offers **Copy** without Move or Delete. A short note explains this the first time the camera connects, and clicking **Copy only** shows it again. Copy what you want to keep, then delete or format in the camera itself.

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
| Delete or Backspace | Delete from the camera |
| Cmd/Ctrl+R | Refresh from the camera |
| Cmd/Ctrl+, | Settings |
| ? | Show all shortcuts |

In the viewer:

| Key | Action |
|---|---|
| Left and Right arrows | Previous and next photo |
| Home, End | First and last photo |
| S | Select or deselect the photo |
| I | Show or hide photo info |
| Z | Zoom in and out (or double-click) |
| C | Crop |
| Delete or Backspace | Delete the photo from the camera |
| Esc or Space | Close the viewer, keeping the selection |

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
2. It flushes the data to disk (fsync), checks the size matches the camera's, then reads the file back from the disk and checks that it's exactly what the camera sent.
3. It renames the file into place. Existing files are never overwritten unless you choose **Replace it** under **When a file is already there** in Settings.
4. Only then does it delete the camera's copy.

If any step fails or you cancel, the photo stays on the camera and the temporary file is removed. If the same file is already in the destination, Copy skips it and Move checks it matches before deleting from the camera. Protected photos stay on the camera, and so does any photo the camera turns down deleting; OpenPTP says so. OpenPTP only ever deletes files from the camera, never folders. Cropping never changes the original, and **Delete the original from the camera after saving** deletes only after the crop is saved.

Before a transfer starts, OpenPTP checks that the disk has room for it. While one runs, it keeps the computer from going to sleep by itself.

## Privacy

OpenPTP has no accounts, telemetry or analytics. Its only network requests are about updates: once a day, and whenever you ask in Settings, it downloads a small file from GitHub Releases that names the newest version (GitHub sees your IP address, as with any download), and it downloads an update only when you choose **Update**. Your photos go only where you send them, and logs stay on your computer. So does the list OpenPTP keeps of what it has copied from each camera (names, sizes and the time each photo was taken), which is how it knows what's new.

## Troubleshooting and development

- [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md): camera not detected, "Image Capture is using the camera", Linux permissions, Copy only cameras, copied photos that show as new, full disks, slow transfers, logs and bug reports.
- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): building, testing and the demo camera.
- [docs/RELEASING.md](docs/RELEASING.md): making a release, the in-app updates and the Homebrew tap.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how OpenPTP works, how it talks to cameras, and device notes for the cameras it was developed against.

## Licence

[MIT](LICENSE). OpenPTP is an independent project, not affiliated with or endorsed by any camera maker. Camera names are trademarks of their owners.
