#!/usr/bin/env bash
# Compile every page blueprint into the GTK .ui files the prototype loads.
# Shared by the prototype and the renderer so the two cannot disagree.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
for blp in page-*.blp; do
    blueprint-compiler compile "$blp" > "build/${blp%.blp}.ui"
done
echo "compiled $(ls build/*.ui | wc -l) pages into $(pwd)/build"
