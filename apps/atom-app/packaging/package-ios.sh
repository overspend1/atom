#!/bin/bash
# Bundles the iOS build into an unsigned IPA (sideload it with AltStore, Sideloadly or
# TrollStore, which sign it for your device), or into a simulator .app.
#   package-ios.sh TARGET   aarch64-apple-ios → Atom-ios.ipa; aarch64-apple-ios-sim → dist-sim/Atom.app
set -euo pipefail
target=$1
here=$(cd "$(dirname "$0")" && pwd)
version=$(grep -m1 '^version' apps/atom-app/Cargo.toml | cut -d'"' -f2)
if [ "$target" = aarch64-apple-ios ]; then plat=iPhoneOS; dist=dist-ios/Payload; else plat=iPhoneSimulator; dist=dist-sim; fi
rm -rf "${dist%/Payload}" && a=$dist/Atom.app && mkdir -p "$a"
cp "apps/atom-app/target/$target/release/atom-app" "$a/Atom"
sed -e "s/@VERSION@/$version/g" -e "s/@PLATFORM@/$plat/" -e "s/@PLATFORM_LOWER@/$(tr A-Z a-z <<<"$plat")/" "$here/Info-ios.plist" > "$a/Info.plist"
plutil -lint "$a/Info.plist"
for spec in 60x60@2x:120 60x60@3x:180 76x76@2x:152 83.5x83.5@2x:167; do
  sips -z "${spec#*:}" "${spec#*:}" "$here/icon-ios-1024.png" --out "$a/AppIcon${spec%:*}.png" >/dev/null
done
printf 'APPL????' > "$a/PkgInfo"
if [ "$target" = aarch64-apple-ios ]; then
  (cd dist-ios && zip -qry ../Atom-ios.ipa Payload)
  echo Atom-ios.ipa
else
  codesign --force -s - "$a"
  echo "$a"
fi
