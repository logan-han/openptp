#!/usr/bin/env bash
# Builds OpenPTP's Linux bundles inside Docker (Ubuntu 24.04), so .deb and .rpm packages (and
# optionally an AppImage) can be produced and checked from macOS or any Linux distro.
#
# Usage: scripts/linux-docker-build.sh [options]
#
#   --appimage        Also build the AppImage (downloads linuxdeploy on first use).
#   --arch ARCH       arm64 or amd64. Defaults to the Docker host's architecture; the other
#                     one runs under emulation and is much slower.
#   --rebuild-image   Rebuild the build image from scratch (picks up new Rust, Node, pnpm).
#   --shell           Open a shell in the build container instead of building.
#   --clean           Delete the cache volumes and exit.
#   -h, --help        Show this help.
#
# The repository is mounted read-only and copied into the container, so nothing in your
# checkout changes except target/linux-bundles/, which receives the finished bundles.
# Named Docker volumes keep the cargo registry, the cargo target directory, the pnpm store
# and Tauri's tool downloads between runs, so later builds are incremental.
#
# Each .deb and .rpm is checked for the udev rule that lets OpenPTP open cameras without root,
# the package and program name `openptp`, and a menu entry named OpenPTP.
set -euo pipefail

readonly UDEV_RULE="/usr/lib/udev/rules.d/60-openptp-camera.rules"
readonly PACKAGE="openptp"
readonly PROGRAM="/usr/bin/openptp"
readonly DESKTOP_FILE="/usr/share/applications/openptp.desktop"

# ---------------------------------------------------------------------------------------------
# Inside the container
# ---------------------------------------------------------------------------------------------

stage_start=0
stage() {
  local now
  now=$(date +%s)
  if [[ $stage_start -ne 0 ]]; then
    printf '    (%ss)\n' "$((now - stage_start))"
  fi
  stage_start=$now
  printf '\n==> %s\n' "$1"
}

in_container() {
  local started bundles
  started=$(date +%s)
  bundles="deb,rpm"
  if [[ "${OPENPTP_APPIMAGE:-0}" == 1 ]]; then
    bundles="deb,rpm,appimage"
  fi

  stage "Copying the source tree"
  rm -rf /work
  mkdir -p /work
  # Skip build output, host dependencies (node_modules must be installed for Linux) and hidden
  # top-level folders (version control, editor and tool state, nested checkouts), then bring
  # back the hidden files that change how the project builds.
  tar -C /src \
    --exclude='./.*' \
    --exclude=./target \
    --exclude=./node_modules \
    --exclude=./dist \
    --exclude=./src-tauri/target \
    --exclude=./src-tauri/gen \
    --exclude=./test-results \
    --exclude=./playwright-report \
    -cf - . | tar -C /work -xf -
  local keep
  for keep in .cargo .npmrc; do
    if [[ -e "/src/${keep}" ]]; then
      cp -a "/src/${keep}" /work/
    fi
  done
  cd /work

  stage "Checking the udev rule"
  udevadm verify --resolve-names=never packaging/linux/60-openptp-camera.rules

  stage "Installing frontend dependencies"
  pnpm install --frozen-lockfile --store-dir /pnpm-store

  stage "Building bundles: ${bundles}"
  local bundle_dir="${CARGO_TARGET_DIR}/release/bundle"
  # The target volume outlives each run; drop old bundles so only this build's are checked.
  rm -rf "$bundle_dir"
  pnpm tauri build --ci --bundles "$bundles"

  stage "Checking the packages"
  local deb rpm path contents found=0
  shopt -s nullglob
  for deb in "$bundle_dir"/deb/*.deb; do
    found=1
    echo "$(basename "$deb"):"
    dpkg-deb --info "$deb" | sed -n 's/^ \(Package\|Version\|Architecture\|Depends\):/  \1:/p'
    if [[ "$(dpkg-deb --field "$deb" Package)" != "$PACKAGE" ]]; then
      echo "error: $(basename "$deb") isn't the ${PACKAGE} package" >&2
      exit 1
    fi
    # Listed once: `grep -q` stopping early would fail the pipeline under pipefail.
    contents=$(dpkg-deb --contents "$deb")
    for path in "$UDEV_RULE" "$PROGRAM" "$DESKTOP_FILE"; do
      if grep -Eq " (\./)?${path#/}\$" <<<"$contents"; then
        echo "  contains ${path}"
      else
        echo "error: $(basename "$deb") is missing ${path}" >&2
        exit 1
      fi
    done
    if dpkg-deb --fsys-tarfile "$deb" | tar -xOf - --wildcards "*${DESKTOP_FILE#/}" | grep -x 'Name=OpenPTP' >/dev/null; then
      echo "  menu entry named OpenPTP"
    else
      echo "error: the menu entry in $(basename "$deb") isn't named OpenPTP" >&2
      exit 1
    fi
  done
  for rpm in "$bundle_dir"/rpm/*.rpm; do
    found=1
    echo "$(basename "$rpm"):"
    rpm -qp --queryformat '  Name: %{NAME}\n  Version: %{VERSION}-%{RELEASE}\n  Arch: %{ARCH}\n' "$rpm"
    if [[ "$(rpm -qp --queryformat '%{NAME}' "$rpm")" != "$PACKAGE" ]]; then
      echo "error: $(basename "$rpm") isn't the ${PACKAGE} package" >&2
      exit 1
    fi
    contents=$(rpm -qlp "$rpm")
    for path in "$UDEV_RULE" "$PROGRAM" "$DESKTOP_FILE"; do
      if grep -qx "$path" <<<"$contents"; then
        echo "  contains ${path}"
      else
        echo "error: $(basename "$rpm") is missing ${path}" >&2
        exit 1
      fi
    done
    if rpm2archive - <"$rpm" | tar -xOzf - --wildcards "*${DESKTOP_FILE#/}" | grep -x 'Name=OpenPTP' >/dev/null; then
      echo "  menu entry named OpenPTP"
    else
      echo "error: the menu entry in $(basename "$rpm") isn't named OpenPTP" >&2
      exit 1
    fi
  done
  if [[ $found -eq 0 ]]; then
    echo "error: no .deb or .rpm was produced in ${bundle_dir}" >&2
    exit 1
  fi

  stage "Copying bundles to target/linux-bundles"
  # Replace this architecture's bundles from earlier runs and leave the other one's alone.
  # Tauri names them openptp_<v>_arm64.deb, openptp-<v>-1.aarch64.rpm and openptp_<v>_aarch64.AppImage
  # (amd64, x86_64 and amd64 on Intel).
  local deb_arch rpm_arch appimage_arch file
  deb_arch=$(dpkg --print-architecture)
  rpm_arch=$(uname -m)
  appimage_arch=$rpm_arch
  if [[ "$deb_arch" == amd64 ]]; then
    appimage_arch=amd64
  fi
  rm -f /out/*_"${deb_arch}".deb /out/*."${rpm_arch}".rpm /out/*_"${appimage_arch}".AppImage
  for file in "$bundle_dir"/deb/*.deb "$bundle_dir"/rpm/*.rpm "$bundle_dir"/appimage/*.AppImage; do
    cp -f "$file" /out/
    echo "  $(basename "$file")"
  done
  if [[ -n "${HOST_UID:-}" && -n "${HOST_GID:-}" ]]; then
    chown -R "${HOST_UID}:${HOST_GID}" /out
  fi

  stage "Done"
  printf 'Total: %ss\n' "$(($(date +%s) - started))"
}

# ---------------------------------------------------------------------------------------------
# On the host
# ---------------------------------------------------------------------------------------------

usage() {
  sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'
}

main() {
  local appimage=0 arch="" rebuild=0 shell=0 clean=0
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --appimage) appimage=1 ;;
      --arch)
        [[ $# -ge 2 ]] || { echo "error: --arch needs a value (arm64 or amd64)" >&2; exit 2; }
        arch="$2"
        shift
        ;;
      --rebuild-image) rebuild=1 ;;
      --shell) shell=1 ;;
      --clean) clean=1 ;;
      -h | --help) usage; exit 0 ;;
      *) echo "error: unknown option $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
  done

  if ! command -v docker >/dev/null 2>&1 || ! docker info >/dev/null 2>&1; then
    echo "error: Docker isn't available. Install Docker (or OrbStack/Colima) and start it." >&2
    exit 1
  fi

  if [[ -z "$arch" ]]; then
    case "$(docker info --format '{{.Architecture}}')" in
      aarch64 | arm64) arch=arm64 ;;
      x86_64 | amd64) arch=amd64 ;;
      *) echo "error: unknown Docker host architecture; pass --arch" >&2; exit 1 ;;
    esac
  fi
  case "$arch" in
    arm64 | amd64) ;;
    *) echo "error: --arch must be arm64 or amd64" >&2; exit 2 ;;
  esac

  local repo_root image volumes
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  image="openptp-linux-build:${arch}"
  volumes=(
    "openptp-linux-cargo-registry"
    "openptp-linux-cargo-git"
    "openptp-linux-pnpm-store"
    "openptp-linux-tauri-cache-${arch}"
    "openptp-linux-target-${arch}"
  )

  if [[ $clean -eq 1 ]]; then
    docker volume rm -f "${volumes[@]}" >/dev/null
    echo "Removed the cache volumes: ${volumes[*]}"
    exit 0
  fi

  local started build_args=()
  started=$(date +%s)
  if [[ $rebuild -eq 1 ]]; then
    build_args+=(--no-cache --pull)
  fi
  echo "==> Preparing the build image ${image}"
  # The ${a[@]+...} form keeps an empty array safe under `set -u` in macOS's bash 3.2.
  docker build --platform "linux/${arch}" ${build_args[@]+"${build_args[@]}"} --tag "$image" \
    - <"${repo_root}/scripts/linux-docker-build.Dockerfile"
  printf '    (%ss)\n' "$(($(date +%s) - started))"

  local out_dir="${repo_root}/target/linux-bundles"
  mkdir -p "$out_dir"

  local run_args=(
    --rm
    --platform "linux/${arch}"
    --volume "${repo_root}:/src:ro"
    --volume "${out_dir}:/out"
    --volume "openptp-linux-cargo-registry:/usr/local/cargo/registry"
    --volume "openptp-linux-cargo-git:/usr/local/cargo/git"
    --volume "openptp-linux-pnpm-store:/pnpm-store"
    --volume "openptp-linux-tauri-cache-${arch}:/root/.cache/tauri"
    --volume "openptp-linux-target-${arch}:/target"
    --env CARGO_TARGET_DIR=/target
    --env CI=true
    --env OPENPTP_APPIMAGE="$appimage"
    --env APPIMAGE_EXTRACT_AND_RUN=1
    --env HOST_UID="$(id -u)"
    --env HOST_GID="$(id -g)"
  )

  if [[ $shell -eq 1 ]]; then
    docker run "${run_args[@]}" --interactive --tty --workdir /src "$image" bash
    exit 0
  fi

  docker run "${run_args[@]}" "$image" bash /src/scripts/linux-docker-build.sh --in-container

  echo
  echo "Bundles in ${out_dir}:"
  ls -lh "$out_dir"
  printf 'Wall time including the image: %ss\n' "$(($(date +%s) - started))"
}

if [[ "${1:-}" == "--in-container" ]]; then
  in_container
else
  main "$@"
fi
