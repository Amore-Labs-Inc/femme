#!/usr/bin/env bash
# Runs inside the Android emulator job (.github/workflows/mobile.yml): installs the release APK,
# launches it unpaired and screenshots its start screen into ./screens. The app never pairs here:
# this repo is public, so CI talks to no real FEMME server and its screens and logs hold no real
# data. One script because android-emulator-runner runs each line of its `script:` input as its
# own shell.
set -euxo pipefail
pkg=org.exposureai.femme_mobile
adb install -r app-release.apk
mkdir -p screens
adb shell monkey -p "$pkg" -c android.intent.category.LAUNCHER 1 && sleep 20
adb exec-out screencap -p > screens/01-start.png
adb logcat -d | grep -iE 'flutter|AndroidRuntime' | tail -80 > screens/logcat.txt || true
