#!/bin/sh
# 在启动 Cargo 之前设置目标，让 rustc、cc 和 OpenH264 的 C++ 编译器继承相同的值。
# 两个切片原有的下限不同，不能用一次 cargo build --target ... --target ... 共用环境。
set -eu
cd "$(dirname "$0")/.."
if [ "$1" = --universal ]; then
    shift
    while read -r target minimum; do
        MACOSX_DEPLOYMENT_TARGET="$minimum" cargo "$@" --target "$target" </dev/null
    done < macos/deployment-targets
else
    host=$(rustc -vV | awk '/^host:/ {print $2}')
    minimum=$(awk -v host="$host" '$1 == host {print $2}' macos/deployment-targets)
    [ -n "$minimum" ] || { echo "未知的 macOS 目标：$host" >&2; exit 1; }
    MACOSX_DEPLOYMENT_TARGET="$minimum" cargo "$@"
fi
