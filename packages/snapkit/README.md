# @chaitin/snapkit

Electron 主进程和 Node.js 的交互式截图组件。原生实现通过 Node-API 直接加载进当前进程，不执行外部 CLI，不依赖独立安装的 SnapKit 应用。禁止从不可信渲染进程或网页调用原生绑定。

~~~js
import { snapkit, createSnapKit, SnapKitError } from '@chaitin/snapkit'
// Electron 中请等 app.whenReady() 后再调用 init 或 capture。
await snapkit.init()
const image = await snapkit.capture({ output: 'png' })
if (image !== null) console.log('PNG 字节数', image.length)
~~~

CommonJS：`const { snapkit } = require('@chaitin/snapkit')`。项目内有 TS 声明，需 @types/node。init 可选，仅初始化图形资源，不申请录屏权限。可以用 createSnapKit() 给不同功能分别创建句柄，同一进程一次只处理一个请求，句柄之间不会共享取消权。

| 调用 | 返回 |
|---|---|
| `await snapkit.capture()` 或 `capture({output:'png'})` | 确认后的 Buffer；取消为 null |
| `await snapkit.capture({output:'clipboard'})` | 确认复制为 true；取消为 null |
| `await snapkit.capture({output:'file',path:absolutePath})` | 保存成功为 true；取消为 null。要求绝对路径，不覆盖文件 |
| `snapkit.cancel()` | 成功请求撤销为 true；无活动请求或已提交为 false |

三种模式都接受可选 signal: AbortSignal。主进程可在应用退出、账户或会话改变时调用 cancel。确认前不会交付像素，不返回桌面底图。禁止自动重放已经发出的截图；剪贴板属于系统共享资源。异常使用 SnapKitError.code：INVALID_ARGUMENT、BUSY、PERMISSION_DENIED、UNAVAILABLE、CAPTURE_FAILED、OUTPUT_FAILED 或 INCOMPATIBLE。请勿记录图片、标注或文件路径。

## 截图工具与扩展动作

默认只显示图标、选区尺寸和长图高度，不显示悬停或框选说明。需要提示时按次传入 `snapkit.capture({tooltips: true, locale: 'zh-CN'})`。语言支持 `zh-CN`（默认）和 `en-US`，关闭提示不影响长图按钮的辅助功能标签。

文字工具：点击或拖动滑杆选择字号（12、16、24、32、48，默认 16），点 B 切换加粗。绘图工具的大小滑杆分 3、5、8 三档，与字号互不影响。点选区开始输入，中文请先在系统输入法中选词。点画布其他位置或按 Enter 结束这一段，仍可继续标注。绿勾只负责完成截图，编辑文字时暂不可用。

### 像素放大镜与取色

当前开发版默认开启，与 `tooltips` 相互独立。传入 `magnifier: false` 只关闭本次请求的放大镜和取色功能，不影响后续截图。**已发布的 v0.4.0 不包含此选项。** 本地联调请配套重建原生模块（绑定 API 4），不要与 API 3 的 JS 或 .node 混用。

~~~js
const png = await snapkit.capture() // 默认显示放大镜
// 正常确认返回 PNG；用户选择取色或取消时为 null，不要重试。
~~~

- **对齐边缘：** 框选前和拖选时，放大镜在鼠标旁显示 19 × 11 的原图像素网格、坐标和一种色值。松手完成选区后隐藏；切到选区工具（1）拖绿色边框或手柄时再次显示。右、下边缘的中心格对应裁剪范围内最后一列、最后一行。移动整个选区、编辑标注和标注长图时不显示。
- **精细调整：** 放大镜显示时，单按 W / A / S / D 向上 / 左 / 下 / 右微调一个原图像素，不移动系统鼠标。框选前微调可确定起点，移动鼠标后准星重新跟随鼠标。拖选或调整边框时，微调偏移会保留到松手，选区最小可缩至 1 × 1 像素。拖选时不能复制颜色。
- **点击与拖选：** 只有单击才会吸附窗口。拖回起点或拖成一条线不会选中整个窗口。确认、分享等工具栏按钮只响应实际鼠标位置，不跟随微调准星。
- **取色：** 框选前看到 C 键提示时，单按 Shift 在 HEX（默认，如 `#00BE7C`）和 RGB（如 `rgb(0, 190, 124)`）间切换。按下 C 锁定最近一次已提交预览的色值和格式，松开才复制。中途按 Esc、开始拖选或跨屏会放弃本次取色。标注时 C 仍换色，W 仍切换粗细或字号。
- 坐标从当前屏幕原图左上角 (0, 0) 开始，多屏不累加。Wayland Portal 使用返回图片的坐标，留白处不取色。放大镜靠近边缘时换侧，空间不足时隐藏；不额外抓屏，不采样遮罩颜色，不写入导出图片。
- 取色成功会替换系统剪贴板内容并结束本次请求，三种输出模式都返回 `null`，不写图片文件、不再触发宿主动作。按 Esc 取消不修改剪贴板。

### 标注二次编辑

从 v0.4.0 起支持。只编辑当前截图中尚未导出的标注，不从已有 PNG 还原图层。

1. 使用箭头、矩形、椭圆或文字工具时，直接拖动已有标注即可移动，不需要先按 1。空心图形点边线，实心图形也可点内部。空白处继续用原工具绘制；要从旧标注上起笔，按住 Option（macOS）或 Alt（Windows / Linux）。
2. 单击标注后用属性栏改颜色、线宽、填充或文字字号、加粗。拖蓝色端点调整箭头，拖蓝色角点缩放矩形或椭圆。要调整截图范围，按 1 切到选区工具，拖动空白处或绿色手柄。
3. 双击文字修改内容。完成输入法选词后，Enter 或点击画布提交，Esc 放弃本次修改并恢复原文；清空文字后提交会删除这段标注。输入期间暂停画布撤销和重做，避免误改其他图层。
4. 未在输入文字时，Delete 或退格键删除选中对象。Z 撤销、Y 重做；一次连续拖动只记录一步。画笔、马赛克和橡皮保持直接涂抹，不会拖走下方的标注，也不能单独选中笔迹。

### 本地工具与宿主动作

**本地工具不需要注册回调。** macOS 内嵌版默认显示另存 PNG、钉图和系统支持的滚动长截图。其他平台不显示这些按钮。宿主只需按次关闭不需要的功能；传 true 不会让不支持的平台显示该功能。另存不覆盖已有文件；钉图窗口可移动、缩放与关闭，宿主必须保持 AppKit 事件循环运行。

~~~js
// 只隐藏钉图，平台支持的长截图和另存为仍可用。
await snapkit.capture({ output: 'png', features: { pin: false } })
~~~

features 的可选布尔字段为 scroll、pin、saveAs。关闭 saveAs 只隐藏另存为对话框入口，不影响 output: 'file'。工具暂时不能使用时（例如选区太小无法滚动截图），按钮保留原位并置灰。

### 滚动长截图（macOS 12.3 及以上）

1. 框选同一屏幕上的滚动区域（至少 64 × 96 像素），在绘制标注之前点长截图。等待预览提示可以滚动。
2. 绿框外和其他显示器会变暗。将鼠标移入绿框，用滚轮或触控板上下滚动。新内容会接到顶部或底部，经过已截区域时高度不变。面板可拖动，显示高度和缩略图。
3. 无法可靠对齐的帧会跳过，连续错帧时状态点变橙，可向反方向回滚一点再放慢速度。到达边界自动暂停时点播放图标继续。按 Cmd+Z 撤回最近一次拼接。
4. 绿勾或 Enter 交付当前已拼好的内容，铅笔进入长图标注，叉号或 Esc 返回原选区。最后一帧未能对齐不会阻断完成操作，请以预览为准。

遇到采集错误时状态点变红，点环形箭头重试，保留已拼好的部分。只有在屏幕录制权限正常且能排除浮层时才会取帧。macOS 14 及以上在部分启动故障时可自动改用系统单帧接口。出现权限提示时请检查实际调用 SnapKit 的宿主应用。

ScreenCaptureKit 按选区取画面并排除遮罩、边框和预览面板，不采集音频、不保存视频。切换应用、锁屏或屏幕配置改变可能取消会话。仅支持纵向滚动，尽量避开粘性大标题、视频和重复纹理。总长度受单边 16384 像素、3200 万像素及设备纹理限制，接近上限时请及时完成。

钉图成功时 capture 返回 null，但窗口仍在使用。切换应用时钉图保持置顶；用 Cmd+H 隐藏宿主时，钉图随之隐藏，恢复宿主后重新显示。一次性 Electron 宿主可在主线程用 snapkit.hasPins() 检查钉图窗口是否仍然打开，不要在 capture 返回后立即退出。普通 Node 会自动处理窗口事件，直到最后一张钉图关闭。

可选的 actions 由宿主按次提供。翻译、OCR、分享只显示已注册回调的按钮，不留空位或多余分隔线。以下参数是宿主自己的处理函数：

~~~js
async function captureWithTools({ ocr, translate, share }) {
  return snapkit.capture({output: 'png', actions: {ocr, translate, share}})
}
~~~

只传入已经实现的函数。点击某项即确认将标注后的选区 PNG Buffer 交给该函数，不再执行原 output。函数返回的 Promise 会被等待，异常原样传给调用方。另存、钉图、宿主动作成功或取消时 capture 返回 null，表示没有普通输出。组件不内置 OCR 引擎、翻译服务或分享目标，也不上传图片。旧原生模块没有扩展接口，需重新构建。

## 初始化与故障处理

从 0.3.1 起，预热返回的 Promise 等待原生设备准备完成，同一个句柄并发调用会共用预热。macOS 仍需要在主线程创建 AppKit 对象，不承诺首次调用耗时为零。预热失败后可以由业务明确重试预热；不可自动重放截图。图形设备预热失败与事件循环本身不可创建是不同问题，后者可能需要重启宿主或切回原实现。

旧的原生模块不能与此包装层混用。初始化时遇到 INCOMPATIBLE，请重新构建相同源码的完整包，不要只替换 JS 文件。安装包中的 package.json 如含 snapkitBuild.targets，以该列表为本包实际包含的平台。

## 打包

- 预编译目标：macOS 通用 arm64/x64、Windows x64、Linux glibc x64/arm64（Debian 12 构建）。不支持 Alpine/musl、Linux 无桌面和原生模块被策略禁止的环境。
- Electron：在 **main** 侧将 @chaitin/snapkit 设为打包器 external，作为 dependencies 安装；不要嵌入渲染端。electron-builder 配置 `asarUnpack: ['**/@chaitin/snapkit/native/*.node']`。按目标系统裁掉非本平台二进制后签署最终应用，macOS Hardened Runtime 需使用宿主的签名身份签署 .node。不要关闭签名验证。不要在 init 或 capture 前抢先设置系统授权。
- macOS 录屏权限归宿主，需在主线程调用。Windows 宿主建议 PerMonitorV2。Linux 要求 X11 或 Wayland（XDG Desktop Portal 和相应桌面后端）。Debian 12 需 libegl1、libgbm1、libpipewire-0.3-0、libxcb1、libxcb-randr0、libxkbcommon0、libxkbcommon-x11-0、libwayland-client0、libxrandr2、libxi6、libxcursor1、libxinerama1、libx11-xcb1 和可用 GPU 驱动。Linux 复制后若无剪贴板管理器，需保持宿主进程运行。
- 业务主进程应通过固定事件和来源验证触发截图，不接受任意页面传入的可执行路径、输出路径或控制指令。跨产品共享进程不属于库模式；每个应用单独控制版本与权限。
