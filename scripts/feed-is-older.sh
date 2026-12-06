#!/bin/bash
# Release workflow helper: whether publishing <new version> to the update feed would move it backwards.
#   feed-is-older.sh <new version> <current latest.json, or a missing file>
# Exits 0 (publish) when there is no feed yet, or <new> is the same as or newer than the feed's version (a rebuild of the
# same tag replaces it). Exits 1 (don't publish) when the feed already offers a newer version, so rebuilding an old tag,
# or an old release finishing last, never takes installed copies back to an older Huburt.
set -euo pipefail
new=${1#v}; current_file=$2
[ -s "$current_file" ] || exit 0
current=$(jq -r '.version // empty' "$current_file")
[ -n "$current" ] || exit 0
highest=$(printf '%s\n%s\n' "$new" "$current" | sort -V | tail -1)
if [ "$highest" = "$new" ]; then exit 0; fi
echo "The update feed already offers $current, newer than $new: leaving it as it is."
exit 1
