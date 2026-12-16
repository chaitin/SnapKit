# SnapKit 0.2.0 · 接入和验收

> 这是旧的独立应用接入记录，仅适用于显式启用 standalone 的工具。新应用请使用[进程内 SDK](library-integration.md) 和 [Electron 示例](../examples/electron/embedded.mjs)，不要同时接入两种方案。

这是本地测试版，不是已公证或正式签名的生产版本。新版 CLI 与截图服务成对部署。先从菜单栏或托盘退出旧版；旧版没有托盘时，确认没有正在编辑的截图后，在活动监视器中退出旧的 SnapKitAgent。不要让不同产品各自从不同位置启动一份服务。

## 安装位置与使用

| 环境 | 开发包 | CLI 绝对路径示例 |
|---|---|---|
| macOS Apple Silicon / Intel | 解压通用包，保留完整 SnapKit.app，移到“应用程序” | /Applications/SnapKit.app/Contents/MacOS/snapkit |
| Windows x64 | 当前用户安装程序，升级前先退出并卸载旧版 | %LOCALAPPDATA%\Programs\SnapKit\snapkit.exe（由主进程展开环境变量） |
| Debian 12 系 Linux x64、ARM64 | 选 amd64 或 arm64 的 deb，使用系统软件安装器 | /usr/bin/snapkit |

提示：macOS 本机临时签名在更换构建时可能需要重新授权，Windows 包未做 Authenticode 签名。不要绕过系统安全提示；正式分发需先由发布者签名、校验。Linux 在没有 StatusNotifierItem 宿主的桌面可从应用列表或 CLI 发起。

在检查过安装路径与发布来源后执行下列命令（示例为 macOS）：

~~~sh
cli=/Applications/SnapKit.app/Contents/MacOS/snapkit
"$cli" version --json
"$cli" warmup --timings
"$cli" capture --clipboard --timings
"$cli" capture --output ./sample.png --timings
~~~

- 热身只创建空白隐藏窗口、图形设备和字体，不读屏、不申请录屏权限。第一次截图才申请授权。
- 框选：按住鼠标拖动，反向拖动也可以。可靠的窗口列表到达后会显示悬停边框，单击可选取；Wayland 初始整图已选中。进入选区工具后拖内部移动、拖边角八个手柄调整。选区外重新拖选会清空原标注。
- 工具：1 选区、2 矩形、3 椭圆、4 箭头、5 画笔、6 文字、7 马赛克、8 橡皮。C 切换颜色，W 切换粗细。Z 撤销，Y 或 Shift+Z 重做。也可以点击选区旁的浮动工具栏，在属性栏选择颜色和粗细，矩形和椭圆支持实心填充。马赛克并非不可逆脱敏。
- 文字：在框内单击输入，候选词先由输入法确认，Enter 完成当前文字，第二次 Enter 才交付。Esc 优先丢弃文字草稿。字体缺字与彩色 emoji 尚需在目标桌面核查。
- 一般状态按 Enter 或点击底部确认按钮交付；右键、Esc、关闭或长时间无交互取消。切离已获焦的编辑窗口会撤销会话。剪贴板属于全系统；需要私有结果用 --stdout，不要从剪贴板读回。

## 业务主进程接入

仓库中的 examples/electron/snapkit.mjs 可直接作为主进程模块引用。调用方提供发布者校验函数、各平台独立开关以及来自受控安装配置的 CLI 绝对路径。不要让网页、消息内容或渲染进程提供这些值。

~~~js
const tool = createSnapKit({
  cli: installedPath,
  enabled: platformRolloutEnabled,
  verify: verifyInstalledPublisher,
  legacyCapture: () => screenshot.capture(),
})
// 复制模式：按钮与快捷键都使用同一个 tool.capture()。
// 进草稿：先记录账号和会话，收到 Buffer 后再次检查，再由宿主完成解码。
const original = currentConversationKey()
const png = await tool.capturePng()
if (png && original === currentConversationKey()) addImageToDraft(png)
~~~

### 主进程接入检查

运行 `node --test examples/electron/snapkit.test.mjs` 检查适配器。宿主从受信发布渠道取得最终签名文件摘要，按平台固定版本；不可把待验证文件自身的摘要当作白名单。摘要不替代签名和安装目录权限检查。

在发起截图前完成版本预检，已发出的请求不要自动重试。切换账号时撤销当前请求，拿到结果后再次核对所属账号和会话。

## 构建与回退

- macOS：安装两个 Apple Rust 目标后运行 SNAPKIT_UNIVERSAL=1 sh scripts/build-macos.sh；产物在 target/universal/release/SnapKit.app。正式包传入已授权的签名身份并单独完成公证。开发包不具备稳定的跨版本签名授权。
- Windows：在原生 Windows 或交叉环境构建 x64 的两个 exe，在它们所在目录运行 makensis -NOCD 并传入 scripts/windows.nsi 的绝对路径。签名流程应覆盖两个 exe 及安装程序。
- Linux：使用当前仓库复现独立版时，在对应 Debian 架构执行 cargo build --release --locked --features standalone --bins 后运行 sh scripts/package-deb.sh target/release amd64 target 或对应 arm64 命令。安装前检查系统依赖与图形会话。
- 回退：先关闭对应产品和平台的开关，等待当前截图结束，退出公共进程，恢复已验证的旧包，再逐个重新打开开关。不要由某产品的卸载程序去卸载共享服务。保留原始安装包和校验值，未验证的版本不要覆盖生产程序。

## 0.2.0 已有验证结果（开发包）

Linux 两种架构都实际安装了交付目录中的 Debian 包。冷启动每次启动新进程和新 Xvfb 显示器，热启动复用同一个服务，交替确认和取消各 50 次。显示器均为 1920 × 1080。单位为毫秒，统计从 CLI 内部开始到 input_ready 的相对时间；不包含调用方创建 CLI 的时间，也没有以外部录像判定首帧可见。

| Linux 虚拟桌面 | 冷启动成功 / 失败 | 冷 P50 / P95 | 热启动通过 / 失败 | 热 P50 / P95 |
|---|---:|---:|---:|---:|
| ARM64 | 30 / 0 | 55.47 / 88.17 | 100 / 0 | 20.10 / 30.12 |
| x64（ARM 主机上的跨架构容器） | 30 / 0 | 641.99 / 836.40 | 100 / 0 | 24.42 / 30.99 |

每十次的空闲快照中，ARM64 / x64 的截图窗口数均为 0，文件描述符稳定为 15 / 17，线程数为 69 / 70。RSS 分别为 221380–230132 KiB 和 272552–293744 KiB；这不证明无泄漏，也未测独立显存。不能把容器结果直接外推到目标机型。

已在虚拟桌面验证三种交付、文字和图形标注、撤销重做、重名文件保留、取消、CLI 退出后粘贴。另在 ARM64 私有 D-Bus 上用 Node 和 Python 并发验证原连接归属、模拟屏保锁定期间拒绝请求、断连撤销和新请求隔离。模拟屏保不等同 GNOME/KDE 的实际锁屏。

macOS 已校验通用包解压后的双架构和本机临时签名，Metal 合成图测试覆盖输出尺寸、边缘像素、画笔、橡皮和马赛克。Windows 已交叉编译并生成 x64 的当前用户安装包，未执行安装。以下三条 Linux 测试都只在独立虚拟桌面运行，不读取现有桌面：

~~~sh
sh scripts/test-cold-x11.sh /usr/bin/snapkit 30
SNAPKIT_TEST_ROUNDS=100 sh scripts/test-x11.sh /usr/bin/snapkit
# 还需 Node.js、dbus-run-session、python3-dbus、python3-gi 和 x11-utils
sh scripts/test-clients.sh
~~~

## 发布闸门

每个环境单独记录桌面、系统版本、架构、机型、GPU、屏幕与缩放；用相同测试画面对照旧实现。自动化结果不等于真机通过。

| 验收 | 必须补齐的证据 |
|---|---|
| macOS | 固定签名后的首次授权、撤销、升级、全屏 Space、菜单栏、Retina 与混合屏、中文输入法 |
| Windows | x64 安装卸载、签名、同登录管道、混合 DPI、旋转与显示器插拔、受保护画面 |
| Linux | X11 真实窗口管理器、GNOME/KDE Wayland 各自的授权、系统取消、分数缩放和粘贴 |
| 隔离与隐私 | 两个实际宿主同时发起、关闭或换账号、断连、锁屏/解锁、会话切换、无旧帧闪现；不向日志写像素和路径 |
| 异常 | CLI 管道中断、文件重名、磁盘满、权限不足、设备丢失和无 Portal，检查无重复请求、无错误成功、无残留临时文件 |
| 性能 | 各平台 30 次冷启动、100 次热启动；单列失败数。用受控录像、输入回放和宿主单调时钟校对 first_submit 与实际可拖选时刻。另做 100 次确认与取消交替，核对窗口、句柄、显存与内存走势 |

单屏 1080p 热启动 P95 ≤100 ms、双 4K 光标屏 ≤200 ms、单屏冷启动 ≤1000 ms 均是验收目标；不要用单次预热、GPU 上传或 Xvfb 时间替代。
