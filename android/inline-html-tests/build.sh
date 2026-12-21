#!/usr/bin/env bash
# Build only by default. Pass --run emulator-PORT for a disposable x86_64 AVD.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
if [[ $# != 0 && ! ( $# == 2 && $1 == --run && $2 =~ ^emulator-[0-9]+$ ) ]]; then
    echo "Usage: $0 [--run emulator-PORT]" >&2
    exit 2
fi
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/27.2.12479018}"
export JAVA_HOME="${JAVA_HOME:-$HOME/Android/jdk-21}"
TOOLS="$SDK/build-tools/${ANDROID_BUILD_TOOLS:-35.0.0}"
PLATFORM="$SDK/platforms/android-${ANDROID_API:-36}/android.jar"
TEST=android/inline-html-tests
PKG=org.jcode.mobile.inlinehtmltests
OUT="$ROOT/target/android-inline-html-tests"
mkdir -p "$OUT"
STAGE="$(mktemp -d "$OUT/build.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/classes" "$STAGE/dex/lib/x86_64"
"$TOOLS/aapt2" link --debug-mode -I "$PLATFORM" --manifest "$TEST/AndroidManifest.xml" -o "$STAGE/test.apk"
"$JAVA_HOME/bin/javac" --release 8 -Xlint:-options -classpath "$PLATFORM" -d "$STAGE/classes" \
    android/app/src/main/java/org/jcode/mobile/InlineHtml{,Surfaces}.java "$TEST/InlineHtmlInstrumentation.java"
"$JAVA_HOME/bin/jar" cf "$STAGE/classes.jar" -C "$STAGE/classes" .
"$TOOLS/d8" --min-api 26 --lib "$PLATFORM" --output "$STAGE/dex" "$STAGE/classes.jar"
"$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/x86_64-linux-android26-clang" -fPIC -shared \
    -Wl,-z,max-page-size=16384 "$TEST/host.c" -landroid -o "$STAGE/dex/lib/x86_64/libinline_fixture.so"
(cd "$STAGE/dex" && zip -q -r "$STAGE/test.apk" classes.dex lib)
"$TOOLS/zipalign" -f 4 "$STAGE/test.apk" "$STAGE/aligned.apk"
"$TOOLS/apksigner" sign --ks "$HOME/.android/jcode-debug.keystore" --ks-pass pass:android \
    --key-pass pass:android --ks-key-alias androiddebugkey --out "$OUT/test.apk" "$STAGE/aligned.apk"
"$TOOLS/apksigner" verify "$OUT/test.apk"
echo "Built $OUT/test.apk"
[[ $# == 2 ]] || exit 0
adb=("$SDK/platform-tools/adb" -s "$2")
[[ "$("${adb[@]}" shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]] || exit 1
# Never replace an existing installation. Only remove the package we just installed.
[[ -z "$("${adb[@]}" shell pm list packages "$PKG")" ]] || { echo "Test package already installed" >&2; exit 1; }
"${adb[@]}" install -t "$OUT/test.apk"
trap '"${adb[@]}" uninstall "$PKG"; rm -rf "$STAGE"' EXIT
timeout 90s "${adb[@]}" shell am instrument -w -r "$PKG/org.jcode.mobile.InlineHtmlInstrumentation" \
    | tr -d '\r' | tee "$OUT/result.txt"
python3 scripts/android-instrumentation-result.py "$OUT/result.txt"
