# SnapKit · 可嵌入的截图、标注与录屏 SDK

SnapKit 让桌面应用在自己的进程内完成截图、标注、无声录屏和导出。Rust 直接引用根 crate，Electron / Node.js 通过 `@chaitin/snapkit` 加载同一套 Rust 实现。默认不启动独立服务、CLI 或网页。宿主控制触发方式、权限和结果去向。

**接入入口**：[接入指南](docs/library-integration.md) · [架构与生命周期](docs/architecture.md) · [Node API](packages/snapkit/README.md) · [构建与验收](docs/build.md) · [旧版说明](docs/legacy/README.md)

| 源码能力 | macOS | Windows | Linux X11 | Linux Wayland |
|---|---|---|---|---|
| 框选、标注、PNG / 文件 / 剪贴板 | 支持 | 支持 | 支持 | 系统 Portal 取图后编辑 |
| 逐屏框选与窗口吸附 | 支持 | 支持 | 支持 | 不提供直接窗口吸附 |
| 另存为对话框、钉图、滚动拼接 | 嵌入式支持，长图需 12.3+ | 不支持 | 不支持 | 不支持 |
| 交互录屏（0.5.1，待完整实机验收） | ScreenCaptureKit 12.3+ | Windows 10 2004+，DXGI | X11 / XFixes | ScreenCast Portal + PipeWire |
| OCR、翻译和分享 | 宿主提供 | 宿主提供 | 宿主提供 | 宿主提供 |

Desktop 接入目标：macOS 13+（Intel / Apple Silicon）、Windows 10/11 x64（不接入 Win7）及 Linux glibc 2.28+（x64 / ARM64，X11 / Wayland）。构建基线不等于全功能实机验收。Windows 1809 和 LTSC 2019 只开放截图，不开放录屏；混合缩放要求宿主启用 PerMonitorV2。Linux 还需桌面运行库，详见[构建与验收](docs/build.md#linux-二进制基线)。

## 试用录屏（0.5.1）

以当前源码构建，**已发布的 v0.4.1 包不含录屏**。录屏不需要第二个 SDK 或外部 FFmpeg 程序。截图与录屏互斥，用户从独立入口选择一块屏幕或其固定区域，再确认开始。只生成本地无声 H.264 MP4，不写剪贴板、不上传。区域内新出现的窗口和通知也会被录制。

~~~sh
cargo run --locked --example library -- record "$PWD/demo.mp4" 15000
~~~

示例限定 15 秒，目标文件必须不存在。省略末尾的毫秒数则手动结束。看到「正在录制」后，可在启动示例的交互终端**按回车结束并保存**。macOS 也可以点击浮窗的「结束并保存」或菜单栏的「◼ 停止并保存」。不要用 Ctrl+C 强退，视频可能未封装完成。

Node / Electron 使用同一包的 [record 或 startRecording](packages/snapkit/README.md#录屏)，[示例](examples/electron/demo.cjs)包含独立的截图、录屏按钮。Electron 主进程可另行调用 [previewRecording](packages/snapkit/README.md#electron-独立预览和本地导出) 预览和另存 MP4 或 WebM。分发前请核对[平台限制及真机验收](docs/build.md#录屏验收)，尤其是 Linux 的锁屏监测和桌面状态区。

## Electron 主进程

从 GitHub Releases 下载对应版本的 npm 包（未发布到 npm 公共仓库）。确认该版本已发布后，在消费项目目录运行：

~~~sh
gh release download v0.5.1 -R chaitin/SnapKit -p 'chaitin-snapkit-0.5.1.tgz'
npm install ./chaitin-snapkit-0.5.1.tgz
~~~

使用 pnpm 时把第二条换成 `pnpm add ./chaitin-snapkit-0.5.1.tgz`。不要直接安装 Git 仓库根目录：原生模块由发布流程编译，源码中不包含 `.node` 文件。版本发布前可使用手动 CI 生成的 `snapkit-release` 产物。

~~~ts
import { app } from 'electron'
import { snapkit } from '@chaitin/snapkit'

app.whenReady().then(() => snapkit.init()).catch(() => console.warn('截图预热失败'))
app.once('before-quit', () => snapkit.cancel())

// 在已有按钮或快捷键的主进程回调里调用。null 表示没有普通输出。
export async function takeScreenshot() {
  return snapkit.capture({ output: 'png' }) // Buffer | null
}
~~~

其他去向：`await snapkit.capture({output:'clipboard'})` 或 `await snapkit.capture({output:'file',path:absolutePath})`。两者成功为 true，取消为 null。文件只在确认后写入，不覆盖已有路径。模块也支持 CommonJS、独立实例及 AbortSignal。见 [npm API 和打包配置](packages/snapkit/README.md) 及 [Electron 接入示例](examples/electron/embedded.mjs)。

## Rust 引用

标签发布后可固定版本；发布前使用本地源码路径或手动构建的 .crate 包。

~~~toml
[dependencies]
snapkit = { git = "https://github.com/chaitin/SnapKit.git", tag = "v0.5.1" }
~~~

本地开发也可使用 `snapkit = { path = "../snapkit" }` 引用源码。

若使用交付的 .crate，请先按 gzip tar 解压，path 指向解压后的 snapkit-0.5.1 目录。未发布到 crates.io。下面是没有现成 GUI 事件循环的阻塞示例。

~~~rust
use snapkit::{SnapKit, Output, Capture, Error};

fn main() -> snapkit::Result<()> {
    let kit = SnapKit::new();
    kit.init()?; // 可选预热，不读屏
    match kit.capture(Output::Png) {
        Ok(Capture::Png { bytes, width, height }) => {
            println!("{} × {}，{} 字节", width, height, bytes.len());
        }
        Ok(Capture::Handled) => {
            #[cfg(target_os = "macos")]
            while kit.has_pins() { kit.pump_events(); }
        }
        Err(Error::Cancelled) => (),
        Err(e) => return Err(e),
        Ok(_) => return Err(Error::Incompatible),
    }
    Ok(())
}
~~~

- `kit.start(output)?` 返回 PendingCapture。已有主循环的 GUI 应用在 UI 主线程启动，交给工作线程调用 `wait()`，完成后将结果发回业务线程。不要在正在运行的 Cocoa 主线程阻塞等待。阻塞版示例见 [examples/library.rs](examples/library.rs)。
- GUI 宿主可在主线程用 `kit.start_init()?` 发起预热，在工作线程接收结果；`kit.init()` 是同步接口。macOS 需保持主线程事件循环运行。
- `Output::Clipboard` 与 `Output::File(path)` 正常交付分别返回 Capture::Copied 与 Capture::Saved。取消或编辑超时返回 Error::Cancelled；取帧超时返回 Error::Capture，预热不可用返回 Error::Unavailable。并发请求返回 Error::Busy，不排队。丢弃 PendingCapture 会尝试撤销未提交的请求。
- 持有 SnapKit 或它的克隆即可调用 `cancel()`。另一个实例不能撤销本次请求。确认提交之后取消不再生效，不要自动重试。

## 桌面行为与边界

- 每个宿主进程管理自己的截图状态和预热资源。不同产品**不共享**同一服务、权限或进程锁；若业务要求跨产品互斥，需额外协调。剪贴板始终是系统共享资源；私有结果选择 PNG。
- macOS 使用 AppKit 原生面板和 Metal 图层，不替换宿主应用代理。宿主需拥有自己的屏幕录制权限并在分发时签名。Windows 和 Linux 使用本进程内的 winit UI 线程；已创建另一个 winit 事件循环的宿主需先验证兼容性。Windows 宿主应开启每显示器 DPI 感知。Linux 需图形会话、图形驱动及对应动态库；X11 / Wayland 分别使用 XCap 和交互式 Portal。没有桌面会话时初始化可失败。
- 按住左键拖选，点击可信窗口候选可吸附。选区工具下可拖动选区或八个手柄调整。浮动工具栏跟随选区。1 到 8：选区、矩形、椭圆、箭头、画笔、文字、马赛克、橡皮。
- 框选说明和工具提示默认关闭。Rust 可按次传入 `kit.start_with_options(output, &[], snapkit::UiOptions { tooltips: true, locale: snapkit::Locale::EnUs })`，语言可选 `ZhCn` 或 `EnUs`；Node / Electron 用 `capture({ tooltips: true, locale: 'en-US' })`。
- 像素放大镜（v0.4.1 起 SDK 默认开启）：在框选前、拖选和拖动绿色边框或手柄时显示。用 WASD 逐像素微调准星；框选前单按 Shift 切换 HEX / RGB，按 C 复制显示的颜色并结束请求（Rust 返回 `Capture::Handled`，JS 返回 `null`）。框选后 C / W 恢复标注快捷键。如需关闭，Node / Electron 用 `capture({ magnifier: false })`，Rust 用 `kit.with_magnifier(false).start(Output::Png)?`。详见[使用说明](packages/snapkit/README.md#像素放大镜与取色)。
- 点击或拖动属性栏滑杆调节粗细（3、5、8 三档），自动吸附到最近的刻度。矩形、椭圆可点方块切换实心填充，调节线宽恢复描边。马赛克和橡皮只显示大小滑杆。C 换颜色、W 在常用粗细间切换、Z / Y 撤销重做。编辑文字时先选词，再点击画布其他位置或按 Enter 结束当前段落。绿勾仅用于完成截图，编辑文字时不可用。Esc 先取消文字草稿，再取消截图。红叉或右键取消截图。Wayland 图片默认全选。只有确认后才返回图片。马赛克不能保证不可逆脱敏。
- 单图最多 3200 万像素，合计最多 6400 万，单边最多 16384，受实际 GPU 限制。PNG 上限 64 MiB。工具栏、选框和手柄不会写入导出图片。

文字工具用滑杆调节字号（12、16、24、32、48，默认 16），点 B 切换加粗。调整只作用于当前草稿或选中的文字，不会批量修改其他文字。W 在文字工具中切换常用字号，其他绘图工具仍切换线宽。

**标注二次编辑（v0.4.0 起）：** 使用箭头、矩形、椭圆或文字工具时，直接拖动已有标注就能移动，单击改样式，双击文字改内容，无需切换到选区工具。空白处继续绘制，按住 Option / Alt 可在旧标注上叠画。详见[操作说明](packages/snapkit/README.md#标注二次编辑)。

## 工具栏扩展

工具栏按请求自动收紧，没有接入的宿主动作和平台不支持的功能都不占位置。已具备但暂时不可用的操作保留原位并置灰。

- **本地工具**默认按平台能力显示，无需注册。只想关闭钉图时，JS 传 `features: { pin: false }`，Rust 使用 `kit.start_with_features(output, &[], ui, snapkit::LocalFeatures { pin: false, ..Default::default() })`。可选字段为 scroll、pin 和 saveAs（Rust 为 save_as）。关闭另存为按钮不影响调用方指定路径输出。

- macOS 内嵌版支持另存为、钉图和双向滚动拼接（长截图需 macOS 12.3+）。框选后点长截图，在绿框内向上或向下滚动，折返时不重复追加已截内容。点绿勾交付，或点铅笔先编辑长图。钉图需宿主持续处理 AppKit 事件；独立版及其他平台暂不启用这三个本地入口。操作步骤见 [工具说明](packages/snapkit/README.md)。
- 默认不启用 OCR、翻译和分享。Rust 通过 SnapKit::start_with_actions(output, &[HostAction::Ocr, HostAction::Translate, HostAction::Share]) 按请求声明支持项，在工作线程 wait() 匹配 Capture::Action { action, bytes }，自行消费已确认选区的 PNG。Capture::Handled 代表取色、另存或钉图已成功，不再交付原目标。Electron 使用 capture({actions: {ocr, translate, share}})，各处理函数接收一个 PNG Buffer。

## 文字标注的字体

SnapKit 不随产品分发中文字体，也不会下载或安装字体。首次显示中文提示或使用文字工具时，fontdb 查找并缓存系统字体（Linux 读取 Fontconfig 配置）。粗体使用真实字形，缺失时逐字回退到常规字形；macOS 原生文字编辑仍使用 AppKit。缺少可用的中文字体时，工具提示使用英文，仍可框选和导出。用户输入的中文不会被翻译，系统没有对应字形时可能显示方框。

## 源码构建和测试

常规检查如下。需要 Windows 单文件测试程序、Rust 源码包或 Node 原生包时，分别按[构建与验收](docs/build.md)操作。测试 EXE 不是 Electron 要加载的原生模块。

~~~sh
cargo check --locked --workspace --all-targets
cargo test --locked
cargo test --locked --all-features
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --example library
~~~

最后一条会打开真实截图界面，仅在本地交互验收时运行。

旧的独立进程方案仅作为可选兼容示例，通过 `cargo build --release --locked --features standalone --bins` 构建。其 [原始技术方案](docs/snapkit-design.md)、[独立版接入记录](docs/integration.md) 及旧 CLI 适配器不是库的安装前提，旧测试数据也不是 0.3 嵌入式性能结论。
