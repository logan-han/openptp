# Changelog

What changed in each release of OpenPTP, newest first. The release workflow takes a version's notes from its section here: they open the release notes on GitHub, and they are what OpenPTP's update prompt shows. Write them for the people who use OpenPTP, as a short list, under a `## <version>` heading.

## 0.2.0

**On Linux, this version needs Ubuntu 24.04, Debian 13, Fedora 40 or newer.** On anything older the AppImage won't open once it has updated, so choose Later there and stay on 0.1.1.

- Zooming in now shows every pixel of the photo, so you can check the focus.
- RAW files of every kind can be viewed and cropped, not only DNG: CR2, CR3, NEF, ARW, RAF, ORF, RW2, PEF and more. OpenPTP uses the JPEG the camera saves inside them.
- Photos you've copied to this computer carry a small folder mark, now and the next time you connect the camera. New shows only the rest.
- Before Move deletes a photo from the camera, it reads the copy back from the disk and checks that it's exactly what the camera sent.
- OpenPTP tells you before a transfer starts when the disk hasn't enough room for it, and the computer no longer goes to sleep while one is running.
- Copy diagnostics leaves out the camera's serial number, so it doesn't end up in a public bug report.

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
