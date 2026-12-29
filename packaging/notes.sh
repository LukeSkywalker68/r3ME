#!/usr/bin/env bash
# What stands on the page of a release: what CHANGELOG.md says of that version, and where all of its commits are.
# Usage: notes.sh <version> <owner/repository>
# Output: Markdown, on stdout. It fails for a version that CHANGELOG.md has no list of.
set -euo pipefail

VERSION="${1:?usage: notes.sh <version> <owner/repository>}"
REPOSITORY="${2:?usage: notes.sh <version> <owner/repository>}"
cd "$(dirname "$0")/.."

# From its heading to the next. The versions of r3cui from before the fork have theirs written otherwise: "## [0.7.0](...".
NOTES=$(awk -v version="$VERSION" '/^##? / { on = ($1 == "##" && $2 == version); next } on' CHANGELOG.md | sed '/./,$!d')
[ -n "$NOTES" ] || { echo "CHANGELOG.md has nothing on $VERSION" >&2; exit 1; }

BEFORE=$(git tag --list 'v*' --sort=v:refname | awk -v tag="v$VERSION" '$0 == tag { exit } { before = $0 } END { print before }')
if [ -n "$BEFORE" ]; then ALL="compare/$BEFORE...v$VERSION"; else ALL="commits/v$VERSION"; fi
printf '%s\n\n**Every change:** https://github.com/%s/%s\n' "$NOTES" "$REPOSITORY" "$ALL"
