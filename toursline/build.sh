#!/bin/zsh
set -eu
cd "${0:A:h}"
[[ "${1:-}" =~ '^TL[0-9]{10}$' ]] || { echo 'Usage: ./build.sh TLxxxxxxxxxx'; exit 64; }
umask 077
dest="${LITE_BUILD_DIR:-${PWD:h}/build/toursline}"
mkdir -p "$dest"
temp=$(mktemp -d "${TMPDIR:-/tmp}/toursline-build.XXXXXX")
trap 'rm -rf "$temp"' EXIT
app="$temp/Agent Screen Lite.app"
res="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$res"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>cafe.tito.agent-screen.toursline</string>
<key>CFBundleExecutable</key><string>ScreenLite</string>
<key>CFBundleName</key><string>Agent Screen Lite</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>7</string>
<key>CFBundleShortVersionString</key><string>0.5.2</string>
<key>TargetDisplay</key><string>$1</string>
<key>LSUIElement</key><true/>
<key>NSBluetoothAlwaysUsageDescription</key><string>同步 Agent Screen 点阵动画到指定通行线运动屏。</string>
</dict></plist>
PLIST
cp Plan.swift Radio.swift Engine.swift main.swift "$temp/"
swiftc -O -whole-module-optimization -module-cache-path /tmp/tl-swift-modules "$temp"/*.swift -o "$app/Contents/MacOS/ScreenLite"
python3 -B assets.py "$res/Frames"
cp panel.js ../licenses/LICENSE-DotsEngine.txt "$res"
codesign --sign - --force "$app"
codesign --verify "$app"
final="$dest/Agent Screen Lite.app"
if [[ -d "$final" ]]; then
    [[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$final/Contents/Info.plist")" == cafe.tito.agent-screen.toursline ]] || exit 65
    mv "$final" "$dest/previous-$(date +%s).app"
fi
ditto --noextattr --norsrc "$app" "$final"
codesign --verify "$final"
echo "${final:A}"
