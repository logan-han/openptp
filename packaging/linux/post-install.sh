#!/bin/sh
# Post-install script for the OpenPTP .deb and .rpm packages.
#
# The package installs /usr/lib/udev/rules.d/60-openptp-camera.rules. udev picks up new rule
# files by itself, but a camera that is already plugged in keeps its old permissions until it
# is replugged, so re-apply the rules to connected USB devices now. Failures are ignored on
# purpose: udev isn't running in containers, chroots or image builds, and the rule still
# applies the next time a camera is plugged in.
set -e

if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
    udevadm trigger --action=change --subsystem-match=usb --property-match=DEVTYPE=usb_device >/dev/null 2>&1 || true
fi

exit 0
