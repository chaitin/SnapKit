#!/bin/sh
# 仅打包 SDK 消费者，不依赖 standalone。原生构建使用 VS 开发者环境下的 Git Bash。
set -eu
cd "$(dirname "$0")/.."
out="$PWD/target/desktop"
mkdir -p "$out"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
case "$(uname -s)" in
  MINGW*|MSYS*)
    target=x86_64-pc-windows-msvc
    res=$(cygpath -w "$out/test.res")
    (cd examples/desktop && rc.exe -nologo -fo "$res" test.rc)
    MSYS2_ARG_CONV_EXCL='link-arg=' cargo rustc --locked --release --target "$target" --example desktop -- -C link-arg=/MANIFEST:NO -C "link-arg=$res" ;;
  *)
    target=x86_64-pc-windows-gnullvm
    cc=$(command -v x86_64-w64-mingw32-clang)
    (cd examples/desktop && x86_64-w64-mingw32-windres --codepage=65001 --language=0x804 -i test.rc -O coff -o "$out/test.o")
    # 优先使用静态异常处理库，避免额外的 libunwind.dll。
    lib=$("$cc" -print-file-name=libunwind.a)
    test -f "$lib"
    mkdir -p "$out/static"
    cp "$lib" "$out/static/"
    cargo rustc --locked --release --target "$target" --example desktop -- -C linker=x86_64-w64-mingw32-clang -C strip=symbols -C target-feature=+crt-static -C link-arg=-static -L "native=$out/static" -C "link-arg=$out/test.o" ;;
esac
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
dest="$out/SnapKit-$version-Windows-x64-Test.exe"
cp "$CARGO_TARGET_DIR/$target/release/examples/desktop.exe" "$dest"
printf '已构建 %s\n' "$dest"
