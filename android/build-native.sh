#!/usr/bin/env sh
# Собирает ядро JView (libjview_jni.so) для Android (Linux / macOS).
set -e
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
[ -d "$SDK" ] || SDK="$HOME/Library/Android/sdk"
if [ -z "$ANDROID_NDK_HOME" ]; then
  ANDROID_NDK_HOME="$(ls -d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -1)"
  [ -n "$ANDROID_NDK_HOME" ] || { echo "Не найден NDK в $SDK/ndk (Android Studio → SDK Manager → SDK Tools → NDK)"; exit 1; }
  export ANDROID_NDK_HOME
fi
echo "NDK: $ANDROID_NDK_HOME"
command -v cargo-ndk >/dev/null || cargo install cargo-ndk
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd "$(dirname "$0")/.."
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o android/app/src/main/jniLibs build --release -p jview-android
echo "Готово: android/app/src/main/jniLibs/*/libjview_jni.so"
