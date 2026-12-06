#!/usr/bin/env bash
# Build libmcrs_native for the host and place it where the Gradle build packs it into the jar:
#   natives/<os>-<arch>/<libname>   (os: linux|windows|macos, arch: x86_64|aarch64)
# Cross builds: pass a Rust target triple, e.g. ./build-natives.sh aarch64-unknown-linux-gnu
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
target="${1:-}"
args=(build --release -p mc-jni)
if [[ -n "$target" ]]; then args+=(--target "$target"); fi
(cd "$root" && cargo "${args[@]}")
tdir="${CARGO_TARGET_DIR:-$root/target}"
triple="${target:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$triple" in
  x86_64-*linux*) plat=linux-x86_64; lib=libmcrs_native.so ;;
  aarch64-*linux*) plat=linux-aarch64; lib=libmcrs_native.so ;;
  x86_64-pc-windows*) plat=windows-x86_64; lib=mcrs_native.dll ;;
  aarch64-pc-windows*) plat=windows-aarch64; lib=mcrs_native.dll ;;
  x86_64-apple-darwin) plat=macos-x86_64; lib=libmcrs_native.dylib ;;
  aarch64-apple-darwin) plat=macos-aarch64; lib=libmcrs_native.dylib ;;
  *) echo "unsupported target $triple" >&2; exit 1 ;;
esac
src="$tdir/${target:+$target/}release/$lib"
mkdir -p "$here/natives/$plat"
cp "$src" "$here/natives/$plat/$lib"
# drop debug info (the workspace release profile keeps line tables); exported JNI symbols stay
if [[ -z "$target" ]] && command -v strip >/dev/null && [[ "$plat" == linux-* ]]; then strip --strip-debug "$here/natives/$plat/$lib"; fi
echo "packed $src -> natives/$plat/$lib ($(du -h "$here/natives/$plat/$lib" | cut -f1))"
