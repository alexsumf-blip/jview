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

# настройки приложения: язык (ru для README), тема — как в системе
set_prefs() {  # set_prefs ЯЗЫК ТЕМА
  adb shell am force-stop $PKG
  adb shell "run-as $PKG mkdir -p shared_prefs"
  adb shell "echo '<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\" ?><map><string name=\"lang\">$1</string><string name=\"theme\">$2</string></map>' | run-as $PKG sh -c 'cat > shared_prefs/jview.xml'"
}
set_prefs ru auto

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

# Переключение языка: украинский интерфейс
set_prefs uk auto
adb shell am start -W -n $PKG/.MainActivity --es open_file $FILE --es search Odesa --ei scope 2 > /dev/null
expect_text "Украинский интерфейс" "Знайдено"
set_prefs en dark
adb shell am start -W -n $PKG/.MainActivity --es open_file $FILE --es search Odesa --ei scope 2 > /dev/null
expect_text "Английский интерфейс, тёмная тема" "Found"
set_prefs ru auto

# Маленький файл (две строки в дереве) — строки должны быть ВИДНЫ, а не под заголовком
# (на Android 15 окно по умолчанию растягивается под верхнюю панель).
echo '{"items":[{"id":"a1","status":"fixed"},{"id":"b2","status":"cand"}]}' > /tmp/small.json
adb push /tmp/small.json /data/local/tmp/small.json > /dev/null
adb shell "cat /data/local/tmp/small.json | run-as $PKG sh -c 'cat > files/small.json'"
adb shell am force-stop $PKG
adb shell am start -W -a android.intent.action.VIEW -t application/json -n $PKG/.MainActivity -d file:///data/data/$PKG/files/small.json > /dev/null
sleep 6
adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1 || true
adb shell cat /sdcard/ui.xml > /tmp/ui.xml
if python3 - /tmp/ui.xml <<'PY'
import re, sys
xml = open(sys.argv[1], encoding="utf-8").read()
def bounds(attr_re):
    m = re.search(r'<node[^>]*' + attr_re + r'[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', xml)
    return tuple(map(int, m.groups())) if m else None
bar = bounds(r'resource-id="android:id/action_bar"')
row = bounds(r'text="items: \[2\]"')
print("панель:", bar, "строка items:", row)
ok = row is not None and (bar is None or row[1] >= bar[3])
sys.exit(0 if ok else 1)
PY
then
  echo "ПРОВЕРКА OK: маленький файл виден под заголовком"
else
  echo "ПРОВЕРКА НЕ ПРОЙДЕНА: строки маленького файла не видны (под заголовком?)"
  adb exec-out screencap -p > "$OUT/../check-failed-small-file.png" || true
  CHECK_FAIL=1
fi

# XML: корневой элемент раскрывается сам (комментарий перед ним не мешает)
printf '<?xml version="1.0"?>\n<!-- c -->\n<catalog version="2"><book id="b1"><title>Кобзар</title></book></catalog>\n' > /tmp/t.xml
adb push /tmp/t.xml /data/local/tmp/t.xml > /dev/null
adb shell "cat /data/local/tmp/t.xml | run-as $PKG sh -c 'cat > files/t.xml'"
set_prefs ru auto
adb shell am start -W -a android.intent.action.VIEW -t text/xml -n $PKG/.MainActivity -d file:///data/data/$PKG/files/t.xml > /dev/null
expect_text "XML: корень раскрыт" "@version"

exit $CHECK_FAIL
