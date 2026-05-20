#!/usr/bin/env bash
# Build DevOps Spike for macOS. Produces ad-hoc-signed DMGs for both archs.
#
# Outputs:
#   src-tauri/target/aarch64-apple-darwin/release/bundle/dmg/DevOps Spike_0.1.0_aarch64.dmg
#   src-tauri/target/x86_64-apple-darwin/release/bundle/dmg/DevOps Spike_0.1.0_x64.dmg

set -euo pipefail

cd "$(dirname "$0")"

ARCH="${1:-both}"   # arm | x64 | both

build_swift_sidecar() {
  local arch="$1"
  local triple="$2"
  local target_arch="$3"
  echo "[sidecar] Compiling Swift DeepgramLive for $target_arch..."
  xcrun swiftc -O -target "$target_arch" deepgram-live/main.swift \
    -o "/tmp/DeepgramLive-$arch" \
    -framework ScreenCaptureKit -framework AVFoundation \
    -framework CoreMedia -framework CoreGraphics
  cp "/tmp/DeepgramLive-$arch" "src-tauri/binaries/DeepgramLive-$triple"
  chmod +x "src-tauri/binaries/DeepgramLive-$triple"
}

if [[ "$ARCH" == "arm" || "$ARCH" == "both" ]]; then
  build_swift_sidecar "arm64" "aarch64-apple-darwin" "arm64-apple-macos13.0"
fi
if [[ "$ARCH" == "x64" || "$ARCH" == "both" ]]; then
  build_swift_sidecar "x86_64" "x86_64-apple-darwin" "x86_64-apple-macos13.0"
fi

npm install

if [[ "$ARCH" == "arm" || "$ARCH" == "both" ]]; then
  echo "[tauri] Building for aarch64-apple-darwin..."
  npm run tauri build -- --target aarch64-apple-darwin
fi
if [[ "$ARCH" == "x64" || "$ARCH" == "both" ]]; then
  echo "[tauri] Building for x86_64-apple-darwin..."
  npm run tauri build -- --target x86_64-apple-darwin
fi

echo
echo "Done. DMGs in src-tauri/target/{aarch64,x86_64}-apple-darwin/release/bundle/dmg/"
