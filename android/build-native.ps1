# Собирает ядро JView (libjview_jni.so) для Android и кладёт его в app/src/main/jniLibs.
# Запуск: двойной клик по build-native.cmd или в терминале: android\build-native.cmd
$ErrorActionPreference = "Stop"

# Где Android SDK (Android Studio ставит его сюда по умолчанию)
$sdk = $env:ANDROID_HOME
if (-not $sdk) { $sdk = $env:ANDROID_SDK_ROOT }
if (-not $sdk) { $sdk = Join-Path $env:LOCALAPPDATA "Android\Sdk" }

# Самый новый установленный NDK
if (-not $env:ANDROID_NDK_HOME) {
    $ndk = Get-ChildItem (Join-Path $sdk "ndk") -Directory -ErrorAction SilentlyContinue |
        Sort-Object { try { [version]$_.Name } catch { [version]"0.0" } } -Descending |
        Select-Object -First 1
    if (-not $ndk) {
        Write-Host "Не найден Android NDK в $sdk\ndk" -ForegroundColor Red
        Write-Host "Android Studio -> Settings -> Languages & Frameworks -> Android SDK -> SDK Tools -> отметить 'NDK (Side by side)' -> OK"
        exit 1
    }
    $env:ANDROID_NDK_HOME = $ndk.FullName
}
Write-Host "NDK: $env:ANDROID_NDK_HOME"

# cargo-ndk и цели Rust (ставятся один раз)
if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) {
    Write-Host "Устанавливаю cargo-ndk..."
    cargo install cargo-ndk
}
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android

Set-Location (Join-Path $PSScriptRoot "..")
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o android/app/src/main/jniLibs build --release -p jview-android
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host ""
Write-Host "Готово: android\app\src\main\jniLibs\*\libjview_jni.so" -ForegroundColor Green
