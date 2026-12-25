## Install

**macOS 11 or later** (Apple silicon and Intel): `brew install --cask logan-han/tap/openptp`, or download `OpenPTP_VERSION_universal.dmg`, open it and drag OpenPTP to Applications. macOS asks once before opening it: see [Opening OpenPTP for the first time](REPO_URL#opening-openptp-for-the-first-time-macos).

**SteamOS** (Steam Machine, Steam Deck): download `openptp_VERSION_amd64.AppImage` and add it with Gear Lever from Discover; see [SteamOS](REPO_URL#steamos-steam-machine-steam-deck).

**Other Linux** (x86_64 and aarch64, on Ubuntu 24.04, Debian 13, Fedora 40 or newer):

- Debian, Ubuntu and derivatives: `sudo apt install ./openptp_VERSION_amd64.deb` (or `_arm64.deb`)
- Fedora, openSUSE and other RPM distros: `sudo dnf install ./openptp-VERSION-1.x86_64.rpm` (or `.aarch64.rpm`)
- AppImage: `chmod +x openptp_VERSION_amd64.AppImage` (or `_aarch64`), then run it. Install `60-openptp-camera.rules` from this page too, so OpenPTP can open the camera without root: see [manual udev rule](REPO_URL/blob/main/packaging/linux/README.md).

The .deb and .rpm packages install the udev rule for you. The package is called `openptp`, so `sudo apt remove openptp` or `sudo dnf remove openptp` uninstalls it.

Already have OpenPTP? It offers this version by itself within a day, or check now in **Settings > About**.

OpenPTP should work with any camera that speaks PTP or MTP over USB; see [Compatibility](REPO_URL#compatibility). Before connecting, set the camera's USB mode to MTP or PTP if it has that setting, and use a USB cable that carries data. See the [README](REPO_URL#readme) for first-connection tips on macOS and Linux.
