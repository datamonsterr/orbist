#!/bin/bash
# Build the app's tsnet wrapper for 16 KB pages, with log uploads compiled out.
# Gradle supplies the SDK and jniLibs paths. Preserve the internal JNI library name.
set -euo pipefail

NDK_VERSION="28.2.13676358"
MIN_API=29
ABIS=(arm64-v8a armeabi-v7a x86_64)
LIBRARY="libinfinitary_tailscale.so"

PRINT_KEY=false
OUT_DIR=""
SDK_DIR="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out) OUT_DIR="$2"; shift 2 ;;
    --sdk) SDK_DIR="$2"; shift 2 ;;
    --print-cache-key) PRINT_KEY=true; shift ;;
    --print-ndk-version) echo "$NDK_VERSION"; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [[ -z "$OUT_DIR" && "$PRINT_KEY" == false ]]; then
  echo "Usage: $0 --out <jniLibs folder> [--sdk <Android SDK>]" >&2
  exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODULE="$ROOT/android/tailscale"

source_hash() {
  (
    printf '%s\n' "$GO_VERSION" "$NDK_VERSION" "${ABIS[@]}"
    cd "$MODULE"
    find . -path ./build -prune -o -type f -print | LC_ALL=C sort | while read -r file; do
      printf '%s\n' "$file"
      shasum -a 256 "$file" | cut -d' ' -f1
    done
    shasum -a 256 "$ROOT/scripts/build-android-tailscale.sh" | cut -d' ' -f1
  ) | shasum -a 256 | cut -d' ' -f1
}

if ! command -v go >/dev/null 2>&1; then
  echo "Go is required to build the Android app's Tailscale library." >&2
  exit 1
fi
# Hash the selected module toolchain too. The script pins NDK, API and ABI flags.
GO_VERSION="$(cd "$MODULE" && go version)"
HASH="$(source_hash)"
if [[ "$PRINT_KEY" == true ]]; then
  echo "$HASH"
  exit 0
fi
mkdir -p "$OUT_DIR"
OUT_ABS="$(cd "$OUT_DIR" && pwd)"
if [[ -f "$OUT_ABS/.source-hash" && "$(cat "$OUT_ABS/.source-hash")" == "$HASH" ]]; then
  all=1
  for abi in "${ABIS[@]}"; do [[ -f "$OUT_ABS/$abi/$LIBRARY" ]] || all=0; done
  if [[ "$all" == 1 ]]; then
    echo "Tailscale library is up to date in $OUT_ABS"
    exit 0
  fi
fi

# Ignore the hosted runner default if it differs from the pinned NDK.
ndk_revision() { sed -nE 's/^Pkg\.Revision *= *([0-9.]+).*/\1/p' "$1/source.properties" 2>/dev/null; }
NDK="$SDK_DIR/ndk/$NDK_VERSION"
if [[ -n "${ANDROID_NDK_HOME:-}" && "$(ndk_revision "$ANDROID_NDK_HOME")" == "$NDK_VERSION" ]]; then
  NDK="$ANDROID_NDK_HOME"
fi
if [[ "$(ndk_revision "$NDK")" != "$NDK_VERSION" ]]; then
  echo "NDK $NDK_VERSION is required: sdkmanager \"ndk;$NDK_VERSION\"." >&2
  exit 1
fi
case "$(uname -s)" in
  Darwin) HOST=darwin-x86_64 ;;
  Linux) HOST=linux-x86_64 ;;
  *) echo "Unsupported build host: $(uname -s)" >&2; exit 1 ;;
esac
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/$HOST/bin"

rm -f "$OUT_ABS/.source-hash"
cd "$MODULE"
for abi in "${ABIS[@]}"; do
  case "$abi" in
    arm64-v8a) GOARCH=arm64; GOARM=""; CC="$TOOLCHAIN/aarch64-linux-android$MIN_API-clang" ;;
    armeabi-v7a) GOARCH=arm; GOARM=7; CC="$TOOLCHAIN/armv7a-linux-androideabi$MIN_API-clang" ;;
    x86_64) GOARCH=amd64; GOARM=""; CC="$TOOLCHAIN/x86_64-linux-android$MIN_API-clang" ;;
  esac
  mkdir -p "$OUT_ABS/$abi"
  GOOS=android GOARCH="$GOARCH" GOARM="$GOARM" CGO_ENABLED=1 CC="$CC" \
    CGO_LDFLAGS="-Wl,-z,max-page-size=16384 -Wl,-z,common-page-size=16384 -Wl,-soname,$LIBRARY" \
    go build -buildmode=c-shared -trimpath -buildvcs=false -tags ts_omit_logtail -ldflags "-s -w -buildid=" \
    -o "$OUT_ABS/$abi/$LIBRARY" .
  # c-shared also writes a C header the app never reads.
  rm -f "$OUT_ABS/$abi/${LIBRARY%.so}.h"
  echo "Built $OUT_ABS/$abi/$LIBRARY"
done
echo "$HASH" > "$OUT_ABS/.source-hash"
