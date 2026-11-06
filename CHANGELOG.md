# Changelog

What changed in each release of OpenPTP, newest first. The release workflow takes a version's notes from its section here: they open the release notes on GitHub, and they are what OpenPTP's update prompt shows. Write them for the people who use OpenPTP, as a short list, under a `## <version>` heading.

## 0.1.1

- Photos show up newest first while OpenPTP is still reading the camera, and you can open, select, copy, move, delete and crop them straight away.
- Connecting a camera again is almost instant when nothing on it has changed since last time.
- Simpler selection: the pick and reject marks are gone. In the viewer, press S or click Select to select the photo shown, then close the viewer to act on everything you selected.
- OpenPTP waits for a camera to settle after it's plugged in, so a camera that drops off USB for a moment while it gets ready still connects.
- Cameras that only allow copying over USB show Copy only, with a short explanation, instead of greyed-out Move and Delete buttons. Copy what you want to keep, then delete or format in the camera itself.
- Right before deleting anything from the camera, OpenPTP checks the file again, and leaves it alone if it has changed.

## 0.1.0

The first public release.

- Browse everything on a camera that speaks PTP or MTP over USB, with RAW+JPEG pairs shown as one shot.
- Move photos to the computer (copy, verify, then delete from the camera), or just copy them.
- Delete bad shots on the camera, cull with pick and reject marks, and crop before saving.
- Install it with Homebrew on macOS, or as an AppImage, .deb or .rpm on Linux. It keeps itself up to date.
