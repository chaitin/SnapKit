# SnapKit 0.5.1 · SDK 接入

新应用使用进程内库，不安装 CLI、Agent 或独立应用。下面的安装命令在**消费项目**执行。正式发布前请使用手动 CI 的 snapkit-release 产物，或按[构建指南](build.md)生成匹配平台的包；发布后可从 GitHub Releases 下载。详见[架构和错误语义](architecture.md)。

## Electron / Node.js

Desktop 支持目标为 macOS 13+（Intel / Apple Silicon）、Windows 10/11 x64 和 Linux glibc 2.28+（x64 / ARM64）。Win7 兼容版不要加载该包。Linux 使用 X11 或 Wayland 桌面，需满足[运行库与 Portal 条件](build.md#linux-二进制基线)。请分别验证 SDK 与宿主 Electron 自身的依赖。

~~~sh
gh release download v0.5.1 -R chaitin/SnapKit -p 'chaitin-snapkit-0.5.1.tgz'
npm install ./chaitin-snapkit-0.5.1.tgz
~~~

从 Electron 主进程引用，等 app.whenReady() 后再初始化。默认返回选区 PNG Buffer；clipboard 和 file 模式正常交付返回 true；文件模式要求绝对路径且不覆盖。null 表示取消、取色、另存、钉图或已由宿主动作处理，不能据此自动重试。取消当前句柄用 snapkit.cancel() 或 AbortSignal。不要从渲染进程直接暴露原生模块、任意路径或命令。

v0.5.1 的 Node 原生绑定为 API 5，请整包升级 JS、原生模块及 preview 资源。默认开启[像素放大镜与取色](../packages/snapkit/README.md#像素放大镜与取色)，框选前按 C 会复制色值并结束请求。如需关闭，传入 `magnifier: false`。

~~~js
import { snapkit } from '@chaitin/snapkit'
await snapkit.init()
const png = await snapkit.capture({ output: 'png' })
~~~

### 手工验收

Windows x64 请从 0.5.1 的 tgz 安装，保留原生模块的 asarUnpack 设置，不需要为 SnapKit 安装 VC++ Redistributable 或分发额外 DLL。单独 require JS 不会立即加载原生模块。可用 [Windows 验证脚本](../scripts/test-windows-sdk.cjs) 分别检查 Node 和 Electron utilityProcess；[运行方法](build.md#windows-运行库与成品验收)。

工具栏按次配置：不传参数时保留平台支持的内置功能。传 `features: { pin: false }` 可单独隐藏钉图；翻译、OCR 和分享只在提供对应的 actions 回调后出现。使用示例封装时可在创建 provider 时传入配置，例如 `createScreenshotProvider({ ocr }, { pin: false })`。请分别验收未接入、仅接入一项和正在编辑文字时的工具栏。

- 安装本地包后，复制 [demo.cjs](../examples/electron/demo.cjs) 到 Electron 项目根目录，执行 `./node_modules/.bin/electron demo.cjs`。截图确认后只显示图片尺寸。录屏结束后会打开预览，请在关闭前另存视频；示例会清理临时原片。
- 主进程封装见 [embedded.mjs](../examples/electron/embedded.mjs)，包含预热、复制、返回 PNG 和退出清理。宿主自行注册快捷键。打包时按[包说明](../packages/snapkit/README.md)配置 external、asarUnpack 和签名。
- 不要同时开启旧 CLI 适配器和 SDK。切换实现时先结束进行中的截图，不能自动重放请求。

## Rust

正式发布后使用 Git 标签固定版本：

~~~toml
[dependencies]
snapkit = { git = "https://github.com/chaitin/SnapKit.git", tag = "v0.5.1" }
~~~

或下载本地源码包：

~~~sh
gh release download v0.5.1 -R chaitin/SnapKit -p 'snapkit-0.5.1.crate'
tar -xzf snapkit-0.5.1.crate
~~~

把解压目录放在消费项目旁边并添加下面的依赖，或直接指向 SnapKit 仓库根目录。[library.rs](../examples/library.rs) 适合没有现成 GUI 循环的程序。macOS 从主线程提交请求，已有 Cocoa 循环时使用 kit.start() 后交给工作线程调用 wait()，不要在 UI 主线程阻塞。Windows 和 Linux 使用进程内专用窗口线程；已使用同一份 winit 事件循环的宿主可能无法创建第二个循环，不应直接假定可以共存。

~~~toml
[dependencies]
snapkit = { path = "../snapkit-0.5.1" }
~~~

## 同一实例发起录屏

不要混用旧版原生模块。Electron 参考[录屏选项](../packages/snapkit/README.md#录屏)与[独立按钮示例](../examples/electron/demo.cjs)。Rust 非 GUI 宿主可直接使用：

~~~rust
fn record(path: std::path::PathBuf) -> snapkit::Result<snapkit::RecordingResult> {
    let kit = snapkit::SnapKit::new(); // 已有实例可直接复用
    let mut options = snapkit::RecordingOptions::new(path);
    options.max_duration_ms = Some(60_000);
    let pending = kit.start_recording(options)?;
    pending.wait()
}
~~~

GUI 宿主在主线程发起，保留 `pending.control()` 后将 `pending.wait()` 移交工作线程。调用 `control.stop()` 请求保存，`control.cancel()` 请求丢弃。返回布尔值只表示请求是否被接收，最终结果以 wait 为准。首帧前可取消，不接受保存。丢弃等待对象会尝试取消本次请求；取消结果为 `Error::Cancelled`。截图的 `kit.cancel()` 不影响录屏。

## 验证边界（历史记录，不是当前包的验收结果）

已从 tarball 在 Linux ARM64 和 x64 的独立 Node 项目安装，在虚拟桌面验证截图窗口 PID、PNG、剪贴板、标注、文件不覆盖、取消及并发。Electron 43.2.0 的 Node 运行时也通过了同一组交互。完整 Electron GUI 在隔离容器启动时受系统命名空间限制，尚未完成主进程真机验收。不要为此关闭沙箱。macOS 和 Windows 验证了构建及原生模块格式，真实桌面授权、输入法、Wayland 和正式打包签名需在宿主环境验收。库模式下，录屏权限属于各宿主，不共享授权。
