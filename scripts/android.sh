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

# The app ships the same fonts as the desktop app.
F=$ROOT/crates/app/assets/fonts
cp "$F/JetBrainsMonoNerdFont-Regular.ttf" "$ROOT/mobile/ui/mono.ttf"
cp "$F/AdwaitaMono-Regular-termden.ttf" "$ROOT/mobile/ui/mono-symbols.ttf"
cp "$F/NotoSans-Regular.ttf" "$ROOT/mobile/ui/sans.ttf"
cp "$F/NotoSans-Medium.ttf" "$ROOT/mobile/ui/sans-medium.ttf"

# The build number orders updates: the commit count, like versionCode.
export TERMDEN_APP_BUILD=${TERMDEN_APP_BUILD:-$(git -C "$ROOT" rev-list --count HEAD)}
cd "$ROOT/mobile/src-tauri"
nice -n 19 cargo tauri android build --apk --target "$TARGET" --ci \
  --config "{\"bundle\":{\"android\":{\"versionCode\":$TERMDEN_APP_BUILD}}}"
OUT=$ROOT/target/android
mkdir -p "$OUT"
cp "$(find gen/android/app/build/outputs/apk -name '*release.apk' -newer Cargo.toml | head -1)" "$OUT/termden.apk"
echo "built $OUT/termden.apk (build $TERMDEN_APP_BUILD)"

DEST=${TERMDEN_APP_DEST-$( [ "$TARGET" = aarch64 ] && echo rivy-heart:/var/lib/termden-app )}
[ -n "$DEST" ] || exit 0
printf '{"build":%s,"abi":"%s","sha256":"%s"}\n' "$TERMDEN_APP_BUILD" "$TARGET" \
  "$(sha256sum "$OUT/termden.apk" | cut -d' ' -f1)" > "$OUT/build.json"
HOST=${DEST%%:*} DIR=${DEST#*:}
ssh "$HOST" "mkdir -p '$DIR/.upload'"
scp -q "$OUT/termden.apk" "$OUT/build.json" "$HOST:$DIR/.upload/"
# The APK goes in before build.json, so a phone never fetches a half-written
# or older APK for a new build number.
ssh "$HOST" "chmod 644 '$DIR/.upload/'* && mv '$DIR/.upload/termden.apk' '$DIR/termden.apk' && mv '$DIR/.upload/build.json' '$DIR/build.json'"
echo "published build $TERMDEN_APP_BUILD for $TARGET phones to $DEST"
