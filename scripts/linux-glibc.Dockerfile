# 仅复制官方工具链。glibc、libstdc++、启动文件及最终链接全部来自 EL8。
FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS rust
# EL8 的 SPA 0.3.6 缺少 libspa-sys 生成绑定需要的类型表。只取头文件，不带入新系统的 .so。
FROM rust AS headers
RUN apt-get update && apt-get download libspa-0.2-dev libpipewire-0.3-dev && \
    for package in ./*.deb; do dpkg-deb -x "$package" /headers; done
FROM node:22-bookworm-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS node
FROM almalinux:8@sha256:768bedc30fe0a536adb0a65d2eddb7caad364e514fbddd0ae9e026975f590342 AS runtime
RUN dnf -y --setopt=install_weak_deps=False install \
    libstdc++ libxcb libX11-xcb libXcursor libXi libXinerama libXrandr libxkbcommon-x11 \
    libwayland-client mesa-libEGL mesa-libgbm pipewire-libs && dnf clean all
COPY --from=node /usr/local/bin/node /usr/local/bin/node
RUN test "$(getconf GNU_LIBC_VERSION)" = 'glibc 2.28' && node --version
WORKDIR /sdk

FROM runtime AS build
RUN dnf -y --enablerepo=powertools --setopt=install_weak_deps=False install \
    python3 gcc-c++ clang clang-libs make pkgconf-pkg-config binutils pipewire-devel mesa-libgbm-devel \
    mesa-libEGL-devel wayland-devel libxcb-devel libX11-devel libXcursor-devel libXi-devel \
    libXinerama-devel libXrandr-devel libxkbcommon-devel libxkbcommon-x11-devel && dnf clean all
COPY --from=headers /headers/usr/include/spa-0.2/ /usr/include/spa-0.2/
COPY --from=headers /headers/usr/include/pipewire-0.3/ /usr/include/pipewire-0.3/
COPY --from=rust /usr/local/rustup/toolchains/ /opt/toolchains/
RUN ln -s /opt/toolchains/* /opt/rust
ENV PATH=/opt/rust/bin:$PATH CARGO_HOME=/usr/local/cargo
RUN rustc -Vv && cargo -V && pkg-config --modversion libpipewire-0.3
