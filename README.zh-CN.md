# Pi Desktop Rust

[English](README.md) · 简体中文

Pi 编程助手的社区桌面客户端，基于 [justhil/pi-app](https://github.com/justhil/pi-app) 移植。界面使用 Rust 和 egui/eframe，每个正在工作的会话都有独立的 Rust 进程。一个会话还在输出时，你可以切换到另一个会话继续工作。桌面端可以直接读取 Pi CLI 在 `~/.pi/agent` 中保存的会话和设置。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="native/qa/results/context-f40965bbc5fb/context-zh-dark.png">
  <img src="native/qa/results/context-f40965bbc5fb/context-zh-light.png" alt="Rust 桌面客户端的中文界面，左侧为项目会话，中间为对话，右侧为上下文面板。" width="100%">
</picture>

## 在 Apple Silicon Mac 上安装

下载 [macOS 安装包](https://github.com/Ricardo-M-L/pi-desktop-rust/releases/download/rust-v0.8.1-preview.2/pi-Desktop-Rust-0.8.1-arm64.dmg)，打开 DMG，将 **pi Desktop** 拖入**应用程序**，然后从应用程序中启动，选择**打开文件夹**。这个预览版已使用 Developer ID 签名并通过 Apple 公证。[发布页](https://github.com/Ricardo-M-L/pi-desktop-rust/releases/tag/rust-v0.8.1-preview.2)还提供 ZIP、SHA-256 校验文件和安装验证报告。

## 从源码构建并打开项目

Apple Silicon Mac 是目前构建验证最充分的平台。先安装 Git、Python 3、带 Cargo 的稳定版 Rust 和 Xcode 命令行工具。构建脚本会拉取固定版本的 Pi 运行时，编译桌面程序和会话进程。

```sh
git clone https://github.com/Ricardo-M-L/pi-desktop-rust.git
cd pi-desktop-rust
python3 native/build.py --app
open "target/release/pi Desktop.app"
```

启动后选择**打开文件夹**，进入自己的项目。如果之前用过 Pi CLI，可以从侧栏打开已有会话。首次使用可以在**设置 → 模型**中配置供应商，再从输入框下方选择模型。选择**设置 → 外观 → 跟随系统**后，已打开的窗口也会随系统切换深浅色。

要从终端打开指定项目，运行 `target/release/pi-desktop --project "/path/to/project"`。想用单独的配置试用，可以用 `--agent-dir` 指定 Pi 数据目录，用 `--data-dir` 指定桌面配置目录。

## 可以用它做什么

- **管理对话** — 查看流式回复，停止生成，排队发送后续提示；也可以重新打开历史会话、创建分支，或回退到较早的一条提示。
- **审查代码** — 查看工作区和暂存区的差异，按代码块暂存修改，把针对某一行的评论带回对话。
- **在项目里工作** — 浏览文件、预览 Markdown 和图片，在对话旁使用分屏终端。macOS 按 ⌘K 打开命令面板，Linux 和 Windows 使用 Ctrl+K。

## 连接安卓手机

让手机和电脑连接同一局域网，在**设置 → 手机连接**中选择电脑的 Wi-Fi 或有线网地址，再启用手机访问。**Pi Remote** 页签生成一次性配对码，供 Android 配套应用扫描。**微信 / 浏览器**页签提供独立的局域网指南码。若微信未能打开，可在手机浏览器中输入页面显示的网址。指南不包含配对凭据。

## 平台验证情况

| 平台 | 已验证的范围 |
| --- | --- |
| macOS Apple Silicon | 已验证原生应用包、真实会话进程及桌面测试。公开预览版已签名并通过 Apple 公证，本地开发构建默认使用临时签名。 |
| Debian Linux | ARM64 和 x86-64 安装包均做过安装测试。构建脚本提供 `--linux-deb` 和 `--linux-appimage`。 |
| Windows x64 | 安装版和便携版已在 Wine 下测试，Windows 和 WSL 真机仍待验证。 |

仓库保留上游 Electron 应用，作为行为对照。扩展兼容性、云模型服务商登录和部分平台集成仍在验证中。详见[功能与平台进度](native/README.md#port-status)和 [Android 配套客户端指南](native/qa/MOBILE.md#rust-android-companion)。

## 测试与性能

确保终端可以运行 Node.js，再从仓库根目录执行 `python3 native/qa/check.py`。脚本会构建桌面程序和会话进程、运行 Rust 测试，并用本地测试服务验证文件读取、会话恢复和 MCP 工具调用。

在 Apple M2 Pro 的一项终端测试中，四个终端会话各输出 4,096 行带 ANSI 控制码的文本。两个客户端交替运行三组，Rust 进程树的物理内存占用中位数为 **211 MiB**，Electron 为 **566 MiB**。在同一个九秒负载下，两者的 CPU 占用分别为单核的 **4.64%** 和 **14.79%**。[测量方法与逐轮数据](native/qa/results/terminal-tabs-49e5fbfe1c8e/resources.json)

## 上游与许可证

桌面端以 [justhil/pi-app 的 3bad5f95 提交](https://github.com/justhil/pi-app/tree/3bad5f9527e94c8b7035b8144e3c5d25b6aff75a)为移植基准，会话进程基于 [lassejlv/pi-rs 的 55983736 提交](https://github.com/lassejlv/pi-rs/tree/55983736a80235036c468132db99dfee40426c34)构建。仓库保留上游版权声明及 [MIT 许可证](LICENSE)。
