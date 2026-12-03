#!/bin/sh
# Build the signed termden phone app (mobile/).
# usage: scripts/android.sh [aarch64|x86_64]   default aarch64 (phones); x86_64 for the emulator
# The APK lands in target/android/termden.apk; install with `adb install -r`.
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

# The app ships the same fonts as the desktop app.
F=$ROOT/crates/app/assets/fonts
cp "$F/JetBrainsMonoNerdFont-Regular.ttf" "$ROOT/mobile/ui/mono.ttf"
cp "$F/AdwaitaMono-Regular-termden.ttf" "$ROOT/mobile/ui/mono-symbols.ttf"
cp "$F/NotoSans-Regular.ttf" "$ROOT/mobile/ui/sans.ttf"
cp "$F/NotoSans-Medium.ttf" "$ROOT/mobile/ui/sans-medium.ttf"

cd "$ROOT/mobile/src-tauri"
nice -n 19 cargo tauri android build --apk --target "$TARGET" --ci
OUT=$ROOT/target/android
mkdir -p "$OUT"
cp "$(find gen/android/app/build/outputs/apk -name '*release.apk' -newer Cargo.toml | head -1)" "$OUT/termden.apk"
echo "built $OUT/termden.apk"
