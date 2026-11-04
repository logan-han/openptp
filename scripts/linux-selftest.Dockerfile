# The Linux build image (linux-docker-build.Dockerfile) plus what the app needs to run without a
# screen: a virtual X server, a D-Bus session bus, software OpenGL and a font.
# Used by scripts/linux-selftest.sh, which builds the base image first and always passes
# BASE_IMAGE; the default only keeps Docker from warning about an empty one.
ARG BASE_IMAGE=openptp-linux-build:arm64
FROM ${BASE_IMAGE}

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        dbus \
        fonts-dejavu-core \
        libgl1-mesa-dri \
        xauth \
        xvfb \
    && rm -rf /var/lib/apt/lists/*
