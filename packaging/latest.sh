#!/usr/bin/env bash
# What the remote reads to learn of a new release: its version, and its archive's name, size and checksum. It lies among
# the release's downloads as latest.json, where .github/workflows/release.yml puts it.
# Usage: latest.sh <folder with r3cui-<version>.tar.gz> <version>
# Output: latest.json, on stdout.
set -euo pipefail

FOLDER="${1:?usage: latest.sh <folder> <version>}"
VERSION="${2:?usage: latest.sh <folder> <version>}"
FILE="r3cui-$VERSION.tar.gz"
[ -f "$FOLDER/$FILE" ] || { echo "no $FOLDER/$FILE to describe" >&2; exit 1; }

if command -v sha256sum >/dev/null; then SUM=$(sha256sum < "$FOLDER/$FILE"); else SUM=$(shasum -a 256 < "$FOLDER/$FILE"); fi
SIZE=$(wc -c < "$FOLDER/$FILE")
printf '{\n  "version": "%s",\n  "published_at": "%s",\n  "file": "%s",\n  "size": %d,\n  "sha256": "%s"\n}\n' \
  "$VERSION" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$FILE" "$SIZE" "${SUM%% *}"
