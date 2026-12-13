#!/usr/bin/env bash
# relink.app paketini kurar: release derlemesi, ikon, Info.plist ve imza.
#
#   scripts/bundle.sh            → target/bundle/Relink.app
#   RELINK_SIGN_IDENTITY="Developer ID Application: ..." scripts/bundle.sh
#
# İmza: RELINK_SIGN_IDENTITY verilmezse "relink Local Signing" sertifikası (varsa) kullanılır,
# yoksa ad-hoc imzalanır. Sabit bir kimlikle imzalamak önemli: macOS Keychain'deki şifrelere
# erişim izni imzaya bağlıdır; ad-hoc imzada her derlemeden sonra izin yeniden sorulur.
# Yerel sertifikayı bir kez oluşturmak için: scripts/create-signing-identity.sh
set -euo pipefail

cd "$(dirname "$0")/.."
NAME="Relink"
BIN="relink"
ID="dev.relink.app"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
OUT="target/bundle/$NAME.app"

echo "→ release derlemesi"
cargo build --release

echo "→ paket: $OUT"
rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp "target/release/$BIN" "$OUT/Contents/MacOS/$BIN"

echo "→ ikon"
ICONSET="target/bundle/AppIcon.iconset"
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  rsvg-convert -w "$size" -h "$size" packaging/icon.svg -o "$ICONSET/icon_${size}x${size}.png"
  rsvg-convert -w $((size * 2)) -h $((size * 2)) packaging/icon.svg -o "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$OUT/Contents/Resources/AppIcon.icns"

cat > "$OUT/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict>
</plist>
PLIST

IDENTITY="${RELINK_SIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]] && security find-certificate -c "relink Local Signing" >/dev/null 2>&1; then
  IDENTITY="relink Local Signing"
fi
if [[ -n "$IDENTITY" ]]; then
  echo "→ imza: $IDENTITY"
  codesign --force --sign "$IDENTITY" --identifier "$ID" "$OUT"
else
  echo "→ imza: ad-hoc (Keychain her derlemeden sonra izin isteyebilir)"
  codesign --force --sign - --identifier "$ID" "$OUT"
fi
codesign --verify --verbose=1 "$OUT"
echo "✓ $OUT"
