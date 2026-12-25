# 测试阶段和构建层分离，在有桌面后端的新版系统复测旧基线包。
FROM node:22-bookworm-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e
RUN apt-get update && apt-get install -y --no-install-recommends \
    xvfb xauth xdotool xclip dbus-daemon python3-dbus python3-gi weston fonts-dejavu-core \
    mesa-vulkan-drivers libgl1-mesa-dri libegl1 libgbm1 libpipewire-0.3-0 libxkbcommon-x11-0 \
    libx11-xcb1 libxrandr2 libxi6 libxcursor1 libxinerama1 libxcb-randr0 libxcb-shm0 \
    libxcb-xfixes0 libxcb-shape0 && rm -rf /var/lib/apt/lists/*
ENV LANG=C.UTF-8
WORKDIR /test
