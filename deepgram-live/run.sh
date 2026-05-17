#!/bin/bash
# Build the DeepgramLive Swift CLI, wrap in a .app bundle, ad-hoc sign with a
# stable identifier, register with LaunchServices, and launch via `open`.
#
# Skips the rebuild + re-sign step when nothing in the source changed — macOS
# Sequoia ties TCC permissions to the ad-hoc codesign hash, which changes on
# every signing. Re-signing for no reason wipes the Screen Recording grant.
#
# Required env var: DEEPGRAM_API_KEY (https://console.deepgram.com)
# Optional .env file: place `DEEPGRAM_API_KEY=...` in the same directory.

set -e
cd "$(dirname "$0")"

if [ -f .env ]; then
    set -a
    # shellcheck disable=SC1091
    . ./.env
    set +a
fi

if [ -z "$DEEPGRAM_API_KEY" ]; then
    echo "ERROR: DEEPGRAM_API_KEY is not set. Export it or put it in ./.env" >&2
    exit 2
fi

APP_NAME="DeepgramLive"
APP_DIR="build/${APP_NAME}.app"
BIN_OUT="build/${APP_NAME}"
LOG_FILE="/tmp/deepgram-live.log"
BIN_IN_APP="$APP_DIR/Contents/MacOS/${APP_NAME}"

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

    # Prefer a self-signed code-signing identity over ad-hoc (`-`). macOS
    # Sequoia revokes Screen Recording grants given to ad-hoc-signed bundles.
    # Run ./setup-cert.sh once to create the identity.
    CERT_NAME="DevOps Spike Local CodeSign"
    # find-identity -v filters by trust policy; self-signed certs without an
    # explicit trust setting don't pass that filter even though codesign can
    # still use them. find-certificate just checks presence, which is what we
    # actually need.
    if security find-certificate -c "$CERT_NAME" >/dev/null 2>&1; then
        SIGN_ID="$CERT_NAME"
        echo "▸ signing bundle with self-signed identity '$CERT_NAME'..."
    else
        SIGN_ID="-"
        echo "▸ no self-signed identity found — falling back to ad-hoc."
        echo "  (run ./setup-cert.sh once to get stable TCC grants on Sequoia)"
    fi
    codesign --force --deep --sign "$SIGN_ID" \
        --identifier com.devops.deepgram-live \
        --entitlements entitlements.plist \
        --options runtime \
        "$APP_DIR"

    /System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister \
        -f "$APP_DIR" 2>/dev/null || true
else
    echo "▸ sources unchanged — reusing existing signed bundle (preserves TCC grant)"
fi

echo "▸ launching via open (so .app is the responsible process)..."
echo "▸ logs streaming to: ${LOG_FILE}"
rm -f "$LOG_FILE"
exec open -W -n \
    --env "DEEPGRAM_API_KEY=$DEEPGRAM_API_KEY" \
    --stdout "$LOG_FILE" \
    --stderr "$LOG_FILE" \
    "$APP_DIR"
