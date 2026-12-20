#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
if [[ $# == 0 ]]; then
  APK="$ROOT/dist/agent-screen.apk"
elif [[ $# == 1 && $1 == --ink ]]; then
  APK="$ROOT/dist/agent-screen-ink.apk"
else
  echo "Usage: bash android/build.sh [--ink]" >&2
  exit 2
fi
SDK="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
PLATFORM="${ANDROID_PLATFORM:-35}"
BUILD_TOOLS="${ANDROID_BUILD_TOOLS:-35.0.0}"
TOOLS="$SDK/build-tools/$BUILD_TOOLS"
JAR="$SDK/platforms/android-$PLATFORM/android.jar"
if [[ -z "${JAVA_HOME:-}" ]]; then
  if [[ -d /opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home ]]; then
    export JAVA_HOME=/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home
  else
    export JAVA_HOME="$(/usr/libexec/java_home -v 17)"
  fi
fi
export PATH="$JAVA_HOME/bin:$PATH"
for tool in aapt2 d8 zipalign apksigner; do
  [[ -x "$TOOLS/$tool" ]] || { echo "Missing $TOOLS/$tool" >&2; exit 1; }
done
[[ -f "$JAR" ]] || { echo "Missing $JAR" >&2; exit 1; }
BUILD="$(mktemp -d "${TMPDIR:-/tmp}/agent-screen-apk.XXXXXX")"
trap 'rm -rf "$BUILD"' EXIT
mkdir -p "$BUILD/generated" "$BUILD/classes" "$BUILD/dex" "$ROOT/dist" "$ROOT/.local"
mkdir -p "$BUILD/assets"
cp "$ROOT/../visuals/dot-matrix.json" "$ROOT/../licenses/LICENSE-DotsEngine.txt" "$BUILD/assets/"
"$TOOLS/aapt2" compile --dir "$ROOT/app/src/main/res" -o "$BUILD/resources.zip"
MANIFEST="$ROOT/app/src/main/AndroidManifest.xml"
link_args=("$BUILD/resources.zip")
source_roots=("$ROOT/app/src/main/java" "$BUILD/generated")
activity="cafe/tito/agentscreen/MainActivity.java"
if [[ ${1:-} == --ink ]]; then
  [[ -f "$ROOT/app/src/ink/java/$activity" ]] || { echo "Missing Ink MainActivity.java" >&2; exit 1; }
  source_roots+=("$ROOT/app/src/ink/java")
  # Share the permissions and Activity declaration, but keep a separate app ID and data directory.
  sed 's/android:label="Agent Screen"/android:label="Agent Screen Ink"/' \
    "$MANIFEST" > "$BUILD/AndroidManifest.xml"
  MANIFEST="$BUILD/AndroidManifest.xml"
  cp "$ROOT/../fonts/"{MiSans-Bold.ttf,MiSans-Medium.ttf,LICENSE-MiSans.pdf} "$BUILD/assets/"
  "$TOOLS/aapt2" compile --dir "$ROOT/app/src/ink/res" -o "$BUILD/ink.zip"
  link_args+=(--rename-manifest-package cafe.tito.agentscreen.ink
              --rename-resources-package cafe.tito.agentscreen.ink
              --custom-package cafe.tito.agentscreen
              --replace-version --version-name 0.13.0 --version-code 14
              --override-styles-instead-of-overlaying -R "$BUILD/ink.zip")
fi
"$TOOLS/aapt2" link -o "$BUILD/unsigned.apk" -I "$JAR" -A "$BUILD/assets" \
  --manifest "$MANIFEST" --java "$BUILD/generated" \
  --min-sdk-version 26 --target-sdk-version 35 \
  "${link_args[@]}"
sources=()
while IFS= read -r file; do
  if [[ ${1:-} == --ink && "$file" == "$ROOT/app/src/main/java/$activity" ]]; then continue; fi
  sources+=("$file")
done < <(find "${source_roots[@]}" -name '*.java')
javac -encoding UTF-8 --release 8 -classpath "$JAR" -d "$BUILD/classes" "${sources[@]}"
# Keep JVM-only checks out of the DEX and preserve the script's APK path on stdout.
javac -encoding UTF-8 --release 8 -classpath "$BUILD/classes:$JAR" -d "$BUILD/test" \
  "$ROOT/app/src/test/java/cafe/tito/agentscreen/WirelessPairingCheck.java" \
  "$ROOT/app/src/test/java/cafe/tito/agentscreen/SkyAnimationCheck.java" \
  "$ROOT/app/src/test/java/cafe/tito/agentscreen/DotAnimationCheck.java"
java -classpath "$BUILD/classes:$BUILD/test" cafe.tito.agentscreen.WirelessPairingCheck >&2
java -classpath "$BUILD/classes:$BUILD/test:$JAR" cafe.tito.agentscreen.DotAnimationCheck >&2
java -classpath "$BUILD/classes:$BUILD/test:$JAR" cafe.tito.agentscreen.SkyAnimationCheck >&2
classes=()
while IFS= read -r file; do classes+=("$file"); done < <(find "$BUILD/classes" -name '*.class')
"$TOOLS/d8" --min-api 26 --lib "$JAR" --output "$BUILD/dex" "${classes[@]}"
(cd "$BUILD/dex" && zip -q "$BUILD/unsigned.apk" classes*.dex)
"$TOOLS/zipalign" -f 4 "$BUILD/unsigned.apk" "$BUILD/aligned.apk"
KEYSTORE="${ANDROID_KEYSTORE:-$ROOT/.local/debug.keystore}"
if [[ ! -f "$KEYSTORE" ]]; then
  [[ "$KEYSTORE" == "$ROOT/.local/debug.keystore" ]] || { echo "Signing keystore does not exist" >&2; exit 1; }
  keytool -genkeypair -noprompt -keystore "$KEYSTORE" -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
    -dname 'CN=Agent Screen Development,O=Local,C=CN' >/dev/null 2>&1
  chmod 600 "$KEYSTORE"
fi
"$TOOLS/apksigner" sign --ks "$KEYSTORE" --ks-key-alias "${ANDROID_KEY_ALIAS:-androiddebugkey}" \
  --ks-pass "${ANDROID_STORE_PASS:-pass:android}" --key-pass "${ANDROID_KEY_PASS:-pass:android}" \
  --out "$APK" "$BUILD/aligned.apk"
"$TOOLS/apksigner" verify "$APK"
printf '%s\n' "$APK"
