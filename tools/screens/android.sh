#!/usr/bin/env bash
# Снимает скриншоты JView в эмуляторе Android (запускается в GitHub Actions).
#   tools/screens/android.sh app-debug.apk sample.json out-dir
set -euo pipefail
APK="$1"; JSON="$2"; OUT="$3"
PKG=com.jview.app
mkdir -p "$OUT"
adb wait-for-device
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
# не показывать системные окна «приложение не отвечает» (эмулятор в CI медленный)
adb shell settings put global hide_error_dialogs 1 || true
adb shell settings put secure anr_show_background 0 || true
# дать системе «успокоиться» после загрузки
sleep 30
adb install -r "$APK"

# файл — в личную папку приложения (debug-сборка разрешает run-as)
adb push "$JSON" /data/local/tmp/sample.json
adb shell "run-as $PKG mkdir -p files"
adb shell "cat /data/local/tmp/sample.json | run-as $PKG sh -c 'cat > files/sample.json'"
FILE=/data/data/$PKG/files/sample.json

# демо-режим строки состояния: всегда 12:00, полный заряд — чтобы картинки не менялись зря
adb shell settings put global sysui_demo_allowed 1
adb shell am broadcast -a com.android.systemui.demo -e command enter
adb shell am broadcast -a com.android.systemui.demo -e command clock -e hhmm 1200
adb shell am broadcast -a com.android.systemui.demo -e command battery -e level 100 -e plugged false
adb shell am broadcast -a com.android.systemui.demo -e command network -e wifi show -e level 4
adb shell am broadcast -a com.android.systemui.demo -e command notifications -e visible false

shot() {
  sleep "$2"
  adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS > /dev/null || true
  sleep 1
  adb exec-out screencap -p > "$OUT/$1"
  echo "снято: $1"
}
start() { adb shell am force-stop $PKG; adb shell am start -W -n $PKG/.MainActivity --es open_file $FILE "$@" > /dev/null; }

start --es search Odesa --ei scope 2
shot android-search.png 8

start --es search Odesa --ei scope 2 --ez show_value true
shot android-value.png 8

adb shell cmd uimode night yes
start --es search Odesa --ei scope 2
shot android-dark.png 8
adb shell cmd uimode night no

# ---- Проверки поведения (не скриншоты для README) ----
CHECK_FAIL=0
expect_text() {  # expect_text "описание" "строка, которая должна быть на экране"
  sleep 6
  adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS > /dev/null || true
  adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1 || true
  if adb shell cat /sdcard/ui.xml | grep -q "$2"; then
    echo "ПРОВЕРКА OK: $1"
  else
    echo "ПРОВЕРКА НЕ ПРОЙДЕНА: $1 (на экране нет «$2»)"
    adb exec-out screencap -p > "$OUT/../check-failed-$(echo "$1" | tr -c 'a-zA-Z0-9' '_').png" || true
    CHECK_FAIL=1
  fi
}

# «Поделиться» текстом (JSON прислали сообщением)
adb shell am force-stop $PKG
adb shell "am start -a android.intent.action.SEND -t text/plain -n $PKG/.MainActivity --es android.intent.extra.TEXT '{\"shared_key\":[1,2,3]}'" > /dev/null
expect_text "Поделиться текстом" "shared_key"

# «Поделиться» файлом через content:// (поток из чужого приложения)
adb shell am force-stop $PKG
adb shell "am start -a android.intent.action.SEND -t application/json -n $PKG/.MainActivity --eu android.intent.extra.STREAM file://$FILE" > /dev/null
expect_text "Поделиться файлом" "users"

exit $CHECK_FAIL
