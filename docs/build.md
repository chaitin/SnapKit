# 构建与验收

在仓库根目录运行。使用支持 Rust 2024 的稳定工具链并保留 Cargo.lock；macOS 需要 Xcode 命令行工具，Linux 需要 pkg-config、libclang、XCB、GBM、Wayland 和 PipeWire 开发库。构建 JS 包还需 Node.js 18+ 和 npm。不要从仓库之外复制历史二进制作为新版本。

## GitHub Actions 与 Releases

[发布工作流](../.github/workflows/release.yml) 在 main 推送或拉取请求时执行基础检查及跨平台录屏预览测试。使用 `gh workflow run release.yml --ref main -R chaitin/SnapKit` 可手动构建全部平台并生成名为 `snapkit-release` 的工作流产物，不创建公开版本。只有推送与 Cargo 和 npm 包版本一致的 `v主版本.次版本.修订号` 标签才会发布。

正式发布前先确认对应修订已通过检查和实机验收。以 0.5.0 为例，维护者可在对应提交上运行 `git tag v0.5.0`，再单独执行 `git push origin refs/tags/v0.5.0`。不要移动已发布的标签。

macOS 通用模块、Windows x64 模块、Debian 12 x64 和 arm64 模块分别在对应环境构建。聚合任务核对每个模块的版本、接口、源码指纹和文件摘要，打包成一个 npm 压缩包。全部成功后，独立的发布任务才会写入 GitHub Releases。它不会向 npm 或 crates.io 发布，也不会为 Windows 测试程序签名。

正式发布后在空目录运行 `gh release download v0.5.0 -R chaitin/SnapKit`，使用 `sha256sum --check SHA256SUMS`（macOS：`shasum -a 256 -c SHA256SUMS`）核对文件。校验和不能代替平台签名和真机验收。

## Rust SDK

~~~sh
cargo test --locked --all-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo package --locked -p snapkit
~~~

产物在 target/package。未提交的开发快照可显式加 --allow-dirty；正式交付应从干净、可追溯的修订构建。解压后按[接入指南](library-integration.md)接入。本地交互示例 cargo run --locked --example library 会读取桌面，需主动确认使用。

## Node-API 模块

每个目标在自己的原生环境运行以下命令。macOS 同时需要 aarch64-apple-darwin 与 x86_64-apple-darwin 两个 Rust 目标。Windows 使用 x64 MSVC 开发环境和 Git Bash；Linux 使用目标架构的 glibc 环境。

~~~sh
sh scripts/build-node.sh
node --test packages/snapkit/actions.test.cjs
~~~

构建脚本加载本机模块验证接口和版本，不触发截图。每个目标输出一对文件：snapkit-平台.node 和 .node.json 构建记录。默认目录 packages/snapkit/native；设置 SNAPKIT_NATIVE_DIR 可以隔离输出，后续 --stage 使用同一变量。不要覆盖正在运行的应用加载的文件。

**单平台试用**：明确选择 darwin-universal、win32-x64、linux-x64 或 linux-arm64。以下命令以 macOS 为例；将生成的 tgz 放入对应平台目录，避免同名覆盖。

~~~sh
stage=$(node packages/snapkit/check-build.cjs --stage darwin-universal) && (cd "$stage" && npm pack)
~~~

**全平台包**：在同一份源码下汇集四对产物，再执行以下命令。禁止混入旧模块。若直接在 packages/snapkit 执行 npm pack，默认预检也要求完整平台集。

~~~sh
stage=$(node packages/snapkit/check-build.cjs --stage) && (cd "$stage" && npm pack)
~~~

构建记录校验源文件指纹、接口版本、包版本和文件 SHA-256，不替代签名。不要手工修改记录。接入方仍需做模块解包、宿主签名和目标机验收。参见 [Electron 打包要求](../packages/snapkit/README.md)。

## Windows 单文件交互示例

[示例代码](../examples/desktop/main.rs) 直接使用 SDK，双击后框选，确认复制到剪贴板，取消退出。不需要 Agent，也不是 Electron 原生模块。使用 [构建脚本](../scripts/build-windows-test.sh) 嵌入逐屏 DPI 清单和图标，直接 cargo run 不等价。

~~~sh
sh scripts/build-windows-test.sh
~~~

Windows：从 Visual Studio x64 开发环境启动 Git Bash，要求 rc.exe 和 x86_64-pc-windows-msvc。macOS / Linux 交叉编译：使用 x86_64-pc-windows-gnullvm 目标，将 LLVM-MinGW 的 bin 加入 PATH，需 clang、windres、dlltool 和静态 libunwind.a。产物位于 target/desktop；默认无正式签名。

## 验收清单

macOS 全局快捷键、前后台分段计时和焦点回归见[截图响应与焦点验证](macos-response.md)。

- 在实际宿主安装新包，覆盖冷启动、预热并发、无权限、取消后再次截图和文件重名。检查预热期间主线程还能处理其他任务。
- 在多屏不同缩放下分别启动，跨屏移动鼠标，验证吸附、手动拖选、文字预编辑、标注和导出；测试期间只使用合成内容。仅在专用测试桌面运行会取屏的 tests/windows_dpi.rs。
- macOS 测试宿主签名、另存、钉图和退出；Wayland 测试拒绝、关闭系统选择器及宿主取消。无桌面 CI 和模拟测试不能替代这些步骤。
- 宿主联调时使用隔离安装目录。更新原生模块前退出正在加载它的宿主进程，再安装新包。
## 录屏验收

当前源码使用 OpenH264（随 Rust 依赖从源码构建，需 C++ 编译器）和 MP4 封装库，无音轨，不需要宿主安装编码程序。发布前复核 OpenH264 与 H.264 分发许可、二进制大小及各架构构建。不要把开发版接口和旧版 npm 包混用。

### 独立预览与导出（不采集桌面）

工作流的 `recording-preview` 在 Windows x64、macOS ARM64 / Intel、Linux x64 / ARM64 独立运行。先跑 Node 文件与会话测试，再用标准 Electron 43.2.0 打开隔离的隐藏预览窗口；这些检查不需要构建原生录屏引擎。任一平台不通过，标签和手动构建都不会进入原生制品打包。

macOS Intel 预览任务使用 [ffmpeg-static b6.1.1](https://github.com/eugeneware/ffmpeg-static/releases/tag/b6.1.1) 的两个 x64 压缩包，避免在运行器上从源码编译 Homebrew 依赖。工作流在解压前核对各自的 SHA-256，解压后检查架构和 libx264。升级工具时须同时核对下载地址与上游发布的摘要。工具仅位于测试任务临时目录，不随 SDK 分发。

本地复现需可执行的 Electron、带 libx264 的 ffmpeg 和 ffprobe。Linux 使用允许 Electron 正常启用沙箱的非 root 环境，并安装 Xvfb 和 xauth。Ubuntu 24.04 的 CI 运行器若启用了 AppArmor 用户命名空间限制，工作流会仅为测试用 Electron 的确切路径临时加载 [Chromium 推荐的路径规则](https://chromium.googlesource.com/chromium/src/+/main/docs/security/apparmor-userns-restrictions.md)，步骤退出时卸载。不要为运行测试关闭沙箱或放宽全局限制。

~~~sh
node --test packages/snapkit/actions.test.cjs
# macOS / Windows
electron scripts/test-recording-preview.cjs
# Linux 虚拟桌面
xvfb-run -a electron scripts/test-recording-preview.cjs
~~~

脚本模拟保存位置，实际调用预览、转码、写盘和解码。1080p 动画与单帧持续 5 秒的静态样本都必须导出 H.264 MP4、VP8 WebM 和 VP9 WebM；核验原片一致性、编码、容器、无音轨、尺寸、帧数和总时长。还检查中文路径、拖动定位、取消、重名保护、选择器联动、只保存关闭与交还宿主的区别。FFmpeg 只用于生成和验收合成片段，不打进 SDK。

### 原生录制与桌面验收

独立预览测试不覆盖实际系统文件对话框、桌面权限、采集、浮条排除及打包签名。发布前仍须分别完成以下验证。

1. 在 macOS 12.3+ 签名宿主、Windows 10 2004+ 的 PerMonitorV2 宿主、Linux X11 和 Wayland 分开跑 Rust 示例及 Electron 主进程示例。每种环境先截图，再录制，再截图。录制中尝试第二次请求应立即得到 BUSY，旧截图取消不能停止录屏。
2. 单屏整录覆盖四角标记、屏内操作和停止按钮，双屏区域录制覆盖混合缩放、负坐标、奇数宽高和跨窗口移动。控制条不得入片，静止尾段保留时长。逐项检查光标、取消、拒绝权限、显示器断开、锁屏、磁盘满、保存冲突、账号切换及退出。用 ffprobe 验证只有 H.264 视频轨，再解码检查画面。
3. macOS 验证 ScreenCaptureKit 排除控制面板与边框，切换全屏空间后能通过浮窗和菜单栏保存；Windows 核对 DXGI 与窗口排除能力、控制按钮命中和光标；Linux 在 X11 与 Wayland 分别检查桌面状态项能否直接激活。整屏时系统状态项本身可能被桌面合成器录入，需要在目标桌面核验。Wayland 还需 ScreenCast Portal、PipeWire 和支持请求的光标模式；改变光标模式须重新选屏，拒绝后不回退到 X11。
4. 测试与生产依赖分开。Linux 容器需 Xvfb、xauth、xdotool、X11 字体、Mesa、FFmpeg、dbus-run-session 以及系统 Python 3 的 dbus、gi 和 GLib 绑定（Debian：dbus-daemon、python3-dbus、python3-gi、gir1.2-glib-2.0）。脚本在私有 D-Bus 与临时虚拟屏幕验证：无监测拒录、锁屏和监测丢失、区域录制、倒计时取消、手动结束、放弃与快速双击、高选区、时长上限、冲突不覆盖和视频解码。不要在真实总线上模拟锁屏。
5. 真机补验：Windows 拖动控制条到负坐标、屏幕边缘和任务栏后，两个按钮仍完整可见；边框不拦截鼠标且不进入录像。X11 测试 SHAPE 1.1 透明输入区域、左右侧控制条和无空间时两个独立状态项。Wayland 核对状态区的范围示意、坐标与相对授权来源一致，不要求合成器支持全局绝对定位。三端都要验证录屏启动超时，以及取消时初次取帧结束之前不能发起新请求。

~~~sh
cargo build --locked --example library
sh scripts/test-recording-x11.sh target/debug/examples/library
~~~

macOS 可在不读屏的情况下检查浮窗归位、按钮命中、系统停止回调与状态项移除。此测试只操作自己的 AppKit 面板，不替代授权录制与成片回放验证。

~~~sh
mkdir -p target
clang -fobjc-arc -fblocks scripts/test-macos-record.m -o target/test-macos-record -framework AppKit -framework CoreMedia -framework CoreVideo -framework ScreenCaptureKit -framework QuartzCore
target/test-macos-record
~~~
