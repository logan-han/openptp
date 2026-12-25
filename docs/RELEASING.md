# Releasing OpenPTP

A release is a tag. `.github/workflows/release.yml` builds OpenPTP for macOS and Linux, signs the in-app updates and attaches everything to a draft GitHub release, then checks the draft. You publish it by hand. From then on:

- copies of OpenPTP find the new version at their next daily check (or **Settings > About > Check for updates**) and install it themselves;
- the Homebrew tap (`logan-han/homebrew-tap`) picks up the new disk image within 6 hours;
- Gear Lever, on SteamOS and other Linux desktops, finds the new AppImage by its file name.

None of this needs the paid Apple Developer Program: macOS builds are ad-hoc signed, and people approve the first launch once in **Privacy & Security** (see the [README](../README.md#opening-openptp-for-the-first-time-macos)).

## What a release holds

| File | For |
|---|---|
| `OpenPTP_<version>_universal.dmg` | macOS (Apple silicon and Intel): downloads and the Homebrew cask |
| `OpenPTP_<version>_universal.app.tar.gz` and `.sig` | macOS in-app updates |
| `openptp_<version>_amd64.AppImage` and `.sig` | Linux x86_64 (SteamOS, Gear Lever), and its in-app updates |
| `openptp_<version>_amd64.deb` and `.sig`, `openptp-<version>-1.x86_64.rpm` and `.sig` | Debian and RPM distros on x86_64, and their in-app updates |
| `openptp_<version>_aarch64.AppImage`, `openptp_<version>_arm64.deb`, `openptp-<version>-1.aarch64.rpm`, each with `.sig` | The same on aarch64 |
| `60-openptp-camera.rules` | The udev rule, for AppImage users |
| `latest.json` | What the in-app updater reads: the version, the notes and, for each platform, a download URL and signature |

Keep these names. The Homebrew cask, Gear Lever (`openptp_*_amd64.AppImage`), the README and the check in the release workflow all look for them.

## One-time setup

### The updater key

In-app updates are signed with a minisign key pair.

- The public key is `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. Every copy of OpenPTP carries it and installs only updates signed with the matching private key. That check can't be turned off, so the private key and its password must never be published or lost: without them, no copy already out there can update itself again.
- The release workflow reads the private key and its password from the repository secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. It stops straight away when they're missing, and its last job fails if they don't match the public key in `tauri.conf.json`.
- A fork that publishes its own builds needs its own pair (`pnpm tauri signer generate`), its own public key in `tauri.conf.json` and those two secrets set on its repository.

Only release builds create the signed update files: `src-tauri/tauri.updater.conf.json` turns on `bundle.createUpdaterArtifacts`, and only the release workflow passes it (`--config src-tauri/tauri.updater.conf.json`). Builds without it, such as `pnpm tauri build` and CI, need no key.

### The Homebrew tap

The tap is kept in this repository under [`packaging/homebrew`](../packaging/homebrew/README.md): the cask, its README and the workflow that updates the cask. Create `logan-han/homebrew-tap` from it once, as its README describes.

### Signing and notarising with Apple (optional)

Without these, the macOS app is ad-hoc signed (`bundle.macOS.signingIdentity` is `-`) and not notarised. With a paid Apple Developer account you can add these repository secrets, and the release workflow signs and notarises the app:

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | Your Developer ID Application certificate exported as .p12, base64 on one line: `openssl base64 -A -in cert.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | The .p12 export password |
| `APPLE_SIGNING_IDENTITY` | Optional. Defaults to the certificate's "Developer ID Application" identity |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Notarisation with an Apple ID and an app-specific password |
| `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_P8` | Or notarisation with an App Store Connect API key: issuer ID, key ID and the contents of the .p8 file |

The workflow only passes these to the build when `APPLE_CERTIFICATE` is set.

## Making a release

1. **Write the notes.** Add a `## <version>` section at the top of [`CHANGELOG.md`](../CHANGELOG.md): a short list of what changed, for the people who use OpenPTP. It opens the release notes on GitHub and is what the update prompt shows. The workflow stops if the section is missing.
2. **Set the version** in all three places, then let `Cargo.lock` follow:
   - `src-tauri/tauri.conf.json`: `version`
   - `package.json`: `version`
   - `Cargo.toml`: `[workspace.package]` `version`

   ```sh
   cargo check
   ```

3. **Commit and push** to `main`, and wait for CI to pass.
4. **Tag and push the tag:**

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

5. **The workflow runs** (Actions tab, "Release"):
   - **Draft release** checks that the tag and the three versions agree, that the updater key is set and that `CHANGELOG.md` has notes for the version. It creates a draft release named "OpenPTP 0.2.0" (the notes, then install instructions from `.github/release-notes.md`) and attaches the udev rule. Run again for the same version, it reuses the draft.
   - **Build** runs on three runners: macOS (universal, `--target universal-apple-darwin`), and Linux x86_64 and aarch64 on Ubuntu 24.04 (so the Linux bundles need glibc 2.39). Each uploads its bundles and their `.sig` files to the draft and adds its platforms to the draft's `latest.json`.
   - **Check the draft** downloads everything and runs [`scripts/check-release.py`](../scripts/check-release.py): every file above is there under its usual name, and `latest.json` has this version, its notes and the entries `darwin-aarch64`, `darwin-x86_64`, `linux-x86_64` and `linux-aarch64` with their `-app`, `-appimage`, `-deb` and `-rpm` variants. Each entry must point at the right file of this release and carry a signature that names this version and verifies against the public key in `tauri.conf.json`.
6. **Look over the draft** on the Releases page. To read its `latest.json`:

   ```sh
   gh release download v0.2.0 -p latest.json -O - | jq '{version, notes, platforms: (.platforms | keys)}'
   ```

   You can edit the release notes on GitHub, but the update prompt shows the notes in `latest.json`, which came from `CHANGELOG.md`.
7. **Publish** the draft. Its tag is created on publishing if it doesn't exist yet (a run started by hand), at the commit that was built. From that moment `https://github.com/logan-han/openptp/releases/latest/download/latest.json`, the address every copy of OpenPTP asks, names the new version.
8. **Homebrew** updates itself within 6 hours. To update the cask now:

   ```sh
   gh workflow run update-cask.yml -R logan-han/homebrew-tap
   ```

Running the Release workflow by hand from the Actions tab does the same for the version currently in the files.

### When something goes wrong

- **Check the draft fails because `latest.json` is missing a platform.** The three build jobs each rewrite `latest.json`, and the upload retries when two collide; rarely, one can still lose. Re-run that platform's build job from the workflow run's page: it uploads its files again and adds itself back, and the check runs again.
- **A signature doesn't verify.** The `TAURI_SIGNING_PRIVATE_KEY` secret isn't the key whose public half is in `tauri.conf.json`. Set the right one and re-run all jobs: the draft is reused and every file is replaced.
- **"A public key has been found, but no private key"** in a build means the signing secrets are missing for that run.
- **A broken release went out.** Release a fixed version with a higher number. Copies only ever move to a newer version, so publishing an older one or deleting the broken release doesn't take back an update already installed.

## How the in-app updates work

- The UI (`src/store/appStore.ts`, `src/lib/backend/tauri.ts`) asks `tauri-plugin-updater` for `latest.json` at launch, at most once a day (it remembers the last check in localStorage), and whenever **Settings > About > Check for updates** is clicked. Problems with the daily check only go to the log; a check from Settings shows them.
- The updater looks for its platform's entry: `darwin-aarch64-app` or `darwin-x86_64-app` on macOS, and `linux-<arch>-appimage`, `-deb` or `-rpm` on Linux depending on which package the program came from, falling back to `darwin-<arch>` or `linux-<arch>`. tauri-action writes all of them. The download URLs are GitHub API asset URLs, which allow 60 requests an hour from one address without signing in, far more than one copy needs.
- It downloads the update and checks it against the public key and, because `requireSignedVersion` is on, that the signature names the version `latest.json` announced, so an old signed file can't be passed off as a new version. Then it installs it: the .app bundle on macOS, the AppImage file in place, or the .deb or .rpm through `pkexec`, which asks for a password. OpenPTP restarts through `tauri-plugin-process`, which closes the camera cleanly first.
- OpenPTP never installs while a transfer or a delete runs, and starts no transfer or delete while an update installs.
- The updater isn't even started in the self-test, in debug builds and `tauri dev`, in a Flatpak (`FLATPAK_ID` or `/.flatpak-info`; Flatpak updates the app) or in a copy that doesn't run from the .app, AppImage, .deb or .rpm of a release, such as a build from source (`src-tauri/src/updates.rs`). Settings says which.

### Trying an update locally

Updates are off in debug builds, so try them with a release build that asks a server on your computer, signed with a throwaway key rather than the real one:

```sh
pnpm tauri signer generate -w /tmp/test-updater.key -p test --ci
pnpm tauri build --bundles app --config '{"identifier": "life.han.openptp.updatetest", "plugins": {"updater": {"pubkey": "<contents of /tmp/test-updater.key.pub>", "endpoints": ["http://127.0.0.1:8765/latest.json"], "dangerousInsecureTransportProtocol": true}}}'
```

Sign any `.app.tar.gz` with `TAURI_SIGNING_PRIVATE_KEY="$(cat /tmp/test-updater.key)" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=test pnpm tauri signer sign --app-version 0.9.0 <file>`, write a `latest.json` that offers 0.9.0 with that file's URL and signature under `darwin-aarch64-app`, serve the folder with `python3 -m http.server 8765 --bind 127.0.0.1` and open `target/release/bundle/macos/OpenPTP.app`. The test identifier keeps its settings and storage apart from your real OpenPTP; delete `~/Library/*/life.han.openptp.updatetest` afterwards.

### Changing the key

If the private key leaks, make a new pair, put the new public key in `tauri.conf.json` and release that version signed with the **old** key: copies install it, and from then on accept only the new key. For that one release the workflow's last check fails on the signatures, since it checks them against the new key; check them against the old one by hand with `scripts/check-release.py --config <a copy of tauri.conf.json holding the old public key>` before publishing. Then replace the two repository secrets with the new key. If the old key is lost instead, that route is closed, and everyone has to download the next version by hand.

## Pinned actions

Both workflows run every action from a fixed commit rather than a tag, because the release build hands the updater key to one of them: a tag that someone moves can't change what runs. The comment after each commit names its version. Dependabot (`.github/dependabot.yml`) proposes newer ones once a month, in one pull request. Look through what changed before merging it, `tauri-apps/tauri-action` above all.

## Runner images

Both Linux release builds run on Ubuntu 24.04 (`ubuntu-24.04` and `ubuntu-24.04-arm`), so the bundles need its glibc, 2.39, or newer, and the AppImages carry its WebKitGTK. Building on a newer Ubuntu raises that minimum: change it in the [README](../README.md#other-linux) and the [release notes](../.github/release-notes.md) too, and say so first thing in that version's notes. An AppImage updates itself on a system that is too old for the new one, and then doesn't open.
