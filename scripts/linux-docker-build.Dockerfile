# Build environment for OpenPTP's Linux bundles (.deb, .rpm and optionally .AppImage).
# Used by scripts/linux-docker-build.sh, which mounts the repository and the build caches.
FROM ubuntu:24.04

ARG TARGETARCH
ARG NODE_MAJOR=24
ARG PNPM_MAJOR=11

ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:/usr/local/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

# Tauri's Linux build dependencies, plus rpm (to inspect the built .rpm) and udev (to check
# the udev rule's syntax with `udevadm verify`).
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        file \
        libgtk-3-dev \
        librsvg2-dev \
        libwebkit2gtk-4.1-dev \
        patchelf \
        pkg-config \
        rpm \
        udev \
        xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Node.js from the official tarball, checked against the published SHA-256 sums.
RUN set -eu; \
    case "${TARGETARCH:-$(dpkg --print-architecture)}" in \
        amd64) node_arch=x64 ;; \
        arm64) node_arch=arm64 ;; \
        *) echo "unsupported architecture: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    base="https://nodejs.org/dist/latest-v${NODE_MAJOR}.x"; \
    curl -fsSLO "${base}/SHASUMS256.txt"; \
    tarball="$(grep -o "node-v[0-9.]*-linux-${node_arch}\.tar\.xz" SHASUMS256.txt | head -n 1)"; \
    curl -fsSLO "${base}/${tarball}"; \
    grep " ${tarball}\$" SHASUMS256.txt | sha256sum -c -; \
    mkdir -p /usr/local/node; \
    tar -xJf "${tarball}" -C /usr/local/node --strip-components=1; \
    rm -f "${tarball}" SHASUMS256.txt; \
    npm install -g "pnpm@${PNPM_MAJOR}"; \
    node --version; pnpm --version

# Rust stable with a minimal profile (no docs).
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable \
    && rustc --version \
    && cargo --version
