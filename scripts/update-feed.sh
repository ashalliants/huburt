#!/bin/bash
# Writes latest.json, which tells installed copies of Huburt the newest version, where to download it, and its signature.
#   update-feed.sh <tag> <repository> <folder with the release files>  > latest.json
# The folder must hold the macOS update (*_macos-arm64.app.tar.gz) and the Windows installer (*-setup.exe), each with
# its .sig. Fails if either is missing, so a release never publishes a feed without both platforms.
set -euo pipefail
tag=$1; repo=$2; dir=$3
version="${tag#v}"
base="https://github.com/$repo/releases/download/$tag"

one() {   # the single file in $dir matching $1, with its signature
  local matches=("$dir"/$1)
  if [ ${#matches[@]} -ne 1 ] || [ ! -f "${matches[0]}" ] || [ ! -f "${matches[0]}.sig" ]; then
    echo "update-feed: expected exactly one $1 and its .sig in $dir" >&2
    exit 1
  fi
  basename "${matches[0]}"
}
mac=$(one '*_macos-arm64.app.tar.gz')
win=$(one '*-setup.exe')

jq -n --arg v "$version" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg repo "$repo" \
  --arg mac_url "$base/$mac" --rawfile mac_sig "$dir/$mac.sig" \
  --arg win_url "$base/$win" --rawfile win_sig "$dir/$win.sig" \
  '{version: $v, notes: "See https://github.com/\($repo)/releases/tag/v\($v)", pub_date: $date,
    platforms: {"darwin-aarch64": {url: $mac_url, signature: ($mac_sig | rtrimstr("\n"))},
                "windows-x86_64": {url: $win_url, signature: ($win_sig | rtrimstr("\n"))}}}'
