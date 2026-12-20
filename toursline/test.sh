#!/bin/zsh
set -eu
cd "${0:A:h}"
d=$(mktemp -d "${TMPDIR:-/tmp}/toursline-test.XXXXXX")
trap 'rm -rf "$d"' EXIT
cp Plan.swift PlanTests.swift "$d/"
swiftc -whole-module-optimization -module-cache-path /tmp/tl-swift-modules "$d"/*.swift -o "$d/test"
"$d/test"
node --check panel.js
python3 -B -m unittest discover -v
python3 -B assets.py "$d/Frames"
node test_panel.cjs "$d/Frames/working-codex.gif"
