#!/usr/bin/env python3
"""Check a draft release's files and its latest.json before the release is published.

Usage: scripts/check-release.py --version 0.2.0 --repo logan-han/openptp --dir DIR
                                [--config src-tauri/tauri.conf.json]

DIR holds every file attached to the release, as downloaded, plus assets.json: the release's
asset list from the GitHub API (a JSON array of objects with "id" and "name").

It fails unless:
- the files OpenPTP's install instructions, the Homebrew cask and Gear Lever look for are there,
  under their usual names (openptp_<version>_amd64.AppImage and so on);
- latest.json announces this version, with release notes, and has an entry for macOS on Apple
  silicon and Intel (darwin-aarch64, darwin-x86_64 and their -app variants) and for Linux on
  x86_64 and aarch64 (linux-x86_64, linux-aarch64 and their -appimage, -deb and -rpm variants);
- each entry points at the right file of this release, and its signature is the one in the
  file's .sig, names this version and verifies against the updater's public key (in
  tauri.conf.json) with minisign. A release signed with another key would install for nobody.

Exit status 0 when everything checks out, 1 otherwise (each problem is printed as a GitHub
Actions error), 2 for wrong arguments.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import json
import re
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime
from pathlib import Path

API_ASSET_URL = re.compile(r"^https://api\.github\.com/repos/(?P<repo>[^/]+/[^/]+)/releases/assets/(?P<id>\d+)$")


def release_files(version: str) -> dict[str, str]:
    """The updater file each latest.json entry must point at, by platform key."""
    mac = f"OpenPTP_{version}_universal.app.tar.gz"
    files = {
        "darwin-aarch64": mac,
        "darwin-x86_64": mac,
        "darwin-aarch64-app": mac,
        "darwin-x86_64-app": mac,
    }
    for arch, appimage, deb, rpm in (("x86_64", "amd64", "amd64", "x86_64"), ("aarch64", "aarch64", "arm64", "aarch64")):
        files[f"linux-{arch}"] = f"openptp_{version}_{appimage}.AppImage"
        files[f"linux-{arch}-appimage"] = f"openptp_{version}_{appimage}.AppImage"
        files[f"linux-{arch}-deb"] = f"openptp_{version}_{deb}.deb"
        files[f"linux-{arch}-rpm"] = f"openptp-{version}-1.{rpm}.rpm"
    return files


def expected_assets(version: str) -> list[str]:
    """Every file the release must carry."""
    updater = sorted(set(release_files(version).values()))
    return sorted(
        {f"OpenPTP_{version}_universal.dmg", "60-openptp-camera.rules", "latest.json"}
        | set(updater)
        | {f"{name}.sig" for name in updater}
    )


def public_key_line(config: Path) -> str:
    """The key line ("RW...") of the updater's minisign public key in tauri.conf.json."""
    pubkey = json.loads(config.read_text())["plugins"]["updater"]["pubkey"]
    lines = base64.b64decode(pubkey).decode().splitlines()
    return next(line for line in lines if line and not line.startswith("untrusted comment:"))


def decode_signature(signature: str) -> str | None:
    try:
        text = base64.b64decode(signature, validate=True).decode()
    except (binascii.Error, UnicodeDecodeError):
        return None
    return text if text.startswith("untrusted comment:") else None


def signed_version(signature_text: str) -> str | None:
    for line in signature_text.splitlines():
        if line.startswith("trusted comment:"):
            for field in line.removeprefix("trusted comment:").strip().split("\t"):
                if field.startswith("version:"):
                    return field.removeprefix("version:")
    return None


def minisign_verifies(file: Path, signature_text: str, key: str) -> tuple[bool, str]:
    """Whether minisign accepts the signature, and what it said (on one line)."""
    with tempfile.TemporaryDirectory() as tmp:
        sig = Path(tmp) / "update.minisig"
        sig.write_text(signature_text)
        result = subprocess.run(
            ["minisign", "-V", "-q", "-P", key, "-m", str(file), "-x", str(sig)],
            capture_output=True,
            text=True,
        )
    said = " ".join((result.stderr or result.stdout).replace(str(sig), "the signature").split())
    return result.returncode == 0, said or "the file doesn't match its signature"


def check(version: str, repo: str, folder: Path, config: Path) -> list[str]:
    problems: list[str] = []
    assets = json.loads((folder / "assets.json").read_text())
    names_by_id = {str(asset["id"]): asset["name"] for asset in assets}
    names = set(names_by_id.values())

    for name in expected_assets(version):
        if name not in names:
            problems.append(f"The release has no {name}.")

    latest_path = folder / "latest.json"
    if not latest_path.is_file():
        problems.append("The release has no latest.json, so no copy of OpenPTP would find this update.")
        return problems
    try:
        latest = json.loads(latest_path.read_text())
    except json.JSONDecodeError as err:
        return problems + [f"latest.json isn't valid JSON: {err}"]

    if latest.get("version") != version:
        problems.append(f"latest.json announces version {latest.get('version')!r}, not {version}.")
    if not str(latest.get("notes") or "").strip():
        problems.append("latest.json has no release notes, so the update prompt would show none.")
    try:
        datetime.fromisoformat(str(latest.get("pub_date")).replace("Z", "+00:00"))
    except ValueError:
        problems.append(f"latest.json's pub_date {latest.get('pub_date')!r} isn't an RFC 3339 date.")

    platforms = latest.get("platforms") or {}
    key = public_key_line(config)
    verified: dict[str, bool] = {}
    for platform, expected in release_files(version).items():
        entry = platforms.get(platform)
        if not isinstance(entry, dict):
            problems.append(f"latest.json has no {platform} entry (it should point at {expected}).")
            continue
        url, signature = str(entry.get("url") or ""), str(entry.get("signature") or "")
        match = API_ASSET_URL.match(url)
        if not match or match["repo"] != repo:
            problems.append(f"{platform}: the URL {url!r} isn't a file of {repo}'s releases.")
            continue
        name = names_by_id.get(match["id"])
        if name is None:
            problems.append(f"{platform}: {url} isn't a file of this release (an earlier upload, perhaps).")
            continue
        if name != expected:
            problems.append(f"{platform}: points at {name}, not {expected}.")
            continue
        text = decode_signature(signature)
        if text is None:
            problems.append(f"{platform}: the signature isn't a base64 minisign signature.")
            continue
        sig_file = folder / f"{name}.sig"
        if sig_file.is_file() and sig_file.read_text().strip() != signature.strip():
            problems.append(f"{platform}: the signature differs from {sig_file.name}.")
        if signed_version(text) != version:
            problems.append(f"{platform}: the signature was made for version {signed_version(text)!r}, not {version}.")
        if name not in verified:
            ok, output = minisign_verifies(folder / name, text, key)
            verified[name] = ok
            if not ok:
                problems.append(
                    f"{name} doesn't verify against the updater's public key in tauri.conf.json"
                    f" (is TAURI_SIGNING_PRIVATE_KEY the matching key?): {output}"
                )

    extra = sorted(set(platforms) - set(release_files(version)))
    if extra:
        print(f"latest.json also lists: {', '.join(extra)}")
    print(f"Checked {len(release_files(version))} latest.json entries and {len(verified)} signed files.")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--version", required=True, help="the version being released, such as 0.2.0")
    parser.add_argument("--repo", required=True, help="owner/name of the repository the release belongs to")
    parser.add_argument("--dir", required=True, type=Path, help="the release's files and assets.json")
    parser.add_argument("--config", type=Path, default=Path("src-tauri/tauri.conf.json"))
    args = parser.parse_args()
    if shutil.which("minisign") is None:
        print("::error::minisign isn't installed (sudo apt-get install minisign).")
        return 2
    problems = check(args.version.removeprefix("v"), args.repo, args.dir, args.config)
    for problem in problems:
        print(f"::error::{problem}")
    if problems:
        print(f"{len(problems)} problem(s): the draft isn't ready to publish.")
        return 1
    print("The draft's files and latest.json are ready to publish.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
