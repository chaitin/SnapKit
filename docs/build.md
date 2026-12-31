# 构建与验收

在仓库根目录运行。使用支持 Rust 2024 的稳定工具链并保留 Cargo.lock；macOS 需要 Xcode 命令行工具，Linux 需要 pkg-config、libclang、XCB、GBM、Wayland 和 PipeWire 开发库。构建 JS 包还需 Node.js 18+ 和 npm。不要从仓库之外复制历史二进制作为新版本。

## GitHub Actions 与 Releases

[发布工作流](../.github/workflows/release.yml) 在 main 推送或拉取请求时执行基础检查及跨平台录屏预览测试。使用 `gh workflow run release.yml --ref main -R chaitin/SnapKit` 可手动构建全部平台并生成名为 `snapkit-release` 的工作流产物，不创建公开版本。只有推送与 Cargo 和 npm 包版本一致的 `v主版本.次版本.修订号` 标签才会发布。

正式发布前先确认对应修订已通过检查和实机验收。以 0.5.4 为例，维护者可在对应提交上运行 `git tag v0.5.4`，再单独执行 `git push origin refs/tags/v0.5.4`。不要移动已发布的标签。

macOS 通用模块、Windows x64 模块、Linux EL8 x64 和 ARM64 模块分别在对应环境构建。聚合任务核对版本、接口、源码指纹和文件摘要后生成一个 npm 包。直接检查包内的 PE 和 ELF；安装同一个 tgz 后检查 Mach-O 两个切片和三端加载。仅在检查通过且推送版本标签时发布到 GitHub Releases，不向 npm 或 crates.io 发布。

托管执行器不是最低版本的实机。仅在 main 手动触发且显式选中 desktop_lab 时，追加自托管隔离桌面验收（不自动截图）。需要预先提供标签 macos13-x64、macos13-arm64、win10-1809、win10-ltsc2019、win10-22h2、win11-x64。macOS 13.0.x 需预装原生 Node 22、npm 和 gh，使用 shell 获取当前提交的检查脚本与本次产物，避免 Node 24 的 13.5 下限。Windows 需有 Git Bash。脚本核对系统版本、硬件架构和 LTSC 标识，拒绝转译环境。没有对应机器不要勾选，未执行不能计为通过。Windows 还需干净快照和正式签名宿主的交互验收。

正式发布后在空目录运行 `gh release download v0.5.4 -R chaitin/SnapKit`，使用 `sha256sum --check SHA256SUMS`（macOS：`shasum -a 256 -c SHA256SUMS`）核对文件。校验和不能代替平台签名和真机验收。

## macOS 部署和双架构检查

发布脚本使用 `sh scripts/cargo-macos.sh` 代替直接调用 Cargo。按 `macos/deployment-targets` 保留原有切片下限（arm64 11.0、x86_64 10.12），分别在 Cargo 启动前设置 `MACOSX_DEPLOYMENT_TARGET`。部署目标不是全功能支持承诺：录屏和长截图仍需 12.3+，单帧接口需 14+，系统边框光标需 15+。不要从最终 minos 推断各个编译单元都保留了版本判断。

Rust 消费项目需在启动 Cargo 前设置本项目的部署目标，覆盖所有原生依赖。SnapKit 的 build.rs 会独立固定自身 Objective-C 单元；依赖的链接参数不向最终应用传递。若应用也需在 12.3 以下加载，请在最终链接时指定 `-Wl,-weak_framework,ScreenCaptureKit` 并检查成品。

Node 发布构建使用 macOS 15+ SDK、Python 3 和 Xcode 命令行工具。签名后、写入构建回执前自动检查两个架构的部署目标、框架弱链接以及具体函数内的版本判断、选择子和回退路径。解包后可独立复查：

~~~sh
python3 scripts/check-macos-compat.py package/native/snapkit-darwin-universal.node
~~~

在 13、14（含 14.5）和 15+ 的已授权测试桌面各验收一次，记录系统、架构、宿主、包摘要和退出状态。静置至少 5 秒，再正反向框选，松开后不要先移动鼠标。依次悬停、拖动四角和四边，检查水平、垂直及两种对角光标，添加标注。分三次测试点击确认、Enter 导出和 Esc 取消。另测录屏、长图视频流及单帧降级；13 不应启动单帧模式。若仍崩溃，保留对应进程的 .ips、异常原因及崩溃线程堆栈。

## Rust SDK

~~~sh
cargo test --locked --all-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo package --locked -p snapkit
~~~

产物在 target/package。未提交的开发快照可显式加 --allow-dirty；正式交付应从干净、可追溯的修订构建。解压后按[接入指南](library-integration.md)接入。本地交互示例 cargo run --locked --example library 会读取桌面，需主动确认使用。

## Node-API 模块

每个目标在自己的原生环境运行以下命令。macOS 同时需要 aarch64-apple-darwin 与 x86_64-apple-darwin 两个 Rust 目标。Windows 使用 x64 MSVC 开发环境和 Git Bash；Linux 发布包需在下文 EL8 构建层内运行。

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

## Linux 二进制基线

仅针对 npm 的 Linux 原生模块。不要在新发行版上用宏声明旧 glibc、改写动态符号或仅替换 hypot。使用目标架构原生的 EL8（glibc 2.28、GCC 8）启动文件、头文件和系统库。构建层只为生成绑定引入较新的 PipeWire / SPA 头文件，不复制新版系统的动态库。独立版 deb 的依赖声明不因此改变。

~~~sh
docker build --target build -t snapkit-el8 - < scripts/linux-glibc.Dockerfile
export SNAPKIT_NATIVE_DIR=target/staging/native
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/sdk" -e HOME=/tmp -e CARGO_HOME=/tmp/cargo \
  -e SNAPKIT_NATIVE_DIR -e LANG=C.UTF-8 snapkit-el8 bash -ec 'cargo test --locked --release --lib && sh scripts/build-node.sh'
# 汇集四个平台回执、npm pack 完成后，在有 GNU readelf 的 Linux 上检查两个切片：
python3 scripts/check-linux-abi.py target/release-files/chaitin-snapkit-0.5.4.tgz
~~~

在 x64 和 ARM64 上分别构建。门禁检查 ELF 架构、N-API 导出、DT_NEEDED、RPATH/RUNPATH、所有版本需求（含弱引用），限制 GLIBC ≤ 2.28、GLIBCXX ≤ 3.4.25、CXXABI ≤ 1.3.11 和 GCC ≤ 8.0.0。CI 再在不含编译器和开发库的 runtime 层执行 ldd -r 和 LD_BIND_NOW=1，加载安装后的真实 .node；新版桌面镜像通过 Xvfb 验证框选、编辑、PNG、取消和剪贴板，通过无头 Weston 与隔离模拟 Portal 验证请求和取消。不能把模拟授权当成实际录屏成功。

统信 UOS、银河麒麟等系统需按实际架构和桌面核对 getconf GNU_LIBC_VERSION 和 ldd -r 的结果。检查包说明所列的 XCB、GBM、EGL、PipeWire 0.3 客户端及图形驱动。Wayland 另需可交互的 Screenshot Portal v2+，录屏需 ScreenCast Portal 和 PipeWire 服务。需在真实会话中验收授权、拒绝、取消、选区、录屏和导出。

## Windows 运行库与成品验收

Desktop 目标为 Windows 10 x64 及以上，不覆盖 Win7。原生 C/C++ 设置 WINVER 和 _WIN32_WINNT 为 0x0A00、NTDDI_VERSION 为 0x0A000006（RS5）。PE 子系统为 10.0，主次版本不能区分 Windows 10 的具体构建。截图重点验收 17763（1809 和 LTSC 2019）、19045（22H2）及 Windows 11；旧于 19041 时仍应禁用录屏，避免把浮窗录入。

官方 Windows 模块在仓库根目录通过 `sh scripts/build-node.sh` 构建。工作区 `.cargo/config.toml` 只为 `x86_64-pc-windows-msvc` 设置 `-C target-feature=+crt-static`。该选项作用于整个目标依赖图，让 cc 通过 CARGO_CFG_TARGET_FEATURE 为 OpenH264 选择 /MT，而非 /MD。仅向最终 cargo rustc 传参、只调整 EXE 或改文件名均不够。不要用全局 RUSTFLAGS 覆盖该配置。外部 Rust 消费项目不继承依赖仓库的 Cargo 配置。

Node-API 仍从宿主解析函数。Rust 生成的 PNG 由 napi 的 Buffer 回收回调释放；若宿主不允许外部缓冲则复制到宿主缓冲。不要把裸指针、FILE* 或 C++ 对象交给另一个 CRT 释放。OpenH264 的对象在同一模块内创建和销毁。

CI 在 Linux 聚合阶段直接读取 npm pack 的最终 tgz，检查 x64 DLL 类型、N-API 导出、普通导入和延迟导入，逐一检查随包 DLL。仅允许经审查的 Windows 系统组件、API 集、系统 UCRT 及同目录的已检查配套 DLL；不依赖 Runner 的 DLL 搜索路径。新增系统组件须先确认在目标系统内置，不能直接放行 VC++、MinGW 等第三方运行库。以下依赖仅用于检查，不进入 SDK：

~~~sh
python3 -m venv target/pe-check
target/pe-check/bin/python -m pip install --only-binary=:all: --no-deps --require-hashes -r scripts/windows-pe-requirements.txt
curl -fsSL -o target/sdk17763.nupkg https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.cpp.x64/10.0.17763.4/microsoft.windows.sdk.cpp.x64.10.0.17763.4.nupkg
target/pe-check/bin/python scripts/check-windows-pe.py target/release-files/chaitin-snapkit-0.5.4.tgz target/sdk17763.nupkg
~~~

脚本固定微软 17763 x64 SDK 包的 SHA-256，读取 COFF 导入库，按 DLL 与函数名核对系统接口；不安装或分发 SDK。除单列的 ProcessPrng 及系统 UCRT 映射外，不接受未经核实的系统函数或序号。动态查找的接口与实际系统行为仍需实测。

聚合后在 Windows Runner 安装同一份 tgz，运行 Node 与 Electron utilityProcess 的加载和预热检查，不自动截图。Runner 通常已有 VC++ 运行库，不能替代下述干净机验收。

在未安装 VC++ Redistributable 的 Windows x64 隔离桌面（优先 Server 2022，桌面体验）上，确认系统、宿主和模块目录都没有配套 VC++ DLL；不要删除系统文件。准备 Node 24.19.0 x64，在空目录放入 tgz 和 scripts/test-windows-sdk.cjs 的副本，执行：

~~~powershell
npm install --prefix . --no-save --ignore-scripts --no-audit --no-fund ./chaitin-snapkit-0.5.4.tgz electron@44.1.1
node node_modules/electron/install.js
node test-windows-sdk.cjs --node
node node_modules/electron/cli.js test-windows-sdk.cjs --electron
node node_modules/electron/cli.js test-windows-sdk.cjs --electron --capture
~~~

仅最后一行会真实取屏，限无敏感信息的测试桌面。按提示框选、缩放、添加标注并确认，第二次按 Esc。脚本检查 PNG 签名、尺寸和取消返回值，不保存截图。另在签名后的实际客户端复核录屏、停止、取消和本地 MP4 播放。记录系统版本、包摘要、进程退出码及测试结果。

### Windows 单屏截图取帧

内嵌单屏 SDR 截图预建 D3D11 设备，收到截图请求后才调用 Desktop Duplication。旋转屏、HDR、多屏和录屏预览沿用原路径。首个通知可能只有光标位置更新；等待真实桌面帧总预算 50 毫秒，超时或不兼容时回退 GDI。

50 毫秒仅限制等待桌面帧的时间，不包含创建设备、建立复制会话和读回像素。普通超时保留设备。测试时保持宿主运行，从双屏切回单屏或关闭 HDR，确认支持 DXGI 的桌面能在后续截图恢复加速。

在隔离桌面设置 `SNAPKIT_TRACE=1`，检查 `dxgi_begin → dxgi_ready` 或 `dxgi_fallback → capture_start → capture_end`。预热后切换纯色窗口，确认输出像素和当前颜色一致；仅验证图片尺寸不能排除黑帧。验证多屏、旋转及 HDR 时检查原有首帧路径。

### Windows 多屏截图首帧

在隔离的 Windows 图形桌面运行下列测试。第一项只显示三个合成窗口，不取屏；第二项需要至少两台扩展屏，走正式会话取屏、首帧提交、显示与取消路径；第三项会截图并发送模拟 DPI 变化通知，核对物理边界。

~~~powershell
cargo test --locked --release --lib windows_overlay_batch_preserves_physical_bounds_and_can_hide -- --ignored
cargo test --locked --release --lib windows_session_reveals_only_after_all_first_frames -- --ignored
cargo test --locked --release --test windows_dpi -- --ignored
~~~

实机使用 PerMonitorV2 宿主、至少两台扩展模式 4K 屏，分别选择 100%、150% 或 175% 缩放；测试副屏在左侧、不同刷新率和鼠标起点互换。冷启动、预热后各重复框选、跨屏切换、确认和 Esc，并检查启动中取消能否正常收回所有遮罩。

可选：在启动 Electron utilityProcess 前让该进程继承 `SNAPKIT_TRACE=1`。多屏按同一 request 的 total_us 核对：所有屏幕 first_submit → 可选的 cursor_resubmit → first_frames_ready → reveal_begin → reveal_end → focus_requested → input_ready。等待时跨屏，只有旧屏和新屏需要重画；每屏编号沿用取帧时的顺序。一次请求只应显示一组窗口。等待期间取消、锁屏再解锁均不应恢复旧画面；再次主动截图应可用。计时只记录阶段、编号与耗时；Windows 的异步日志队列满时允许丢行。应用请求显示不等于显示器已同步刷新，请用外部高帧率录像检查是否有黑白过渡帧、先后变暗或位置跳变。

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
