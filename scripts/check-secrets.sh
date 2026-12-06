#!/bin/bash
# Release workflow helper: checks a platform's signing secrets are all there, or all absent.
#   check-secrets.sh <platform> <required...> -- <signing set...>
# Every <required> secret must be set. The <signing set> must be all set (signed=true) or all unset (signed=false, with a
# warning that the build is unsigned); only some is an error naming the missing ones, instead of a signing attempt with
# empty values. Reads the values from the environment and prints only names. Writes signed=... to $GITHUB_OUTPUT if set.
set -euo pipefail
platform=$1; shift
required=()
while [ $# -gt 0 ] && [ "$1" != "--" ]; do required+=("$1"); shift; done
[ "${1:-}" = "--" ] && shift

for name in ${required[@]+"${required[@]}"}; do
  if [ -z "${!name:-}" ]; then
    echo "::error title=Missing secret::$name isn't set (see docs/RELEASING.md)."
    exit 1
  fi
done

present=(); missing=()
for name in "$@"; do
  if [ -n "${!name:-}" ]; then present+=("$name"); else missing+=("$name"); fi
done

if [ ${#present[@]} -eq 0 ]; then
  echo "::warning title=Unsigned $platform build::No $platform code-signing secrets, so this build isn't code-signed. See docs/RELEASING.md."
  signed=false
elif [ ${#missing[@]} -gt 0 ]; then
  echo "::error title=Incomplete $platform signing secrets::Also set ${missing[*]}, or remove the others for an unsigned build (see docs/RELEASING.md)."
  exit 1
else
  signed=true
fi
echo "signed=$signed"
if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "signed=$signed" >> "$GITHUB_OUTPUT"; fi
