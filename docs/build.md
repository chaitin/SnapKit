# 构建与验收

在仓库根目录运行。使用支持 Rust 2024 的稳定工具链并保留 Cargo.lock；macOS 需要 Xcode 命令行工具，Linux 需要 pkg-config、libclang、XCB、GBM、Wayland 和 PipeWire 开发库。构建 JS 包还需 Node.js 18+ 和 npm。不要从仓库之外复制历史二进制作为新版本。

## GitHub Actions 与 Releases

[发布工作流](../.github/workflows/release.yml) 在 main 推送或拉取请求时执行基础检查。手动运行可构建全部平台并生成名为 `snapkit-release` 的工作流产物，不创建公开版本。只有推送与 Cargo 和 npm 包版本一致的 `v主版本.次版本.修订号` 标签才会发布。

发布前先确认当前修订通过检查。以 0.3.3 为例，维护者可在对应提交上运行 `git tag v0.3.3`，再单独执行 `git push origin refs/tags/v0.3.3`。不要移动已发布的标签。

macOS 通用模块、Windows x64 模块、Debian 12 x64 和 arm64 模块分别在对应环境构建。聚合任务核对每个模块的版本、接口、源码指纹和文件摘要，打包成一个 npm 压缩包。全部成功后，独立的发布任务才会写入 GitHub Releases。它不会向 npm 或 crates.io 发布，也不会为 Windows 测试程序签名。

在空目录运行 `gh release download v0.3.3 -R chaitin/SnapKit` 后，使用 `sha256sum --check SHA256SUMS`（macOS：`shasum -a 256 -c SHA256SUMS`）核对文件。校验和不能代替平台签名和真机验收。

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
