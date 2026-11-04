# logan-han/homebrew-tap

The Homebrew tap for [OpenPTP](https://github.com/logan-han/openptp): move, cull and crop photos on any camera that speaks PTP or MTP over USB.

## Install

```sh
brew install --cask logan-han/tap/openptp
```

OpenPTP runs on macOS 11 or later, on Apple silicon and Intel (one universal app).

### Opening it the first time

OpenPTP isn't notarised by Apple, so macOS stops it the first time it opens. To allow it, once:

1. Open OpenPTP from Applications. When macOS says it can't verify OpenPTP, click **Done**.
2. Open **System Settings > Privacy & Security**, scroll down to **Security** and click **Open Anyway** next to the message about OpenPTP. Confirm with your password or Touch ID.

Homebrew no longer has a `--no-quarantine` option, and the cask doesn't remove the download flag for you: macOS asks once, and the app's own updates keep it approved.

## Updates

OpenPTP updates itself: it checks once a day when it starts, and **Settings > About > Check for updates** checks whenever you like. The cask says `auto_updates true`, so `brew upgrade` skips OpenPTP once it has updated itself. If Homebrew gets to a new version first, it installs the new download instead, and macOS asks once more before opening it, as it did the first time.

## Uninstall

```sh
brew uninstall --cask openptp
```

`brew uninstall --zap --cask openptp` also removes OpenPTP's settings, cache and logs (in `~/Library`, under `life.han.openptp`). It never touches the photos you copied.

## How this tap stays current

[`.github/workflows/update-cask.yml`](.github/workflows/update-cask.yml) runs every 6 hours and when started by hand. It reads the newest published release of logan-han/openptp through the GitHub API, and when its version or the disk image's SHA-256 differs from [`Casks/openptp.rb`](Casks/openptp.rb), it downloads `OpenPTP_<version>_universal.dmg`, writes the new `version` and `sha256` into the cask and commits with the repository's own `GITHUB_TOKEN`. Drafts and pre-releases never count.

To update straight after publishing a release:

```sh
gh workflow run update-cask.yml -R logan-han/homebrew-tap
```

GitHub pauses scheduled workflows in a public repository after 60 days without activity. If OpenPTP hasn't had a release for that long, the Actions tab says the workflow is disabled: enable it there, or run it by hand as above.

## Setting up this repository

This tap lives in the OpenPTP repository under [`packaging/homebrew`](https://github.com/logan-han/openptp/tree/main/packaging/homebrew). To create `logan-han/homebrew-tap` from it:

```sh
cp -R packaging/homebrew /tmp/homebrew-tap
cd /tmp/homebrew-tap
git init -b main
git add -A
git commit -m "Add the OpenPTP cask"
gh repo create logan-han/homebrew-tap --public --source . --push
```

The repository must be public and named `homebrew-tap` for `logan-han/tap` to find it. The workflow asks for `contents: write` itself, so the repository needs no secrets. The cask starts at version 0.1.0 with a placeholder `sha256`: once OpenPTP 0.1.0 is published, run the workflow and it fills in the real one.

To check a change to the cask before pushing it (Homebrew 7 audits only casks from taps you trust):

```sh
brew tap logan-han/tap
brew trust logan-han/tap
brew style --cask logan-han/tap/openptp
brew audit --cask --strict logan-han/tap/openptp
```
