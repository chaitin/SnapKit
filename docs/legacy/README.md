# 历史独立版资料

保留以下原始路径供历史链接使用。不要把常驻 Agent、IPC、托盘或安装程序当作嵌入式 SDK 的依赖。

- [独立截图方案](../snapkit-design.md)：独立进程方案的历史评审稿。
- [旧版 CLI 接入和验收](../integration.md)：独立版的历史记录，不代表当前 SDK 的验收结论。

独立版显式使用 cargo build --release --locked --features standalone --bins，macOS 需运行 sh scripts/build-macos.sh 生成应用包。新应用请从[接入指南](../library-integration.md)开始。要测试 Windows 单文件程序，请看[构建指南](../build.md)。
