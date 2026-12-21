# SnapKit 进程内架构

面向接入方与维护者。先看[接入指南](library-integration.md)，需要打包时看[构建与验收](build.md)。当前 SDK 不是共享截图服务，默认不需要托盘、IPC 或额外进程。

~~~text
Electron 主进程 / Node.js                    Rust 应用
        │                                       │
packages/snapkit → crates/snapkit-napi ─────────┤
                                                ▼
                               SnapKit / PendingCapture
                                 src/embedded.rs
                                 ├─ macOS: AppKit + Metal
                                 └─ Windows / Linux: winit UI 线程
                                                │
                    platform → editor → render → output
~~~

## 数据与职责

| 边界 | 负责 | 不负责 |
| --- | --- | --- |
| 宿主 | 触发、权限、账号切换、取消、处理结果 | 不从网页直传输出路径、动作或命令 |
| JS / Node-API | 参数校验、接口兼容、异步等待、Buffer 和异常映射 | 不内置 OCR、分享目标或上传逻辑 |
| [请求层](../src/embedded.rs) | 一次请求的所有权、取消票据、输出去向 | 不跨产品或不同原生库副本互斥 |
| [平台层](../src/platform/mod.rs) | 屏幕标识、取帧、桌面会话保护、候选窗口 | 不向宿主返回未确认的桌面底图 |
| [编辑器](../src/editor.rs) / [渲染器](../src/render.rs) | 选区、手势、标注历史、工具栏和合成 | 工具栏与选框不进入导出图 |
| [输出层](../src/output.rs) | 裁剪、PNG 编码、剪贴板、文件不覆盖 | 不保证系统剪贴板私密或马赛克不可逆 |

### 一次调用的生命周期

工具栏分开判断“是否展示”和“此刻能否点击”。前者由本次宿主动作和本地能力决定：宿主动作要求注册回调，本地工具默认使用平台可用集合，允许宿主关闭其中任意项。后者随选区大小、草稿和历史记录变化，不改变布局。重选和长图编辑沿用本次设置。

1. 可选预热不读屏。Rust 同步调用 init，或用 start_init 发起后在工作线程等待接收端；Electron 等待 app.whenReady() 后调用异步 init。首次截图未预热也会准备设备。
2. start 系列先锁定本次请求并返回 PendingCapture；同一库副本同时只有一个活动请求。克隆共享取消权，不同实例不能互相撤销。JS 另外等待已选择的业务回调；原生会话完成后该回调不再占用截图锁。
3. [macOS](../src/embedded/macos.rs) 在主线程处理 AppKit，Metal 设备与管线可后台预热；[Windows 和 Linux](../src/session.rs) 将事件转给进程内 UI 线程。窗口事件分发按平台实现，共享编辑器和工具栏命中逻辑。普通 Node 在 macOS 由包装层驱动事件；Electron 不要另开 Cocoa 循环。
4. X11 和 Windows 按屏幕标识配对物理像素；Wayland 通过交互式 Portal 获取画面。布局变化时拒绝沿用旧帧。取帧和候选结果按会话编号过滤，避免旧消息进入下一次截图。
5. 确认普通输出后裁剪或合成标注；文件通过临时文件和不覆盖提交写入。宿主动作改交选区 PNG，不再执行原输出。macOS 本地钉图或另存返回 Handled；普通 Node 若有钉图会继续保持事件循环。

## 取消、异常与恢复

| 情形 | Rust | JS |
| --- | --- | --- |
| 用户取消、编辑超时或有效撤销 | Cancelled | null |
| 已完成宿主动作 / 本地动作 | Action / Handled | null，业务回调抛错则透传 |
| 框选前按 C 复制色值成功 | Handled | null，不再输出图片或触发宿主动作 |
| 另一个截图正在执行 | Busy | BUSY |
| 图形环境、初始化或事件循环不可用 | Unavailable | UNAVAILABLE |
| 取帧超时、布局变化或合成失败 | Capture | CAPTURE_FAILED |
| 写入或编码失败 | Output | OUTPUT_FAILED |

普通抓屏等待上限为 5 秒，Wayland 系统选区等待为 300 秒，编辑空闲上限为 300 秒。这些是会话检查时限，不是对系统或驱动调用的强制中断。Portal 取消会唤醒等待任务并关闭独立总线连接，系统面板实际关闭时机仍取决于桌面后端。

设备预热失败可重新发起预热；winit 事件循环本身不可重建。不要自动重放截图。确认交付后再取消可能已来不及；异步回调使用结果前应核对当前账号与会话。跨产品互斥和钉图的业务存续策略由宿主决定。
