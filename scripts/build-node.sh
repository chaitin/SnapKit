#!/bin/sh
# 在本机目标平台构建 Node-API 模块；不要把 Linux glibc 包发布为 musl 包。
set -eu
cd "$(dirname "$0")/.."
out="${SNAPKIT_NATIVE_DIR:-packages/snapkit/native}"
mkdir -p "$out"
SNAPKIT_BUILD_ID=$(node packages/snapkit/check-build.cjs --fingerprint)
export SNAPKIT_BUILD_ID
root="${CARGO_TARGET_DIR:-target}"
case "$(uname -s)" in
  Darwin)
    platform=darwin-universal
    sh scripts/cargo-macos.sh --universal build --locked --release -p snapkit-napi
    lipo -create "$root/aarch64-apple-darwin/release/libsnapkit_napi.dylib" "$root/x86_64-apple-darwin/release/libsnapkit_napi.dylib" -output "$out/snapkit-darwin-universal.node"
    archs=$(lipo -archs "$out/snapkit-darwin-universal.node")
    case "$archs" in 'arm64 x86_64'|'x86_64 arm64') ;; *) echo "通用模块架构错误：$archs" >&2; exit 1;; esac
    codesign --force --sign - "$out/snapkit-darwin-universal.node"
    python3 scripts/check-macos-compat.py "$out/snapkit-darwin-universal.node" ;;
  Linux)
    case "$(uname -m)" in x86_64) arch=x64;; aarch64) arch=arm64;; *) exit 2;; esac
    platform="linux-$arch"
    # 版本由最终链接的 sysroot 决定，不能通过修改 ELF 字符串或替换 hypot 降低。
    if [ "$(getconf GNU_LIBC_VERSION)" != 'glibc 2.28' ]; then
      echo '请在 scripts/linux-glibc.Dockerfile 的 EL8 构建层编译 Linux 发布模块，见 docs/build.md' >&2
      exit 1
    fi
    cargo build --locked --release -p snapkit-napi
    cp "$root/release/libsnapkit_napi.so" "$out/snapkit-linux-$arch.node"
    python3 scripts/check-linux-abi.py "$arch" "$out/snapkit-linux-$arch.node" ;;
  MINGW*|MSYS*)
    platform=win32-x64
    cargo build --locked --release -p snapkit-napi --target x86_64-pc-windows-msvc
    cp "$root/x86_64-pc-windows-msvc/release/snapkit_napi.dll" "$out/snapkit-win32-x64.node" ;;
  *) echo '暂不支持此平台' >&2; exit 2;;
esac
node packages/snapkit/check-build.cjs --record "$platform"
