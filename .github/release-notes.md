## Install

**macOS 11 or later** (Apple silicon and Intel): download `GRab_VERSION_universal.dmg`, open it and drag GRab to Applications. If macOS says it can't verify GRab, see [Opening GRab for the first time](REPO_URL#opening-grab-for-the-first-time-macos).

**Linux** (x86_64 and aarch64):

- Debian, Ubuntu and derivatives: `sudo apt install ./grab_VERSION_amd64.deb` (or `_arm64.deb`)
- Fedora, openSUSE and other RPM distros: `sudo dnf install ./grab-VERSION-1.x86_64.rpm` (or `.aarch64.rpm`)
- AppImage: `chmod +x grab_VERSION_amd64.AppImage` (or `_aarch64`), then run it. Install `60-grab-camera.rules` from this page too, so GRab can open the camera without root: see [manual udev rule](REPO_URL/blob/main/packaging/linux/README.md).

The .deb and .rpm packages install the udev rule for you. The package is called `grab`, so `sudo apt remove grab` or `sudo dnf remove grab` uninstalls it.

Before connecting, set the camera's USB connection mode to MTP or PTP and use a USB-C cable that carries data. See the [README](REPO_URL#readme) for first-connection tips on macOS and Linux.
