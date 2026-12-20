#!/bin/zsh
set -euo pipefail
cd -- "$(dirname -- "$0")"
task_app="${1:-$PWD/dist/Agent Screen.app}"
task_build_root="${task_app:h}"
task_cache="${TMPDIR:-/tmp}/agent-screen-swift-module-cache"
task_backend_root="${AGENT_SCREEN_BACKEND_ROOT:-${PWD:h}}"
task_stage="$(mktemp -d "${TMPDIR:-/tmp}/agent-screen-build.XXXXXX")"
trap 'rm -rf -- "$task_stage"' EXIT
task_stage_app="$task_stage/Agent Screen.app"
mkdir -p "$task_stage_app/Contents/MacOS" "$task_stage_app/Contents/Resources" "$task_cache" "$task_build_root"
cp Info.plist "$task_stage_app/Contents/Info.plist"
resources="$task_stage_app/Contents/Resources"
/usr/bin/xcrun swift -module-cache-path "$task_cache" MakeIcon.swift "$resources/AgentScreen.icns" >/dev/null
mkdir -p "$resources/licenses"
cp ../licenses/LICENSE-DotsEngine.txt ../licenses/suncalc-BSD-2-Clause.txt "$resources/licenses/"
cp ../LICENSE "$resources/"
if [[ -n "${AGENT_SCREEN_BUNDLE_BINARY:-}" ]]; then
    # Explicitly allow only public assets. Never package a working checkout or its runtime links.
    mkdir -p "$resources"/{fonts,icons,visuals,android/dist}
    cp ../fonts/MiSans-{Bold,Medium,Regular}.ttf ../fonts/LICENSE-MiSans.pdf "$resources/fonts/"
    cp ../icons/{antigravity,claude,codex,copilot,cursor,gemini,grok,kimi,mimo,nowledge,opencode,workbuddy,zcode,zed}.png \
        ../icons/LICENSE-LobeIcons.txt "$resources/icons/"
    cp ../visuals/dot-matrix.json "$resources/visuals/"
    cp ../android/dist/agent-screen.apk "$resources/android/dist/"
    cp "$AGENT_SCREEN_BUNDLE_BINARY" "$task_stage_app/Contents/MacOS/agent-screen"
else
    /usr/libexec/PlistBuddy -c "Add :AgentScreenRoot string $task_backend_root" "$task_stage_app/Contents/Info.plist"
fi
cp AgentScreen.swift WiFiSetup.swift BundledRuntime.swift AndroidBridge.swift AndroidWireless.swift AndroidUSB.swift "$task_stage/"
/usr/bin/xcrun swiftc -swift-version 5 -parse-as-library -O -module-cache-path "$task_cache" \
    -target "$(uname -m)-apple-macosx12.0" -file-prefix-map "$task_stage=/src" \
    -framework Cocoa -framework CoreWLAN -framework CoreLocation \
    "$task_stage/"*.swift -o "$task_stage_app/Contents/MacOS/AgentScreen"
# File-provider folders may reattach FinderInfo between clearing it and signing.
# Sign outside that folder, then verify the copied bundle in its final location.
/usr/bin/xattr -cr "$task_stage_app"
if [[ -x "$task_stage_app/Contents/MacOS/agent-screen" ]]; then
    /usr/bin/codesign --force --sign - "$task_stage_app/Contents/MacOS/agent-screen"
fi
/usr/bin/codesign --force --sign - "$task_stage_app"
/usr/bin/codesign --verify --deep --strict "$task_stage_app"
/usr/bin/ditto --noextattr --norsrc "$task_stage_app" "$task_app"
/usr/bin/xattr -cr "$task_app"
/usr/bin/codesign --verify --deep --strict "$task_app"
print -r -- "$task_app"
