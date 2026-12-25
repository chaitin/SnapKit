# macOS 截图响应与焦点验证

适用于 macOS 进程内 SDK 0.3.3 及后续版本，或包含这些计时点的本地开发构建。0.3.2 不支持此诊断。不要修改已签名应用的文件，也不要替换正在运行的原生模块。宿主预热后，仍然只在用户请求截图时读取屏幕。

## 在真实宿主测量

1. 让开发宿主加载对应版本的 SDK。可安装发布包、使用宿主已有的源码联调模式，或按[构建说明](build.md)单独构建 macOS 包。先完全退出旧的开发实例，避免单实例保护将请求转回旧进程。保持原有权限、配置和全局快捷键。
2. 开启诊断：从终端直接运行的宿主进程设置 `SNAPKIT_TRACE=1`；通过 LaunchServices 启动的宿主可使用以下脚本。给启动脚本设置变量不一定传到真正的 GUI 进程。按正常方式启动、不设置该变量即关闭诊断。

~~~sh
# 在 SnapKit 根目录执行，替换为自己的开发用 .app 和主进程入口。
python3 scripts/trace-macos.py /path/to/Electron.app /path/to/desktop [开发参数]
~~~

脚本通过 open -n -W 启动指定的开发实例且等待其退出。临时管道仅转发固定格式的计时行，不保存宿主原始日志。退出开发应用后再关闭脚本。脚本本身不截图、不注册快捷键、不改变录屏授权。不同启动路径的授权主体可能不同；未授权时先按系统提示处理，不把授权弹框耗时记为正常取帧。

3. 先预热，再在无敏感信息的桌面上用动态时钟做对照。前台、刚切到后台、隐藏、最小化分别触发，分开记录第一次和后续请求。每次只触发一次，看到十字光标即可按 Esc。不要将用户等待确认或 PNG 编码的时间算入启动。出现异常时只需分享同一 request 的时序行，不要分享屏幕内容、窗口标题、文件名或业务日志。

## 怎样读日志

格式为 `[SnapKit:trace] request=1 screen=-1 stage=main_begin delta_us=... total_us=...`。时间来自同一次请求的单调时钟，单位微秒。screen=-1 为全局，0 为优先显示的屏幕，其他为本次枚举序号。delta_us 是同一路径上相邻记录的时间差；不同线程并行，做跨阶段对比请直接相减 total_us，不要累加屏幕耗时。

| 区间 | 能区分的问题 |
|---|---|
| napi_received → rust_received → init_begin → init_end | 原生绑定、Rust 受理和共享预热。纯 Rust 调用从 rust_received 开始 |
| main_queued → main_begin | 投递到 AppKit 主队列后的等待 |
| authorize_begin → authorize_end → displays_ready | 录屏授权检查和显示器枚举 |
| worker_queued → worker_begin → screen_worker_begin → capture_start | 创建、调度抓屏线程和屏幕配对 |
| 每屏 capture_start → capture_end；frames_done | XCap 单屏取帧（含像素转换）及所有屏幕完成。不能单独推断系统 API 内部耗时 |
| present_queued → present_begin → layout_verified → panel_created → surface_ready | 返回主线程、布局复核及新面板、图形表面准备 |
| texture_queued → drawable_ready → fonts_ready 或 hint_fonts_pending → first_frame_encoded → first_frame_submitted | 上传排队、绘制指令和首帧提交。首次中文提示可稍后出现，字体完成时记录 hint_fonts_installed |
| gpu_upload_and_draw_done / gpu_wait_failed | 纹理与首帧在同一批提交，诊断线程等待该批 GPU 完成，不把 CPU 入队当作上传完成 |
| panel_ordered → panel_visible → input_ready | 请求显示、AppKit 判定可见、可开始框选；首屏还要求 keyWindow，其他屏允许首击。ready_timeout 表示未观测到就绪，不能作为快速样本 |

input_ready 不是显示器实际发光时间，也不是用户第一次点击。仅在开启时额外检查 GPU 完成和短时采样窗口状态；日志和采样会带来少量测量开销。性能验收建议固定机型、屏幕布局及提示选项，预热后每组至少 100 次，另报超时、失败和冷启动；不要把少量样本的最大值当作稳定 P95。

## 入口之前的时间

SDK 看不到物理按键及其到达全局快捷键回调之前的时间。若外部时钟显示明显晚取帧，但 capture_start 和 capture_end 的 total_us 都很短，请在开发宿主主进程用同一单调时钟临时记录：

~~~js
// 每次进入 globalShortcut 回调时单独创建；只传递 mark 函数，不打印参数或事件。
const t0 = process.hrtime.bigint()
const mark = stage => process.stderr.write(
  '[SnapKit:host] stage=' + stage + ' total_us=' + (process.hrtime.bigint() - t0) / 1000n + '\n'
)
mark('shortcut')
// 在现有逻辑的对应位置插入，勿新增一次截图：
// unlocked：锁屏判断后；provider：进入截图提供器；ready：等待预热完成后；
// capture：kit.capture 前；submitted：已取得 Promise、尚未 await 时。
~~~

主进程与原生日志零点不同。结合回调到 capture 的耗时与原生累计时间判断。若两者均短而按键仍明显滞后，再对照物理按键和回调到达时间、主进程事件循环阻塞及系统快捷键分发，不能直接归因于 App Nap。不要提前激活主窗口、常驻抓屏或关闭节能机制来掩盖延迟。

## 自动化和真机验收

~~~sh
mkdir -p target/macos-response
for suite in focus panel scroll; do
  xcrun clang -mmacosx-version-min=11.0 -fobjc-arc -fblocks "scripts/test-macos-$suite.m" \
    -o "target/macos-response/$suite" -framework AppKit -framework QuartzCore \
    -framework ScreenCaptureKit -framework CoreMedia -framework CoreVideo -framework CoreGraphics || exit 1
  "target/macos-response/$suite" || exit $?
done
~~~

焦点测试从其他前台应用启动短暂的非激活测试面板，只向测试窗口派发事件；退出码 77 代表不满足测试条件。长图测试默认只取本进程创建的合成窗口，逐屏检查遮罩位置，单窗口自动降级不算视频流覆盖。不要同一时间运行多个会操作焦点的测试。

**显示器级别的取帧验收需单独运行**：仅在已授权且没有敏感信息的隔离测试桌面上执行 `target/macos-response/scroll --display`。未获授权时只做预检并返回 77，不弹授权框。此项逐屏调用正式选区采集入口，用纯色测试底图和故意覆盖选区的遮罩、预览面板核对过滤效果。视频流和兼容单帧必须分别通过，图像仅在内存中比较，不落盘。

- 浏览器、IDE、宿主前台各做一次拖动、回车确认和取消。确认后直接 Cmd+V 粘贴到原编辑位置；Esc、右键取消均不改剪贴板。不要在宿主代码里主动隐藏或恢复主窗口。
- 最小化与 Cmd+H 分别验证，截图后主窗口状态不变。前台应用未改变时，AppKit 借用键盘期间的 NSApp.isActive 仍可能为真，不要把它作为唯一证据。
- 输入中文、选词、退格、调整字号、Cmd+Z，核对预览和导出；测试钉图、另存为确认及取消、长图滚动/撤销/完成和返回选区。切换应用时钉图应保持置顶，显式隐藏宿主时钉图应随宿主隐藏，恢复后仍可操作。
- 冷启动首次截图在预热期间切换应用或 Space，即使切回也应取消本次请求；再次主动截图不应受影响。
- 混合 DPI 双屏检查跨屏框选和键盘交接；全屏应用检查不跳 Space；切换应用或 Space 时应撤销原请求，不强行切回任何应用。合成事件和单屏测试不能代替这几项。
