#!/usr/bin/env bash
# Runs OpenPTP's end-to-end self-test on Linux: builds a debug binary, then runs the real app (Rust
# backend, WebKitGTK webview, IPC, channels, openptp:// media URLs and the CSP) against the demo
# camera on a virtual screen. See "Self-test" in docs/DEVELOPMENT.md.
#
# Usage: scripts/linux-selftest.sh [options]
#
#   --here            Build and run on this Linux machine instead of in Docker (CI does this).
#                     Needs Tauri's build dependencies, Node.js, pnpm, xvfb, xauth and dbus.
#   --arch ARCH       Docker only: arm64 or amd64. Defaults to the Docker host's architecture;
#                     the other one runs under emulation and is much slower.
#   --rebuild-image   Docker only: rebuild the images from scratch.
#   --no-build        Run the binary from the last build instead of building first.
#   --report FILE     Where the JSON report goes. Defaults to target/linux-selftest/report.json;
#                     the app's output goes next to it as selftest.log.
#   -h, --help        Show this help.
#
# In Docker this uses the image and cache volumes of scripts/linux-docker-build.sh plus a layer
# with Xvfb and D-Bus, and copies the repository into the container the same way, so nothing
# in your checkout changes except the report folder.
#
# Exit status: 0 when every step passed, 1 when a step or the build failed, 2 when the app
# didn't finish in time or the options were wrong.
set -euo pipefail

readonly SCREEN="1280x1024x24"
# The app's own watchdog ends a stuck run after 180 s; this catches an app that never starts.
readonly RUN_LIMIT_S=300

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

# ---------------------------------------------------------------------------------------------
# Building and running (in the container, or on the host with --here)
# ---------------------------------------------------------------------------------------------

# Build the frontend and a debug binary with the frontend embedded, in the current folder.
build_app() {
  local store_args=()
  if [[ -n "${PNPM_STORE_DIR:-}" ]]; then
    store_args=(--store-dir "$PNPM_STORE_DIR")
  fi
  stage "Installing frontend dependencies"
  pnpm install --frozen-lockfile ${store_args[@]+"${store_args[@]}"}
  stage "Building a debug binary"
  pnpm tauri build --debug --no-bundle --ci
}

# Print the steps of a report and whether the run passed.
print_report() {
  # shellcheck disable=SC2016 # JavaScript template literals, not shell expansions.
  node -e '
    const report = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const steps = report.steps ?? report.progress?.steps ?? [];
    for (const step of steps) {
      const mark = step.ok ? "PASS" : "FAIL";
      const time = `${step.durationMs} ms`.padStart(9);
      console.log(`  ${mark}  ${step.name.padEnd(26)}${time}${step.error ? `  ${step.error}` : ""}`);
    }
    if (report.progress?.running) console.log(`  still running: ${report.progress.running}`);
    if (report.error) console.log(`  error: ${report.error}`);
    for (const error of report.windowErrors ?? []) console.log(`  window: ${error}`);
    console.log(`  ${report.ok ? "passed" : "FAILED"} after ${report.appElapsedMs ?? "?"} ms`);
  ' "$1"
}

# Run `binary` in self-test mode on a virtual screen, writing the report to `report`.
run_selftest() {
  local binary="$1" report="$2"
  local log runtime status=0
  log="$(dirname "$report")/selftest.log"
  mkdir -p "$(dirname "$report")"
  rm -f "$report" "$log"
  runtime=$(mktemp -d)
  chmod 700 "$runtime"

  stage "Running the self-test"
  # Software rendering only: there is no GPU, and WebKitGTK's DMA-BUF renderer and
  # compositing mode don't work on Xvfb.
  set +e
  env \
    OPENPTP_SELFTEST="$report" \
    XDG_RUNTIME_DIR="$runtime" \
    GDK_BACKEND=x11 \
    NO_AT_BRIDGE=1 \
    LIBGL_ALWAYS_SOFTWARE=1 \
    WEBKIT_DISABLE_COMPOSITING_MODE=1 \
    WEBKIT_DISABLE_DMABUF_RENDERER=1 \
    timeout --kill-after=10 "$RUN_LIMIT_S" \
    dbus-run-session -- \
    xvfb-run --auto-servernum --server-args="-screen 0 ${SCREEN} -nolisten tcp" \
    "$binary" >"$log" 2>&1
  status=$?
  set -e
  rm -rf "$runtime"

  if [[ -f "$report" ]]; then
    print_report "$report"
  else
    echo "error: the app wrote no report (exit status ${status}). Its output:" >&2
    tail -n 60 "$log" >&2 || true
    if [[ $status -eq 0 ]]; then
      status=1
    fi
  fi
  if [[ $status -gt 2 ]]; then
    echo "error: the app ended with status ${status}; see ${log}" >&2
    status=1
  fi
  echo "Report: ${report}"
  echo "App output: ${log}"
  return "$status"
}

in_container() {
  local build="$1" started status=0
  started=$(date +%s)

  stage "Copying the source tree"
  rm -rf /work
  mkdir -p /work
  # As in linux-docker-build.sh: no build output, host dependencies or hidden top-level
  # folders, then the hidden files that change how the project builds.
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

  if [[ "$build" == 1 ]]; then
    build_app
  fi
  run_selftest "${CARGO_TARGET_DIR}/debug/openptp" /out/report.json || status=$?

  if [[ -n "${HOST_UID:-}" && -n "${HOST_GID:-}" ]]; then
    chown -R "${HOST_UID}:${HOST_GID}" /out
  fi
  stage "Done"
  printf 'Total in the container: %ss\n' "$(($(date +%s) - started))"
  return "$status"
}

on_this_machine() {
  local repo_root="$1" build="$2" report="$3"
  local missing=() tool
  for tool in node pnpm xvfb-run xauth dbus-run-session timeout; do
    command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
  done
  if [[ ${#missing[@]} -gt 0 ]]; then
    echo "error: missing ${missing[*]}. On Ubuntu: sudo apt install xvfb xauth dbus (plus Node.js and pnpm)" >&2
    exit 1
  fi
  cd "$repo_root"
  if [[ "$build" == 1 ]]; then
    build_app
  fi
  local target_dir="${CARGO_TARGET_DIR:-${repo_root}/target}"
  run_selftest "${target_dir}/debug/openptp" "$report"
}

# ---------------------------------------------------------------------------------------------
# On the host
# ---------------------------------------------------------------------------------------------

usage() {
  sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'
}

main() {
  local here=0 arch="" rebuild=0 build=1 report=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --here) here=1 ;;
      --arch)
        [[ $# -ge 2 ]] || { echo "error: --arch needs a value (arm64 or amd64)" >&2; exit 2; }
        arch="$2"
        shift
        ;;
      --rebuild-image) rebuild=1 ;;
      --no-build) build=0 ;;
      --report)
        [[ $# -ge 2 ]] || { echo "error: --report needs a file name" >&2; exit 2; }
        report="$2"
        shift
        ;;
      -h | --help) usage; exit 0 ;;
      *) echo "error: unknown option $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
  done

  local repo_root
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  if [[ -z "$report" ]]; then
    report="${repo_root}/target/linux-selftest/report.json"
  fi
  mkdir -p "$(dirname "$report")"
  report="$(cd "$(dirname "$report")" && pwd)/$(basename "$report")"

  if [[ $here -eq 1 ]]; then
    if [[ "$(uname -s)" != Linux ]]; then
      echo "error: --here only works on Linux; leave it out to use Docker" >&2
      exit 2
    fi
    on_this_machine "$repo_root" "$build" "$report"
    exit $?
  fi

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

  local started base_image image build_args=()
  started=$(date +%s)
  base_image="openptp-linux-build:${arch}"
  image="openptp-linux-selftest:${arch}"
  if [[ $rebuild -eq 1 ]]; then
    build_args+=(--no-cache --pull)
  fi
  echo "==> Preparing the images ${base_image} and ${image}"
  docker build --platform "linux/${arch}" ${build_args[@]+"${build_args[@]}"} --tag "$base_image" \
    - <"${repo_root}/scripts/linux-docker-build.Dockerfile"
  # The self-test layer builds on the local base image, so it must not be pulled.
  local layer_args=()
  if [[ $rebuild -eq 1 ]]; then
    layer_args+=(--no-cache)
  fi
  docker build --platform "linux/${arch}" ${layer_args[@]+"${layer_args[@]}"} \
    --build-arg "BASE_IMAGE=${base_image}" --tag "$image" \
    - <"${repo_root}/scripts/linux-selftest.Dockerfile"
  printf '    (%ss)\n' "$(($(date +%s) - started))"

  local out_dir
  out_dir="$(dirname "$report")"
  local run_args=(
    --rm
    --platform "linux/${arch}"
    --volume "${repo_root}:/src:ro"
    --volume "${out_dir}:/out"
    --volume "openptp-linux-cargo-registry:/usr/local/cargo/registry"
    --volume "openptp-linux-cargo-git:/usr/local/cargo/git"
    --volume "openptp-linux-pnpm-store:/pnpm-store"
    --volume "openptp-linux-target-${arch}:/target"
    --env CARGO_TARGET_DIR=/target
    --env PNPM_STORE_DIR=/pnpm-store
    --env CI=true
    --env HOST_UID="$(id -u)"
    --env HOST_GID="$(id -g)"
  )
  local status=0
  docker run "${run_args[@]}" "$image" \
    bash /src/scripts/linux-selftest.sh --in-container "$build" || status=$?
  if [[ "$(basename "$report")" != report.json && -f "${out_dir}/report.json" ]]; then
    mv -f "${out_dir}/report.json" "$report"
  fi
  printf 'Wall time including the images: %ss\n' "$(($(date +%s) - started))"
  exit "$status"
}

if [[ "${1:-}" == "--in-container" ]]; then
  in_container "${2:-1}"
else
  main "$@"
fi
