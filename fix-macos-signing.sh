#!/bin/bash
# fix-macos-signing.sh
# ====================
# Fix the TCC permission cache loop on macOS where the overlay keeps showing
# "denied" / "not determined" no matter how many times the user grants
# Screen Recording / Microphone / Accessibility.
#
# Root cause: the app was previously built ad-hoc-signed (`signingIdentity:
# "-"`). macOS Sequoia ties TCC permission grants to the codesign hash, and
# every rebuild of an ad-hoc-signed app produces a NEW hash → the new bundle
# is treated as a different app → grants are silently revoked → the
# permission dialog loops forever.
#
# Fix: use a stable self-signed code-signing certificate ("DevOps Spike
# Local CodeSign"). TCC then matches grants against the cert chain (which
# does NOT change across rebuilds) instead of the per-build cdhash.
#
# What this script does (idempotent — safe to re-run):
#   1. Verify the cert+key identity is usable for codesigning.
#      If broken or missing, regenerate it (asks for your macOS password
#      via the standard keychain prompt).
#   2. Reset TCC grants for the `com.devops.spike` bundle so the next
#      launch prompts cleanly (you grant ONCE — future rebuilds preserve).
#   3. Print clear next steps.
#
# Safe to re-run. Does NOT delete anything outside our cert + our TCC entries.

set -e
cd "$(dirname "$0")"

CERT_NAME="DevOps Spike Local CodeSign"
BUNDLE_ID="com.devops.spike"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

bold() { printf "\033[1m%s\033[0m\n" "$1"; }
ok()   { printf "  \033[32m✓\033[0m %s\n" "$1"; }
warn() { printf "  \033[33m⚠\033[0m %s\n" "$1"; }
err()  { printf "  \033[31m✗\033[0m %s\n" "$1"; }
step() { printf "\n\033[1;34m▸ %s\033[0m\n" "$1"; }

# ── 1. Check current state ────────────────────────────────────────────
step "Checking codesigning identity state"

cert_present=0
identity_valid=0

if security find-certificate -c "$CERT_NAME" "$KEYCHAIN" >/dev/null 2>&1; then
    cert_present=1
    ok "cert is present in login keychain"
else
    warn "cert NOT in keychain — will create"
fi

if security find-identity -p codesigning -v | grep -qF "$CERT_NAME"; then
    identity_valid=1
    ok "identity is valid for codesigning"
else
    warn "identity is NOT recognized as valid for codesigning"
fi

# ── 2. Regenerate if missing or broken ────────────────────────────────
if [ "$identity_valid" = "0" ]; then
    step "Regenerating the self-signed code-signing identity"
    echo "  This will prompt for your macOS password to unlock login keychain."
    echo "  The cert lives only on this machine and is used only to sign the"
    echo "  local DevOps Spike build. No Apple Developer account required."

    if [ "$cert_present" = "1" ]; then
        echo
        warn "Existing broken cert+key found. Delete them? (recommended)"
        read -p "  type 'yes' to delete and regenerate: " confirm
        if [ "$confirm" = "yes" ]; then
            security delete-certificate -c "$CERT_NAME" "$KEYCHAIN" 2>/dev/null || true
            # Best-effort: delete the orphan private key too (no -c flag for keys).
            security delete-generic-password -l "$CERT_NAME" "$KEYCHAIN" 2>/dev/null || true
            ok "old cert deleted"
        else
            err "aborting — re-run when ready"
            exit 1
        fi
    fi

    TMP=$(mktemp -d)
    trap "rm -rf '$TMP'" EXIT

    cat > "$TMP/codesign.cnf" <<EOF
[req]
default_md = sha256
prompt = no
distinguished_name = dn
x509_extensions = ext
[dn]
CN = $CERT_NAME
[ext]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF

    openssl req -x509 -newkey rsa:2048 \
        -keyout "$TMP/key.pem" -out "$TMP/cert.pem" \
        -days 3650 -nodes -config "$TMP/codesign.cnf" 2>/dev/null
    ok "generated cert + key pair"

    openssl pkcs12 -export -legacy \
        -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
        -out "$TMP/cert.p12" -name "$CERT_NAME" -passout pass: 2>/dev/null \
    || openssl pkcs12 -export \
        -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
        -out "$TMP/cert.p12" -name "$CERT_NAME" -passout pass: 2>/dev/null
    ok "exported as PKCS#12"

    echo
    echo "  → macOS may now prompt for your password to import into keychain."
    security unlock-keychain "$KEYCHAIN"
    security import "$TMP/cert.p12" -k "$KEYCHAIN" -P "" \
        -T /usr/bin/codesign -T /usr/bin/security
    ok "imported into login keychain"

    echo
    echo "  → Setting key partition list (grants codesign access without further prompts)."
    echo "    macOS will ask for your password ONE MORE TIME here."
    if security set-key-partition-list -S "apple-tool:,apple:,codesign:" -s "$KEYCHAIN"; then
        ok "key partition list configured"
    else
        warn "key partition list set FAILED — codesign may prompt on every signing"
    fi

    if security find-identity -p codesigning -v | grep -qF "$CERT_NAME"; then
        ok "identity is now valid"
    else
        err "regeneration completed but find-identity still doesn't show it"
        err "open Keychain Access → login keychain → Certificates and verify '$CERT_NAME'"
        exit 1
    fi
fi

# ── 3. Reset TCC for our bundle ───────────────────────────────────────
step "Resetting TCC grants for $BUNDLE_ID"
echo "  This wipes ALL stuck 'denied' entries so the next launch can prompt fresh."

tccutil reset Microphone           "$BUNDLE_ID" 2>/dev/null && ok "Microphone reset"      || warn "Microphone: not previously granted (ok)"
tccutil reset ScreenCapture        "$BUNDLE_ID" 2>/dev/null && ok "ScreenCapture reset"   || warn "ScreenCapture: not previously granted (ok)"
tccutil reset Accessibility        "$BUNDLE_ID" 2>/dev/null && ok "Accessibility reset"   || warn "Accessibility: not previously granted (ok)"
tccutil reset SpeechRecognition    "$BUNDLE_ID" 2>/dev/null && ok "SpeechRecognition reset" || warn "SpeechRecognition: not previously granted (ok)"
tccutil reset SystemPolicyAllFiles "$BUNDLE_ID" 2>/dev/null && ok "FullDiskAccess reset"  || warn "FullDiskAccess: not previously granted (ok)"

# ── 4. Done ───────────────────────────────────────────────────────────
step "Done"
cat <<EOF

What just happened
  - The codesigning identity "$CERT_NAME" is now valid in your login keychain.
  - All TCC entries for "$BUNDLE_ID" were reset.

Next steps
  1. Rebuild the macOS app so it gets signed with the new identity:
       ./build-macos.sh arm
     (or: cd src-tauri && cargo tauri build --target aarch64-apple-darwin)
  2. Open the new DMG, drag DevOps Spike.app to /Applications, and launch
     from /Applications (not from target/release/bundle/ — that's a different
     path and TCC will treat it as another bundle).
  3. macOS will prompt ONCE for Screen Recording + Microphone. Grant both.
  4. From now on, every rebuild keeps your grants because the cert hash is
     stable (TCC matches against the cert, not the per-build cdhash).

Verify it took
  security find-identity -p codesigning -v | grep "$CERT_NAME"
  codesign -dvv "/Applications/DevOps Spike.app" 2>&1 | grep Authority

EOF
