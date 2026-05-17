#!/bin/bash
# One-time setup: create a self-signed code-signing identity in the user's
# login keychain. macOS Sequoia is strict with ad-hoc (`codesign -s -`)
# signatures and routinely refuses to honor Screen Recording grants given to
# such bundles. A stable self-signed identity sidesteps the whole class of
# bugs because TCC matches grants against the (stable) cert chain, not the
# (unstable) ad-hoc cdhash.
#
# Idempotent: re-running detects existing cert and exits 0.

set -e
CERT_NAME="DevOps Spike Local CodeSign"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -p codesigning -v "$KEYCHAIN" | grep -q "$CERT_NAME"; then
    echo "✓ identity already present: $CERT_NAME"
    exit 0
fi

echo "▸ creating self-signed code-signing certificate '$CERT_NAME'..."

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

openssl pkcs12 -export \
    -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -out "$TMP/cert.p12" -name "$CERT_NAME" -passout pass: 2>/dev/null

echo "▸ importing into login keychain (you may be asked for your macOS password)..."
security import "$TMP/cert.p12" -k "$KEYCHAIN" -P "" \
    -T /usr/bin/codesign -A 2>/dev/null

# Allow codesign to use the key without prompting on every signing operation.
security set-key-partition-list -S "apple-tool:,apple:,codesign:" -s -k "" "$KEYCHAIN" 2>/dev/null || true

echo "✓ done. Verify with:"
echo "    security find-identity -p codesigning -v"
echo
echo "Next: run ./run.sh — it will pick up the new identity automatically."
