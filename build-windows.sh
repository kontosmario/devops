#!/usr/bin/env bash
# Cross-compile DevOps Spike from macOS to Windows x64.
# Requires cargo-xwin (cargo install cargo-xwin) and the
# x86_64-pc-windows-msvc Rust target (rustup target add ...).
#
# Outputs:
#   src-tauri/binaries/DeepgramLive-x86_64-pc-windows-msvc.exe
#   src-tauri/target/x86_64-pc-windows-msvc/release/devops-spike.exe
#
# Installer bundles (.msi, NSIS .exe) cannot be produced from macOS —
# the Tauri bundler shells out to Windows-native tooling. Use a real
# Windows host for those (see docs/build-windows.md).

set -euo pipefail

cd "$(dirname "$0")"

if ! command -v cargo-xwin >/dev/null 2>&1; then
  echo "ERROR: cargo-xwin not installed. Run: cargo install cargo-xwin"
  exit 1
fi

TARGET="x86_64-pc-windows-msvc"

echo "[1/2] Building sidecar (deepgram-live-win) for $TARGET..."
(
  cd deepgram-live-win
  cargo xwin build --release --target "$TARGET"
)
mkdir -p src-tauri/binaries
cp "deepgram-live-win/target/$TARGET/release/DeepgramLive.exe" \
   "src-tauri/binaries/DeepgramLive-$TARGET.exe"
echo "    → src-tauri/binaries/DeepgramLive-$TARGET.exe"

echo "[2/2] Building Tauri app for $TARGET..."
(
  cd src-tauri
  cargo xwin build --release --target "$TARGET"
)

echo
echo "Portable build: src-tauri/target/$TARGET/release/devops-spike.exe"
echo "Copy that file alongside the sidecar binary to a Windows machine."
echo "WebView2 Runtime must be installed on the target (Windows 11 has it preinstalled)."
