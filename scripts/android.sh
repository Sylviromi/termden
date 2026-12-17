#!/bin/sh
# Build the signed termden phone app (mobile/).
# usage: scripts/android.sh [aarch64|x86_64]   default aarch64 (phones); x86_64 for the emulator
# The APK lands in target/android/termden.apk (install the first one with
# `adb install -r`). Phone builds (aarch64) are then uploaded to the update
# folder Caddy serves on rivy-heart (http://<relay host>/termden/), where the
# app finds them. TERMDEN_APP_DEST overrides the scp target; empty skips it.
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=${1:-aarch64}
export JAVA_HOME=${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
export NDK_HOME=${NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | tail -1)}

KEYDIR=$HOME/.config/termden
PROPS=$KEYDIR/android-keystore.properties
if [ ! -f "$PROPS" ]; then
  mkdir -p "$KEYDIR"
  PW=$(head -c 24 /dev/urandom | base64 | tr -d '/+=')
  keytool -genkeypair -keystore "$KEYDIR/android-release.jks" -alias termden -keyalg RSA -keysize 4096 \
    -validity 36500 -storepass "$PW" -keypass "$PW" -dname "CN=termden"
  printf 'storeFile=%s\npassword=%s\nkeyAlias=termden\n' "$KEYDIR/android-release.jks" "$PW" > "$PROPS"
  chmod 600 "$PROPS" "$KEYDIR/android-release.jks"
  echo "created $KEYDIR/android-release.jks: back it up, updates must be signed with it"
fi

# The build number orders updates: the commit count, as versionCode.
export TERMDEN_APP_BUILD=${TERMDEN_APP_BUILD:-$(git -C "$ROOT" rev-list --count HEAD)}

# The Rust core (mobile/core), cross-built with the NDK's clang as linker.
case $TARGET in
  aarch64) ABI=arm64-v8a ;;
  x86_64) ABI=x86_64 ;;
  *) echo "usage: scripts/android.sh [aarch64|x86_64]" >&2; exit 2 ;;
esac
TRIPLE=$TARGET-linux-android
CLANG=$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/${TRIPLE}26-clang
ENV_TRIPLE=$(echo "$TRIPLE" | tr 'a-z-' 'A-Z_')
export "CARGO_TARGET_${ENV_TRIPLE}_LINKER=$CLANG" "CC_$(echo "$TRIPLE" | tr '-' '_')=$CLANG"
cd "$ROOT/mobile/core"
nice -n 19 cargo build --release --target "$TRIPLE"
JNI=$ROOT/mobile/android/app/src/main/jniLibs
rm -rf "$JNI" && mkdir -p "$JNI/$ABI"
cp "target/$TRIPLE/release/libtermden_phone.so" "$JNI/$ABI/"
# Its Kotlin bindings, read from a host build (the release one is stripped).
nice -n 19 cargo build --features bindgen
rm -rf "$ROOT/mobile/android/app/build/generated/uniffi"
./target/debug/uniffi-bindgen generate --library target/debug/libtermden_phone.so --language kotlin \
  --no-format --out-dir "$ROOT/mobile/android/app/build/generated/uniffi"

cd "$ROOT/mobile/android"
echo "sdk.dir=$ANDROID_HOME" > local.properties
nice -n 19 ./gradlew --no-daemon -q assembleRelease -PtermdenBuild="$TERMDEN_APP_BUILD" -PtermdenAbi="$ABI"
OUT=$ROOT/target/android
mkdir -p "$OUT"
cp app/build/outputs/apk/release/app-release.apk "$OUT/termden.apk"
echo "built $OUT/termden.apk (build $TERMDEN_APP_BUILD)"

DEST=${TERMDEN_APP_DEST-$( [ "$TARGET" = aarch64 ] && echo rivy-heart:/var/lib/termden-app )}
[ -n "$DEST" ] || exit 0

# Notes for the phone's update popup: commits touching mobile/ since the
# build this script last published, remembered in LASTBUILD.
LASTBUILD=$KEYDIR/android-last-build
PREV=$(cat "$LASTBUILD" 2>/dev/null)
if [ -n "$PREV" ] && [ "$PREV" -lt "$TERMDEN_APP_BUILD" ] 2>/dev/null; then
  NOTES=$(git -C "$ROOT" log --format='- %s' "HEAD~$((TERMDEN_APP_BUILD - PREV))..HEAD" -- mobile/)
else
  NOTES=$(git -C "$ROOT" log -1 --format='- %s' -- mobile/)
fi
[ -n "$NOTES" ] || NOTES="- Bug fixes and improvements"
NOTES=$(echo "$NOTES" | sed -E 's/^- [a-z]+\(mobile\): /- /')

python3 -c '
import json, sys
build, abi, sha256, notes = sys.argv[1:5]
print(json.dumps({"build": int(build), "abi": abi, "sha256": sha256, "notes": notes}))
' "$TERMDEN_APP_BUILD" "$TARGET" "$(sha256sum "$OUT/termden.apk" | cut -d' ' -f1)" "$NOTES" > "$OUT/build.json"
HOST=${DEST%%:*} DIR=${DEST#*:}
ssh "$HOST" "mkdir -p '$DIR/.upload'"
scp -q "$OUT/termden.apk" "$OUT/build.json" "$HOST:$DIR/.upload/"
# The APK goes in before build.json, so a phone never fetches a half-written
# or older APK for a new build number.
ssh "$HOST" "chmod 644 '$DIR/.upload/'* && mv '$DIR/.upload/termden.apk' '$DIR/termden.apk' && mv '$DIR/.upload/build.json' '$DIR/build.json'"
echo "$TERMDEN_APP_BUILD" > "$LASTBUILD"
echo "published build $TERMDEN_APP_BUILD for $TARGET phones to $DEST"
