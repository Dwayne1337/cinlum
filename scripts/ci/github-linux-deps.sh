#!/usr/bin/env bash
set -euo pipefail

# Native build requirements for the pinned GPUI/Velorra graph, on x64 and ARM64.
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  pkg-config clang libclang-dev cmake make \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libwayland-dev libfontconfig1-dev libssl-dev \
  libasound2-dev libudev-dev libvulkan-dev
pkg-config --exists xkbcommon-x11 fontconfig wayland-client
