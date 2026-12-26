#!/bin/sh
# Downloads Phosphor icons into app/assets/icons/ph.
#
#   scripts/fetch_icons.sh rss house   regular and fill versions of these icons
#   scripts/fetch_icons.sh              every icon in icons.rs (regular and fill), plus
#                                       the web app's playlist icons (regular only)
set -eu
VERSION=2.1.1
BASE="https://unpkg.com/@phosphor-icons/core@$VERSION/assets"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIR="$ROOT/app/assets/icons/ph"
mkdir -p "$DIR/fill"

regular() { [ -s "$DIR/$1.svg" ] || curl -fsS "$BASE/regular/$1.svg" -o "$DIR/$1.svg"; }
fill() { [ -s "$DIR/fill/$1.svg" ] || curl -fsS "$BASE/fill/$1-fill.svg" -o "$DIR/fill/$1.svg"; }

if [ "$#" -gt 0 ]; then
  for name in "$@"; do regular "$name"; fill "$name"; done
  exit 0
fi
for name in $(sed -n 's/^ *[A-Za-z]* => "\([a-z0-9-]*\)",$/\1/p' "$ROOT/app/src/icons.rs"); do
  regular "$name"; fill "$name"
done
# Playlists carry a Phosphor icon name chosen in the web app, or one of the system
# playlists' icons.
for name in $(sed -n '/let icons = vec!\[/,/\];/s/.*"ph-\([a-z0-9-]*\)".*/\1/p' "$ROOT/../web/src/pages/playlists.rs") \
  car car-simple couch fast-forward hourglass play playlist sparkle train; do
  regular "$name"
done
