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
if [[ -d ../licenses ]]; then
    cp -R ../licenses "$task_stage_app/Contents/Resources/"
fi
/usr/libexec/PlistBuddy -c "Add :AgentScreenRoot string $task_backend_root" "$task_stage_app/Contents/Info.plist"
cp AgentScreen.swift WiFiSetup.swift "$task_stage/"
/usr/bin/xcrun swiftc -swift-version 5 -parse-as-library -O -module-cache-path "$task_cache" \
    -framework Cocoa -framework CoreWLAN -framework CoreLocation \
    "$task_stage/AgentScreen.swift" "$task_stage/WiFiSetup.swift" -o "$task_stage_app/Contents/MacOS/AgentScreen"
# File-provider folders may reattach FinderInfo between clearing it and signing.
# Sign outside that folder, then verify the copied bundle in its final location.
/usr/bin/xattr -cr "$task_stage_app"
/usr/bin/codesign --force --sign - "$task_stage_app"
/usr/bin/codesign --verify --strict "$task_stage_app"
/usr/bin/ditto --noextattr --norsrc "$task_stage_app" "$task_app"
/usr/bin/xattr -cr "$task_app"
/usr/bin/codesign --verify --strict "$task_app"
print -r -- "$task_app"
