#!/bin/zsh
set -eu
cd "${0:A:h}"
[[ "${1:-}" =~ '^TL[0-9]{10}$' ]] || { echo 'Usage: ./inspect.sh TLxxxxxxxxxx [--build]'; exit 64; }
umask 077
base="${TMPDIR%/}/agent-screen-led-info-$UID"
mkdir -p "$base"
dir=$(mktemp -d "$base/run.XXXXXX")
app="$dir/Agent Screen LED Info.app"
mkdir -p "$app/Contents/MacOS"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>cafe.tito.agent-screen.led-info</string>
<key>CFBundleExecutable</key><string>LEDInfo</string>
<key>CFBundleName</key><string>Agent Screen LED Info</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>TargetDisplay</key><string>$1</string>
<key>LSUIElement</key><true/>
<key>NSBluetoothAlwaysUsageDescription</key><string>仅连接指定的通行线屏，读取蓝牙服务和标准设备信息，不发送控制指令。</string>
</dict></plist>
PLIST
swiftc -module-cache-path "$base/modules" Inspect.swift -o "$app/Contents/MacOS/LEDInfo"
codesign --sign - --force "$app"
codesign --verify "$app"
echo "$app"
if [[ "${2:-}" == --build ]]; then exit 0; fi
open -n -W "$app"
cat "$dir/inspection.log"
grep -q '^complete$' "$dir/inspection.log"
