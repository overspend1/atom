#!/bin/bash
# Builds the Atom Android app: Rust → libatom_app.so per ABI, then a NativeActivity APK
# with aapt2, zipalign and apksigner (no Gradle). Needs ANDROID_HOME with build-tools,
# platforms;android-36 and NDK r30 or newer (ANDROID_NDK_HOME; Slint's prebuilt Skia
# needs its libc++), plus cargo-ndk.
# Signing: KEYSTORE / KEYSTORE_PASS (/ KEY_ALIAS), else a debug key kept in ~/.android.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
app=$(dirname "$here")
out=${OUT:-$app/target/android}
abis=${ABIS:-"arm64-v8a x86_64"}
sdk=${ANDROID_HOME:?set ANDROID_HOME}
bt=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)
version=$(grep -m1 '^version' "$app/Cargo.toml" | cut -d'"' -f2)
IFS=. read -r ma mi pa <<<"$version"
code=$((ma * 10000 + mi * 100 + pa))
# Slint compiles a small Java helper against this; cargo-ndk sets ANDROID_PLATFORM to
# the minimum API, which needn't be installed.
export ANDROID_JAR=$platform/android.jar

rm -rf "$out" && mkdir -p "$out/stage/lib"
cd "$app"
targs=(); for a in $abis; do targs+=(-t "$a"); done
cargo ndk "${targs[@]}" -P 26 -o "$out/stage/lib" build --release --lib

sed -e "s/@VERSION@/$version/" -e "s/@VERSION_CODE@/$code/" "$here/AndroidManifest.xml" > "$out/AndroidManifest.xml"
"$bt/aapt2" compile --dir "$here/res" -o "$out/res.zip"
"$bt/aapt2" link -o "$out/base.apk" -I "$platform/android.jar" --manifest "$out/AndroidManifest.xml" "$out/res.zip"
# Native libraries go in compressed (half the download); Android extracts them on install.
(cd "$out/stage" && zip -q -9 -r "$out/base.apk" lib)
"$bt/zipalign" -f -P 16 4 "$out/base.apk" "$out/aligned.apk"

if [ -n "${KEYSTORE:-}" ]; then
  ks=$KEYSTORE; pass=$KEYSTORE_PASS; alias=${KEY_ALIAS:-atom}
else
  # Kept outside the build folder: Android only installs an update signed by the same key.
  ks=${HOME}/.android/atom-debug.keystore; pass=android; alias=atom
  mkdir -p "$(dirname "$ks")"
  [ -f "$ks" ] || keytool -genkeypair -keystore "$ks" -storepass "$pass" -keypass "$pass" -alias "$alias" \
    -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Atom debug" >/dev/null 2>&1
fi
"$bt/apksigner" sign --ks "$ks" --ks-pass "pass:$pass" --ks-key-alias "$alias" --out "$out/atom-android.apk" "$out/aligned.apk"
"$bt/apksigner" verify "$out/atom-android.apk"
ls -la "$out/atom-android.apk"
