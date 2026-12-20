#!/usr/bin/env bash
# Disposable, offline screenshot build. Nothing in inkTest enters either production APK.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/agent-screen-ink-preview.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
SRC="$WORK/android/app/src"
mkdir -p "$SRC/main" "$SRC/ink" "$SRC/test" "$WORK/fonts" "$WORK/visuals" "$WORK/licenses"
for tree in main/res main/java ink/res ink/java test/java; do
  cp -R "$ROOT/app/src/$tree" "$SRC/$tree"
done
cp "$ROOT/app/src/inkTest/preview/MainActivity.java" "$SRC/ink/java/cafe/tito/agentscreen/MainActivity.java"
cp "$ROOT/app/src/inkTest/java/cafe/tito/agentscreen/InkSnapshotCheck.java" "$SRC/ink/java/cafe/tito/agentscreen/"
cp "$ROOT/../fonts/"{MiSans-Bold.ttf,MiSans-Medium.ttf,LICENSE-MiSans.pdf} "$WORK/fonts/"
cp "$ROOT/../visuals/dot-matrix.json" "$WORK/visuals/"
cp "$ROOT/../licenses/LICENSE-DotsEngine.txt" "$WORK/licenses/"

sed -e '/android.permission.INTERNET/d' -e 's/usesCleartextTraffic="true"/usesCleartextTraffic="false"/' \
  "$ROOT/app/src/main/AndroidManifest.xml" > "$SRC/main/AndroidManifest.xml"
sed -e 's/cafe\.tito\.agentscreen\.ink/cafe.tito.agentscreen.ink.preview/g' \
    -e 's/Agent Screen Ink"/Agent Screen Ink Preview"/g' \
  "$ROOT/build.sh" > "$WORK/android/build.sh"
# Never sign test code with a persistent development or release key.
unset ANDROID_KEYSTORE ANDROID_KEY_ALIAS ANDROID_STORE_PASS ANDROID_KEY_PASS
APK="$(bash "$WORK/android/build.sh" --ink)"
SDK="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
AAPT="$SDK/build-tools/${ANDROID_BUILD_TOOLS:-35.0.0}/aapt2"
badging="$("$AAPT" dump badging "$APK")"
[[ "$badging" == *"package: name='cafe.tito.agentscreen.ink.preview'"* ]]
[[ "$badging" == *"launchable-activity: name='cafe.tito.agentscreen.MainActivity'"* ]]
[[ "$badging" != *"android.permission.INTERNET"* ]]
mkdir -p "$ROOT/dist"
cp "$APK" "$ROOT/dist/agent-screen-ink-preview.apk"
printf '%s\n' "$ROOT/dist/agent-screen-ink-preview.apk"
