#!/bin/bash
# Checks the release workflow's helper scripts (run by CI): the update feed and the signing-secrets check.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

# update-feed.sh: both platforms, each URL on the release, each signature as given
mkdir "$tmp/files"
touch "$tmp/files/Huburt_1.2.3_macos-arm64.app.tar.gz" "$tmp/files/Huburt_1.2.3_x64-setup.exe" "$tmp/files/Huburt_1.2.3_x64_en-US.msi"
printf 'MACSIG\n' > "$tmp/files/Huburt_1.2.3_macos-arm64.app.tar.gz.sig"
printf 'WINSIG\n' > "$tmp/files/Huburt_1.2.3_x64-setup.exe.sig"
./update-feed.sh v1.2.3 owner/repo "$tmp/files" > "$tmp/latest.json"
[ "$(jq -r .version "$tmp/latest.json")" = "1.2.3" ] || fail "version"
[ "$(jq -r '.platforms["darwin-aarch64"].url' "$tmp/latest.json")" = "https://github.com/owner/repo/releases/download/v1.2.3/Huburt_1.2.3_macos-arm64.app.tar.gz" ] || fail "mac url"
[ "$(jq -r '.platforms["darwin-aarch64"].signature' "$tmp/latest.json")" = "MACSIG" ] || fail "mac signature"
[ "$(jq -r '.platforms["windows-x86_64"].url' "$tmp/latest.json")" = "https://github.com/owner/repo/releases/download/v1.2.3/Huburt_1.2.3_x64-setup.exe" ] || fail "windows url"
[ "$(jq -r '.platforms["windows-x86_64"].signature' "$tmp/latest.json")" = "WINSIG" ] || fail "windows signature"
rm "$tmp/files/Huburt_1.2.3_x64-setup.exe.sig"
if ./update-feed.sh v1.2.3 owner/repo "$tmp/files" > /dev/null 2>&1; then fail "a missing signature must stop the feed"; fi

# check-secrets.sh: none = unsigned, all = signed, some = error, a missing required secret = error
out() { env -i PATH="$PATH" "$@" ./check-secrets.sh Test KEY -- A B 2>&1; }
out KEY=k | grep -q "signed=false" || fail "no signing secrets should be an unsigned build"
out KEY=k A=1 B=2 | grep -q "signed=true" || fail "all signing secrets should sign"
if msg=$(out KEY=k A=1); then fail "only some signing secrets must fail"; fi
grep -q "Also set B" <<< "$msg" || fail "the error must name the missing secret"
if out A=1 B=2 > /dev/null; then fail "a missing required secret must fail"; fi
# feed-is-older.sh: publish when there's no feed, the same version or a newer one; never move it backwards
echo '{"version":"1.2.3"}' > "$tmp/feed.json"
./feed-is-older.sh v1.2.3 "$tmp/nothing.json" || fail "no feed yet should publish"
./feed-is-older.sh v1.2.3 "$tmp/feed.json" || fail "a rebuild of the same version should publish"
./feed-is-older.sh v1.10.0 "$tmp/feed.json" || fail "a newer version should publish (1.10 > 1.2)"
if ./feed-is-older.sh v1.2.2 "$tmp/feed.json" > /dev/null; then fail "an older version must not replace the feed"; fi
if ./feed-is-older.sh v0.9.9 "$tmp/feed.json" > /dev/null; then fail "an older version must not replace the feed"; fi

echo "release scripts: ok"
