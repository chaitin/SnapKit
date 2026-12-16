#!/bin/sh
set -eu
# 参数：编译输出目录、Debian 架构、包输出目录。
case "$2" in amd64|arm64) ;; *) exit 2;; esac
staging=$(mktemp -d)
trap 'rm -r "$staging"' EXIT
chmod 0755 "$staging"
mkdir -p "$staging/DEBIAN" "$staging/usr/bin" "$staging/usr/share/applications"
install -m755 "$1/snapkit" "$1/snapkit-agent" "$staging/usr/bin/"
cat >"$staging/DEBIAN/control" <<EOF
Package: snapkit
Version: 0.3.2
Architecture: $2
Maintainer: SnapKit <snapkit@localhost>
Depends: libc6 (>= 2.36), libegl1, libgbm1, libpipewire-0.3-0, libxcb1, libxcb-randr0, libxkbcommon0, libwayland-client0, libxkbcommon-x11-0, libxrandr2, libxi6, libxcursor1, libxinerama1, libx11-xcb1
Recommends: xdg-desktop-portal, libvulkan1, fonts-noto-cjk
Description: SnapKit 本地交互式截图工具与命令行客户端
EOF
cat >"$staging/usr/share/applications/com.chaitin.snapkit.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=SnapKit
Exec=/usr/bin/snapkit capture --clipboard
Icon=applets-screenshooter
Terminal=false
Categories=Graphics;Utility;
EOF
dpkg-deb --root-owner-group --build "$staging" "$3/snapkit_0.3.2_$2.deb"
dpkg-deb --contents "$3/snapkit_0.3.2_$2.deb"
