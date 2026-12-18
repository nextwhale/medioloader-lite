# MedioLoader Lite

**一个免费、开源的桌面「下载浏览器」：3 个站点免费下载，视频最高 720P。**

MedioLoader Lite 是一个可以下载视频的浏览器。打开 YouTube、TikTok 或 X（Twitter）上的单条视频，点
「媒体资源」，选一个不超过 720P 的清晰度，文件就落到本地。它用 Rust 和
[Native Shell](https://nsh.dev) 写成，没有后端，也不向任何地方上传数据。

它**不**下载播放列表、频道、主页、合集或专辑，**不**录制直播，也**从不**转码。Instagram、Twitch、Vimeo、
Reddit 以及其它 2000+ 站点、更高分辨率和批量下载都属于
[**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite)。

**其它语言：** [English](README.md) · [简体中文](README_zh.md) · [Français](README_fr.md) ·
[Português](README_pt.md) · [Español](README_es.md) · [日本語](README_ja.md) · [한국어](README_ko.md) ·
[العربية](README_ar.md) · [हिन्दी](README_hi.md) · [Tiếng Việt](README_vn.md) · [Bahasa Indonesia](README_id.md)

![新标签页：YouTube、TikTok、X 三个免费站点，带锁的专业版站点，以及三步引导](docs/images/main-zh.png)

![内置浏览器里播放视频，同时下载列表里跑着这条免费的 720P 下载](docs/images/download-zh.png)

## 下载

到[最新 Release](https://github.com/nextwhale/medioloader-lite/releases/latest)按平台和架构取文件：

| 平台 | 架构 | 文件 |
| --- | --- | --- |
| macOS 14+ | Apple 芯片（arm64） | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| macOS 14+ | Intel（x86_64） | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| Windows 10/11 | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| Linux | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

两个 macOS 包是**故意分开**的：按「苹果菜单 → 关于本机」里的芯片类型选。macOS 请从 `.dmg` 装，里面带了首次
打开的引导。

## 首次打开

这些构建没有做苹果公证，也没有购买 Windows 代码签名证书，所以第一次打开时系统会提示。它不是病毒：本应用和
随包每个程序的来源都列在 Release 页面里。

- **macOS**：打开 `.dmg`，把 **MedioLoader Lite** 拖进**应用程序**，然后**右键 → 打开**，在弹窗里再点
  **打开**。若提示「已损坏」，到**系统设置 → 隐私与安全性 → 仍要打开**放行。
- **Windows**：解压后运行 `MedioLoaderLite.exe`；SmartScreen 提示时点**更多信息 → 仍要运行**。
- **Linux**：解压后运行 `MedioLoader Lite/MedioLoaderLite`。

## 支持的站点

免费下载恰好是这 3 个站点，最高 720P；更高分辨率和其它站点都归 MedioLoader Pro。

| 站点 | 什么算「一条视频」 |
| --- | --- |
| YouTube | watch 页、`youtu.be` 短链、Shorts、embed、`/live/` 页或 YouTube Music 的 watch 页 |
| TikTok | 单条 `/@user/video/<id>` 帖子 |
| X（Twitter） | 单条带视频的 `/status/<id>` 帖子 |

## 系统要求

| 平台 | 最低要求 |
| --- | --- |
| macOS | 14（Sonoma）或更新，Apple 芯片或 Intel（选对应构建） |
| Windows | Windows 10 1809+ 或 Windows 11，x86_64，需要 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | x86_64、glibc 2.39+、GTK 4.14+、WebKitGTK 6.0 与 GStreamer 1.14+（best-effort 构建） |

## 隐私

- 没有服务器、没有账号、没有遥测。应用不上传关于你的任何信息。
- 设置、下载队列、导入的 cookie 和日志都留在平台的应用数据目录：`~/Library/Application Support/Medioloader-lite`（macOS）、
  `%APPDATA%\Medioloader-lite`（Windows）、`$XDG_DATA_HOME/Medioloader-lite` 或
  `~/.local/share/Medioloader-lite`（Linux）。旧版本的 `com.medioloader.lite` 目录会在下次启动时整体搬过来；
  专业版的 `MedioLoader` 目录本应用不读不写。
- 下载完成的文件只去一个固定目录：`~/Downloads/MedioLoader Lite/`（Windows 为
  `%USERPROFILE%\Downloads\MedioLoader Lite\`）。**设置 → 下载 → 打开下载目录**可以直接过去。
- 内置浏览器以未登录状态浏览。页面需要登录时，媒体面板可提供从浏览器（或 `cookies.txt` 文件）导入 cookie，
  只用于下载，并可再清除该登录态。
- 应用只向你访问的站点、GitHub（应用与组件更新）以及点击推荐链接时的 Pro 官网发请求。外链带 UTM 参数；
  应用本身不上报任何东西。
- 内置浏览器会像普通浏览器一样保留站点数据（cookie、localStorage）。

## 许可

MedioLoader Lite 以 **GNU 通用公共许可证第 3 版（GPL-3.0）** 发布；见 `LICENSE` 与 `NOTICE`。

应用随包分发三个以子进程方式运行的独立程序——媒体解析库（yt-dlp）、脚本引擎（quickjs-ng）和合并工具
（FFmpeg）。它们是聚合分发：本应用既不链接也不内嵌它们，每个程序保留自己的许可。`THIRD_PARTY_LICENSES.md`
逐项列出上游仓库、Release tag、资产名、SHA-256 与许可全文。FFmpeg 是 GPL 授权的静态构建，解析库内含 GPL
组件；`NOTICE` 依据 GPLv3 §6(b) 给出对应源码的书面提供承诺，每个发布压缩包都在 `vendor/yt-dlp-<tag>.tar.gz`
中带有解析库自身的源码，与 `vendor/gpl-3.0.txt` 放在一起。

## 从源码构建

需要 **Rust 1.97+** 和 **nsh 0.9.x**（`nsh.json` 里钉的是 `>=0.9, <0.10`）：

```sh
curl -fsSL https://nsh.dev/install.sh | sh          # macOS 与 Linux
irm https://nsh.dev/install.ps1 | iex               # Windows（PowerShell）

git clone https://github.com/nextwhale/medioloader-lite.git
cd medioloader-lite
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux，arm64|x86_64
nsh run
```

Linux 构建前先装 GTK 4 / WebKitGTK 6.0 的开发包（Ubuntu 24.04：
`sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang`）。测试：`cargo test` 与
`nsh test`。按 CI 的方式打包：
`bash scripts/fetch-components.sh --os macos --arch arm64 && nsh package --target macos --arch arm64 -o dist`。

## 参与贡献

问题与 PR 欢迎发到 [github.com/nextwhale/medioloader-lite](https://github.com/nextwhale/medioloader-lite)；
提交前请先读 `CONTRIBUTING.md`。
