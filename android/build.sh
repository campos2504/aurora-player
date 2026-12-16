#!/usr/bin/env bash
# Spike: compila o Aurora para Android (arm64) e gera o APK.
#   android/build.sh [--release] [--install]
# Requer: Android SDK (ANDROID_HOME), NDK (ANDROID_NDK_HOME), cargo-ndk, alvo
# aarch64-linux-android e um JDK 17+ (JAVA_HOME; o JBR do Android Studio serve).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROFILE=debug
INSTALL=false
for arg in "$@"; do
    case "$arg" in
        --release) PROFILE=release ;;
        --install) INSTALL=true ;;
        *) echo "opção desconhecida: $arg" >&2; exit 1 ;;
    esac
done

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    ANDROID_NDK_HOME="$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)"
    export ANDROID_NDK_HOME
fi
if [[ -z "${JAVA_HOME:-}" && -d "/Applications/Android Studio.app/Contents/jbr/Contents/Home" ]]; then
    export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
fi

# Um único target dir para desktop e Android (evita dois `target/` de vários GB).
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/../target}"

cd "$HERE"
cargo_flags=()
[[ "$PROFILE" == release ]] && cargo_flags+=(--release)
cargo ndk -t arm64-v8a --platform 31 -o gradle/app/src/main/jniLibs build "${cargo_flags[@]}"
# O gpui-mobile também é cdylib; só a nossa lib entra no APK.
rm -f gradle/app/src/main/jniLibs/arm64-v8a/libgpui_mobile.so

# Fontes Java do gpui-mobile (GpuiActivity e pacotes) vêm do checkout que o cargo usou.
GPUI_MOBILE_SRC="$(cargo metadata --format-version 1 --filter-platform aarch64-linux-android \
    | python3 -c 'import json,sys,os; m=json.load(sys.stdin); print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"]=="gpui-mobile"))')/src"

cd gradle
echo "sdk.dir=$ANDROID_HOME" > local.properties
task=assembleDebug
[[ "$PROFILE" == release ]] && task=assembleRelease
# O empacotamento incremental do AGP reaproveita o zip antigo e deixa lixo (APK de centenas de MB).
rm -rf "app/build/outputs/apk/$PROFILE"
./gradlew "$task" -PgpuiMobileSrc="$GPUI_MOBILE_SRC" -q
APK="app/build/outputs/apk/$PROFILE/app-$PROFILE.apk"
echo "APK: $HERE/gradle/$APK ($(du -h "$APK" | cut -f1))"

if $INSTALL; then
    adb install -r "$APK"
    adb shell am start -n dev.aurora.player/dev.gpui.mobile.GpuiActivity
fi
