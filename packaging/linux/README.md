# Camera access on Linux

USB device nodes (`/dev/bus/usb/BBB/DDD`) belong to root, so a normal user can't open a camera without help. [`60-openptp-camera.rules`](60-openptp-camera.rules) is a udev rule that tags cameras with `uaccess`, which tells systemd-logind to give the person signed in at the computer read and write access. It matches:

- any camera with a standard Still Image (PTP) interface (USB class 06, subclass 01, protocol 01), whatever its maker
- MTP devices that libmtp's hardware database lists (udev sets `ID_MTP_DEVICE` for them), such as Android-based cameras and phones. The database comes with libmtp, which most desktops install for their file manager's MTP support.

A camera that matches neither, such as an MTP device that libmtp only recognises by probing it, isn't covered. If OpenPTP says it doesn't have permission to open one, its message shows a rule for that camera's USB vendor ID, ready to copy into a terminal.

The .deb and .rpm packages install it as `/usr/lib/udev/rules.d/60-openptp-camera.rules` and remove it when OpenPTP is uninstalled. The AppImage can't install anything, so AppImage users add the rule once by hand.

## Install the rule by hand (AppImage)

1. Download `60-openptp-camera.rules` from the release page (it's attached next to the AppImage), or take it from this folder.
2. Install it and reload udev:

   ```sh
   sudo install -m 0644 60-openptp-camera.rules /etc/udev/rules.d/60-openptp-camera.rules
   sudo udevadm control --reload-rules
   sudo udevadm trigger --action=change --subsystem-match=usb
   ```

3. If OpenPTP still says it doesn't have permission, unplug the camera and plug it back in.

No file to hand? This writes the same rule in one go:

```sh
sudo tee /etc/udev/rules.d/60-openptp-camera.rules >/dev/null <<'EOF'
ACTION=="remove", GOTO="openptp_camera_end"
SUBSYSTEM!="usb", GOTO="openptp_camera_end"
ENV{DEVTYPE}!="usb_device", GOTO="openptp_camera_end"
ENV{ID_USB_INTERFACES}=="*:060101:*", TAG+="uaccess"
ENV{ID_MTP_DEVICE}=="1", TAG+="uaccess"
LABEL="openptp_camera_end"
EOF
sudo udevadm control --reload-rules
sudo udevadm trigger --action=change --subsystem-match=usb
```

### SteamOS

SteamOS usually needs no rule: its systemd already gives the person signed in access to any camera with a Still Image (PTP) interface. Check with `getfacl` as below first. If you do add the rule, SteamOS updates reset `/etc` unless a file in `/etc/atomic-update.conf.d/` lists what to keep, so keep it with:

```sh
echo /etc/udev/rules.d/60-openptp-camera.rules | sudo tee /etc/atomic-update.conf.d/openptp.conf
```

`sudo` needs a password; set one with `passwd` in Konsole if you haven't.

## Check that it worked

With the camera plugged in and switched on:

```sh
lsusb
```

Find the camera in the list and note its bus and device numbers (for example `Bus 001 Device 007`), then:

```sh
getfacl /dev/bus/usb/001/007
```

The output should include a line for your user, such as `user:alex:rw-`. If it doesn't:

- Check the rule is in place: `udevadm info /dev/bus/usb/001/007 | grep TAGS` should show `uaccess`.
- `uaccess` only applies to the active session at the computer itself, not over SSH. Remote desktop sessions may not count as local either.

## Systems without systemd-logind

`uaccess` needs systemd's udev and logind, which almost every desktop distro uses (Ubuntu, Debian, Fedora, openSUSE, Arch and their derivatives). Without them, grant access through a group instead: in your copy of the rule, replace each `TAG+="uaccess"` with `MODE="0660", GROUP="plugdev"`, then add yourself to that group and sign out and back in:

```sh
sudo groupadd -f plugdev
sudo usermod -aG plugdev "$USER"
```

## Remove the rule

For a hand-installed rule:

```sh
sudo rm /etc/udev/rules.d/60-openptp-camera.rules
sudo udevadm control --reload-rules
```

The packages remove theirs on uninstall: `sudo apt remove openptp` or `sudo dnf remove openptp`.

## Package and program names

On Linux the package and the program are both called `openptp`, while menus and the window still say OpenPTP. Tauri builds Linux package names from the product name in kebab case (OpenPTP would become `open-ptp`), so [`src-tauri/tauri.linux.conf.json`](../../src-tauri/tauri.linux.conf.json) sets the product name to `openptp` for Linux builds only, and the [`openptp.desktop`](openptp.desktop) template keeps `Name=OpenPTP` in the menu entry.

| What | Name |
|---|---|
| .deb | `openptp_<version>_amd64.deb` (or `_arm64`), package `openptp` |
| .rpm | `openptp-<version>-1.x86_64.rpm` (or `.aarch64`), package `openptp` |
| AppImage | `openptp_<version>_amd64.AppImage` (or `_aarch64`) |
| Program | `/usr/bin/openptp` |
| Menu entry | `/usr/share/applications/openptp.desktop`, shown as OpenPTP |

## Files here

| File | Purpose |
|---|---|
| `60-openptp-camera.rules` | The udev rule, shipped in the .deb and .rpm and attached to each release |
| `post-install.sh` | Post-install script for the .deb and .rpm: re-applies udev rules so a camera that's already plugged in works without replugging |
| `openptp.desktop` | Template for the menu entry in the .deb, .rpm and AppImage: Tauri's default with the name OpenPTP |

`scripts/linux-docker-build.sh` builds the packages in Docker and checks they contain the rule; see [docs/DEVELOPMENT.md](../../docs/DEVELOPMENT.md).
