#!/usr/bin/env bash
# Собирает JView.app для macOS — universal (Apple Silicon + Intel в одном файле)
# и упаковывает его в zip и dmg. Запускать на Mac из любой папки:
#
#     ./macos/build.sh
#
# Нужно: Xcode Command Line Tools (xcode-select --install) и Rust (rustup).
# Результат — в target/macos/:
#     JView.app, JView-v<версия>-macos.zip, JView-v<версия>-macos.dmg
#
# Переменные (необязательно):
#     JVIEW_VERSION=1.2.3   — номер версии (по умолчанию — из Cargo.toml)
#     SIGN_IDENTITY="Developer ID Application: …" — подписать своим сертификатом
#                             (по умолчанию — подпись «ad-hoc», без сертификата)
#     NO_DMG=1              — не делать dmg
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${JVIEW_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
export JVIEW_VERSION="$VERSION"
echo "==> JView $VERSION для macOS (universal)"

if command -v rustup >/dev/null 2>&1; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
fi

# Apple Silicon — с macOS 11, Intel — с macOS 10.15
echo "==> Сборка для Apple Silicon (arm64)"
MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release -p jview-mac --target aarch64-apple-darwin
echo "==> Сборка для Intel (x86_64)"
MACOSX_DEPLOYMENT_TARGET=10.15 cargo build --release -p jview-mac --target x86_64-apple-darwin

OUT=target/macos
APP="$OUT/JView.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

echo "==> Universal-файл (lipo)"
lipo -create -output "$APP/Contents/MacOS/JView" \
    target/aarch64-apple-darwin/release/JView \
    target/x86_64-apple-darwin/release/JView
lipo -info "$APP/Contents/MacOS/JView"

sed "s/@VERSION@/$VERSION/g" macos/Info.plist > "$APP/Contents/Info.plist"
cp macos/assets/JView.icns "$APP/Contents/Resources/JView.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"

echo "==> Подпись"
if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
else
    # ad-hoc: без неё приложение не запустится на Apple Silicon
    codesign --force --sign - "$APP"
fi
codesign --verify --verbose "$APP"

ZIP="$OUT/JView-v$VERSION-macos.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "==> $ZIP"

if [ -z "${NO_DMG:-}" ]; then
    DMG="$OUT/JView-v$VERSION-macos.dmg"
    STAGE="$OUT/dmg"
    rm -rf "$STAGE" "$DMG"
    mkdir -p "$STAGE"
    cp -R "$APP" "$STAGE/"
    ln -s /Applications "$STAGE/Applications"
    hdiutil create -volname "JView $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
    rm -rf "$STAGE"
    echo "==> $DMG"
fi

echo "Готово: $APP"
