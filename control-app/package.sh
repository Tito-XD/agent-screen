#!/bin/zsh
# Bundle the exact signed APK produced by android/build.sh alongside a fresh native host.
set -euo pipefail
cd -- "${0:h}/.."
[[ -s android/dist/agent-screen.apk ]] || { print -u2 '请先运行 android/build.sh'; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/agent-screen-rust-target}"
export RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$PWD=/src --remap-path-prefix=$HOME=/build"
zsh rust-backend/build.sh
export AGENT_SCREEN_BUNDLE_BINARY="$CARGO_TARGET_DIR/release/agent-screen"
version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' control-app/Info.plist)"
output="$PWD/control-app/dist"
archive="$output/Agent-Screen-$version-macOS-$(uname -m).zip"
stage="$(mktemp -d "${TMPDIR:-/tmp}/agent-screen-release.XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
zsh control-app/build.sh "$stage/Agent Screen.app"
mkdir -p "$output"
ditto -c -k --keepParent --noextattr --norsrc "$stage/Agent Screen.app" "$stage/release.zip"
ditto -x -k "$stage/release.zip" "$stage/verify"
checked="$stage/verify/Agent Screen.app"
codesign --verify --deep --strict "$checked"
cp control-app/{BundledRuntime,AndroidBridge,AndroidWireless}.swift control-app/tests/{CheckBundle,CheckAndroid}.swift "$stage/"
cache="${TMPDIR:-/tmp}/agent-screen-swift-module-cache"
xcrun swiftc -swift-version 5 -module-cache-path "$cache" \
    "$stage"/{BundledRuntime,CheckBundle}.swift -o "$stage/check-bundle"
"$stage/check-bundle" "$checked"
xcrun swiftc -swift-version 5 -module-cache-path "$cache" \
    "$stage"/{BundledRuntime,AndroidBridge,AndroidWireless,CheckAndroid}.swift -o "$stage/check-android"
"$stage/check-android"
cmp android/dist/agent-screen.apk "$checked/Contents/Resources/android/dist/agent-screen.apk"
diff -qr "$stage/Agent Screen.app" "$checked"
mv "$stage/release.zip" "$archive"
shasum -a 256 "$archive" android/dist/agent-screen.apk
