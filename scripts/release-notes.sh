#!/usr/bin/env bash
# Print the CHANGELOG section of one version: scripts/release-notes.sh 0.19.0-fork.1
set -euo pipefail

cd "$(dirname "$0")/.."
notes=$(awk -v heading="## [$1]" '
  index($0, "## [") == 1 { found = index($0, heading) == 1; next }
  found' CHANGELOG.md)
if [[ -z "${notes//[[:space:]]/}" ]]; then
  echo "CHANGELOG.md has no notes for $1" >&2
  exit 1
fi
printf '%s\n' "$notes"
