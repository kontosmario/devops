#!/bin/bash
# Build → wrap in .app bundle → ad-hoc sign with stable identifier → launch
# via `open` so the .app itself is TCC's "responsible process" (not Terminal).
#
# macOS Sequoia's TCC daemon refuses to grant privacy-sensitive permissions
# to raw binaries — it needs a real .app structure AND must be launched via
# LaunchServices to register the bundle correctly. Running the binary
# directly makes Terminal.app the responsible process, which prevents the
# prompt from appearing and hides the entry in System Settings.

set -e
cd "$(dirname "$0")"

# Bundle and binary share the crate name (devops-spike) so this dev .app
# stays consistent with the tauri-bundle release .app. CFBundleExecutable
# in src-tauri/Info.plist also points at devops-spike — change all three
# together if you ever rename the crate.
APP_NAME="DevOpsSpike"
BIN_NAME="devops-spike"
APP_DIR="src-tauri/target/debug/${APP_NAME}.app"
BIN_SRC="src-tauri/target/debug/${BIN_NAME}"
PLIST_SRC="src-tauri/Info.plist"
ENTITLEMENTS="src-tauri/entitlements.plist"
LOG_FILE="/tmp/devops-spike.log"

echo "▸ building..."
~/.cargo/bin/cargo build --manifest-path src-tauri/Cargo.toml

echo "▸ assembling ${APP_NAME}.app bundle..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS"
mkdir -p "$APP_DIR/Contents/Resources"
cp "$BIN_SRC" "$APP_DIR/Contents/MacOS/${BIN_NAME}"
cp "$PLIST_SRC" "$APP_DIR/Contents/Info.plist"

echo "▸ signing bundle with identifier com.devops.spike..."
codesign --force --deep --sign - \
  --identifier com.devops.spike \
  --entitlements "$ENTITLEMENTS" \
  --options runtime \
  "$APP_DIR"

# Register the bundle with LaunchServices so TCC can find it by identifier.
/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister \
  -f "$APP_DIR" 2>/dev/null || true

echo "▸ launching via open (so .app is the responsible process)..."
echo "▸ logs streaming to: ${LOG_FILE}"
rm -f "$LOG_FILE"
exec open -W -n \
  --stdout "$LOG_FILE" \
  --stderr "$LOG_FILE" \
  "$APP_DIR"
