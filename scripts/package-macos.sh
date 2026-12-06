#!/bin/zsh
# Builds a downloadable Huburt.app for macOS and zips it into dist/.
#
# Unlike ./build.sh (the local development build, which keeps the core library in
# ~/Library/Application Support/Huburt/ so rebuilds don't change the signed app), this puts the core library INSIDE the app
# (Contents/Frameworks), so the zip works on any Mac of the same architecture.
#
# Signing: ad-hoc by default (no Apple Developer account needed). macOS Gatekeeper then asks people to approve the app once
# (see the README). With an Apple Developer ID:
#   SIGN_IDENTITY="Developer ID Application: ..."   signs for real, with the hardened runtime and a secure timestamp;
#   NOTARY_APPLE_ID, NOTARY_PASSWORD (an app-specific password) and NOTARY_TEAM_ID  also notarise it with Apple and staple
#   the ticket, so it opens with no warning at all.
#
# Updates: with TAURI_SIGNING_PRIVATE_KEY set (CI does this for releases), it also writes the update Huburt downloads
# (Huburt_<version>_macos-<arch>.app.tar.gz) and its signature (.sig), signed for this version.
set -e
cd "$(dirname "$0")/.."

VERSION=$(jq -r .version src-tauri/tauri.conf.json)
ARCH=$(uname -m); [ "$ARCH" = "x86_64" ] && ARCH=x64
SIGN=${SIGN_IDENTITY:--}
BUILT_APP=src-tauri/target/release/bundle/macos/Huburt.app   # the development bundle: left untouched
APP=dist/stage/Huburt.app                                       # the copy that gets the core inside and is signed
CORE=src-tauri/target/release/libhuburt_core.dylib
OUT=dist/Huburt_${VERSION}_macos-${ARCH}.zip
UPDATE=dist/Huburt_${VERSION}_macos-${ARCH}.app.tar.gz

if command -v cargo-tauri >/dev/null 2>&1; then TAURI=(cargo tauri); else TAURI=(npx --yes @tauri-apps/cli@2); fi

"${TAURI[@]}" build --bundles app                                          # the launcher and the app bundle
(cd src-tauri && cargo build --release --lib --features custom-protocol)   # the real app, as a library

# Work on a copy so the development bundle (and the signature ./build.sh gave it) isn't disturbed
rm -rf dist/stage && mkdir -p dist/stage
ditto "$BUILT_APP" "$APP"

# Put the core inside the bundle, then sign inside-out (library first, then the app that contains it)
mkdir -p "$APP/Contents/Frameworks"
cp "$CORE" "$APP/Contents/Frameworks/libhuburt_core.dylib"
if [ "$SIGN" = "-" ]; then
  echo "Signing ad-hoc (set SIGN_IDENTITY to a Developer ID to sign for real)"
  codesign --force --sign - "$APP/Contents/Frameworks/libhuburt_core.dylib"
  codesign --force --sign - "$APP"
else
  echo "Signing with $SIGN"
  codesign --force --options runtime --timestamp --sign "$SIGN" "$APP/Contents/Frameworks/libhuburt_core.dylib"
  codesign --force --options runtime --timestamp --sign "$SIGN" "$APP"
fi
codesign --verify --deep --strict "$APP"

mkdir -p dist
rm -f "$OUT" "$UPDATE" "$UPDATE.sig"

if [ -n "$NOTARY_APPLE_ID" ] && [ -n "$NOTARY_PASSWORD" ] && [ -n "$NOTARY_TEAM_ID" ] && [ "$SIGN" != "-" ]; then
  echo "Notarising with Apple (this usually takes a few minutes)"
  ditto -c -k --keepParent "$APP" dist/notarise.zip
  xcrun notarytool submit dist/notarise.zip --apple-id "$NOTARY_APPLE_ID" --password "$NOTARY_PASSWORD" --team-id "$NOTARY_TEAM_ID" --wait
  rm -f dist/notarise.zip
  xcrun stapler staple "$APP"
  xcrun stapler validate "$APP"
elif [ "$SIGN" != "-" ]; then
  echo "Note: signed but not notarised (set NOTARY_APPLE_ID, NOTARY_PASSWORD and NOTARY_TEAM_ID to notarise)"
fi

ditto -c -k --keepParent "$APP" "$OUT"
echo "Built $OUT ($(du -h "$OUT" | cut -f1))"
(cd dist && shasum -a 256 "$(basename "$OUT")")

if [ -n "$TAURI_SIGNING_PRIVATE_KEY" ]; then
  # The updater unpacks this over the installed app; its first path part must be the app itself
  tar -C dist/stage -czf "$UPDATE" Huburt.app
  "${TAURI[@]}" signer sign --app-version "$VERSION" "$UPDATE" >/dev/null
  echo "Built the update $UPDATE and its signature"
fi
rm -rf dist/stage
