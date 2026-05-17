#!/bin/bash
# Build the GroqLive Swift CLI, wrap in a .app bundle, ad-hoc sign with a
# stable identifier, register with LaunchServices, and launch via `open`.
# Same recipe as the parent devops-spike: macOS Sequoia TCC needs a real .app
# launched through LaunchServices, otherwise it won't show the Screen Recording
# prompt and the entry won't appear in System Settings.
#
# Required env var: GROQ_API_KEY  (https://console.groq.com/keys)
# Optional .env file: place `GROQ_API_KEY=...` in the same directory.

set -e
cd "$(dirname "$0")"

if [ -f .env ]; then
    set -a
    # shellcheck disable=SC1091
    . ./.env
    set +a
fi

if [ -z "$GROQ_API_KEY" ]; then
    echo "ERROR: GROQ_API_KEY is not set. Export it or put it in ./.env" >&2
    exit 2
fi

APP_NAME="GroqLive"
APP_DIR="build/${APP_NAME}.app"
BIN_OUT="build/${APP_NAME}"
LOG_FILE="/tmp/groq-live.log"
BIN_IN_APP="$APP_DIR/Contents/MacOS/${APP_NAME}"

# Skip rebuild + re-sign if main.swift, Info.plist and entitlements.plist are
# all older than the bundled binary. macOS Sequoia ties TCC permissions to the
# ad-hoc codesign hash, which changes on every signing — so re-signing for no
# reason wipes the user's "Allow Screen Recording" grant. Only rebuild when the
# source actually changed.
NEED_BUILD=0
if [ ! -f "$BIN_IN_APP" ]; then
    NEED_BUILD=1
elif [ main.swift -nt "$BIN_IN_APP" ] || \
     [ Info.plist -nt "$BIN_IN_APP" ] || \
     [ entitlements.plist -nt "$BIN_IN_APP" ]; then
    NEED_BUILD=1
fi

if [ "$NEED_BUILD" = "1" ]; then
    echo "▸ compiling main.swift..."
    mkdir -p build
    xcrun swiftc -O main.swift -o "$BIN_OUT" \
        -framework ScreenCaptureKit \
        -framework AVFoundation \
        -framework CoreMedia \
        -framework CoreGraphics

    echo "▸ assembling ${APP_NAME}.app bundle..."
    rm -rf "$APP_DIR"
    mkdir -p "$APP_DIR/Contents/MacOS"
    mkdir -p "$APP_DIR/Contents/Resources"
    cp "$BIN_OUT" "$BIN_IN_APP"
    cp Info.plist "$APP_DIR/Contents/Info.plist"

    echo "▸ signing bundle with identifier com.devops.groq-live..."
    codesign --force --deep --sign - \
        --identifier com.devops.groq-live \
        --entitlements entitlements.plist \
        --options runtime \
        "$APP_DIR"

    # Register with LaunchServices so TCC finds the bundle by identifier.
    /System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister \
        -f "$APP_DIR" 2>/dev/null || true
else
    echo "▸ sources unchanged — reusing existing signed bundle (preserves TCC grant)"
fi

echo "▸ launching via open (so .app is the responsible process)..."
echo "▸ logs streaming to: ${LOG_FILE}"
rm -f "$LOG_FILE"
exec open -W -n \
    --env "GROQ_API_KEY=$GROQ_API_KEY" \
    --stdout "$LOG_FILE" \
    --stderr "$LOG_FILE" \
    "$APP_DIR"
