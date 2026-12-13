#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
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
"$TOOLS/aapt2" compile --dir "$ROOT/app/src/main/res" -o "$BUILD/resources.zip"
"$TOOLS/aapt2" link -o "$BUILD/unsigned.apk" -I "$JAR" \
  --manifest "$ROOT/app/src/main/AndroidManifest.xml" --java "$BUILD/generated" \
  --min-sdk-version 26 --target-sdk-version 35 \
  "$BUILD/resources.zip"
sources=()
while IFS= read -r file; do sources+=("$file"); done < <(find "$ROOT/app/src/main/java" "$BUILD/generated" -name '*.java')
javac -encoding UTF-8 --release 8 -classpath "$JAR" -d "$BUILD/classes" "${sources[@]}"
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
  --out "$ROOT/dist/agent-screen.apk" "$BUILD/aligned.apk"
"$TOOLS/apksigner" verify "$ROOT/dist/agent-screen.apk"
printf '%s\n' "$ROOT/dist/agent-screen.apk"
