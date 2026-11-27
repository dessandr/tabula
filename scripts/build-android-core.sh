#!/usr/bin/env bash
# 안드 앱용 Rust 코어(tabula-mobile) 빌드: <abi>/libtabula_mobile.so + Kotlin 바인딩.
#
#   scripts/build-android-core.sh [JNI_OUT KOTLIN_OUT]
#
# Gradle(:app의 buildRustCore* 태스크)이 출력 위치를 넘겨서 부름. 혼자 돌리면
# android/app/build/rust/{jniLibs,kotlin}에 만듦.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
# Gradle 데몬에서 불리면 로그인 셸 PATH가 없을 수 있음
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

ABIS=(arm64-v8a) # 에뮬레이터도 쓰려면 x86_64 추가 (rustup target add x86_64-linux-android)
MIN_SDK=30       # android/app/build.gradle.kts의 minSdk와 맞춤
JNI="${1:-$ROOT/android/app/build/rust/jniLibs}"
OUT_KT="${2:-$ROOT/android/app/build/rust/kotlin}"

cd "$ROOT"
targets=()
for a in "${ABIS[@]}"; do targets+=(-t "$a"); done
# 디버그 .so는 수백 MB라 항상 release로 빌드
cargo ndk "${targets[@]}" -P "$MIN_SDK" -o "$JNI" build -p tabula-mobile --release

# 바인딩은 .so에 들어 있는 메타데이터로 만듦 (ABI 아무거나)
rm -rf "$OUT_KT" && mkdir -p "$OUT_KT"
cargo run -q -p uniffi-bindgen -- generate --language kotlin --no-format \
  --out-dir "$OUT_KT" "$JNI/${ABIS[0]}/libtabula_mobile.so"
