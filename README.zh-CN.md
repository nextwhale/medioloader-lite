# MedioLoader Lite

**一个免费、开源的桌面「下载浏览器」：3 个站点免费下载，视频最高 720P。**

MedioLoader Lite 是一个可以下载视频的浏览器。打开 YouTube、TikTok 或 X（Twitter）上的单条视频，点
「媒体资源」，选一个不超过 720P 的清晰度，文件就落到本地。它用 Rust 和
[Native Shell](https://nsh.dev) 写成，没有后端，也不向任何地方上传数据。

它**不**下载播放列表、频道、主页、话题页、合集或专辑，**不**录制直播，也**从不**转码。Instagram、Twitch、
Vimeo、Reddit 以及其它视频站点会显示一张 [**MedioLoader Pro**](https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=readme&utm_campaign=oss-lite)
的推荐卡——那是支持 2000+ 站点、更高分辨率、批量下载和转码的商业版。

[下载](#下载) · [首次打开](#首次打开) · [支持什么](#支持什么) · [系统要求](#系统要求) · [隐私](#隐私) ·
[从源码构建](#从源码构建) · [English](README.md)

新标签页：3 个免费下载的站点、带 🔒 的专业版站点，以及三步引导。

![MedioLoader Lite 的新标签页：YouTube、TikTok、X 三个免费站点，Instagram、Twitch、Vimeo 与「更多网站 2000+」带锁，
下方是三步引导](docs/images/main-zh.png)

内置浏览器里播放视频，同时下载列表里跑着这条免费的 720P 下载。

![X 的视频页正在播放，下载列表显示这条 720P 下载已完成 35%：44.2 MB / 约 127 MB，带速度与分片数](docs/images/download-zh.png)

## 下载

到[最新 Release](https://github.com/nextwhale/medioloader-opensource/releases/latest)按平台和架构取文件：

| 平台 | 架构 | 文件 |
| --- | --- | --- |
| [macOS 14+](https://github.com/nextwhale/medioloader-opensource/releases/latest) | Apple 芯片（arm64） | `MedioLoaderLite-<version>-macos-aarch64.dmg` |
| [macOS 14+](https://github.com/nextwhale/medioloader-opensource/releases/latest) | Intel（x86_64） | `MedioLoaderLite-<version>-macos-x86_64.dmg` |
| [Windows 10/11](https://github.com/nextwhale/medioloader-opensource/releases/latest) | x86_64 | `MedioLoaderLite-<version>-windows-x86_64.zip` |
| [Linux](https://github.com/nextwhale/medioloader-opensource/releases/latest) | x86_64 | `MedioLoaderLite-<version>-linux-x86_64.tar.gz` |

两个 macOS 包是**故意分开**的：Apple 芯片包不能在 Intel Mac 上运行，Intel 包也不能在 Apple 芯片上运行。
按「苹果菜单 → 关于本机」里的芯片类型选。

**macOS 请从 `.dmg` 安装**：它是给人手动装的那份，里面也带了下面这份首次打开的引导；`.tar.gz` 与 `.zip`
是应用内更新器自己下载用的包。

## 首次打开

这些构建没有做苹果公证，也没有购买 Windows 代码签名证书，所以第一次打开时系统会提示。它不是病毒：本应用
和随包每个程序的来源都列在 Release 页面里。

**macOS**

1. 打开下载的 `.dmg`（里面就有一张`如何打开.txt`，写的就是下面这几步），把 **MedioLoader Lite** 拖进
   **应用程序**，再从那里打开。
2. **右键**（或按住 Control 点按）**MedioLoader Lite**，选择**打开**。
3. 在弹出的窗口里再点**打开**。之后正常双击即可打开。

如果 macOS 仍然不让打开：打开**系统设置 → 隐私与安全性**，向下找到**安全性**一栏，点**仍要打开**，再打开应用。

如果看到的是**「已损坏」**而不是「无法打开」，说明这台机器的 Gatekeeper 策略更严格，右键"打开"也过不去这一屏。
请把你的 macOS 版本和这条提示的截图发到
[issue](https://github.com/nextwhale/medioloader-opensource/issues)；我们正在评估付费公证。

**Windows**

解压压缩包，打开文件夹，运行 `MedioLoaderLite.exe`。SmartScreen 提示「Windows 已保护你的电脑」时，点
**更多信息**，再点**仍要运行**。

**Linux**

解压压缩包，运行里面的 `MedioLoader Lite/MedioLoaderLite`。

## 支持什么

免费下载的白名单恰好是这 3 个站点，且免费档位到 720P 为止——更高分辨率的行会以灰色 + 🔒 留在列表里，
由 MedioLoader Pro 下载：

| 站点 | 免费下载 | 什么算「一条视频」 |
| --- | --- | --- |
| YouTube | ✅ 720P 及以下 | watch 页、`youtu.be` 短链、Shorts、embed、`/live/` 页、YouTube Music 的 watch 页 |
| TikTok | ✅ 720P 及以下 | 单条 `/@user/video/<id>` 帖子 |
| X（Twitter） | ✅ 720P 及以下 | 单条带视频的 `/status/<id>` 帖子 |

Instagram、Twitch、Vimeo、Reddit（新标签页的 tile 上带 🔒）以及其它所有站点都仅专业版支持：访问这些站点
时，浮窗显示一张「仅专业版支持」的推荐卡，指向 MedioLoader Pro（2000+ 站点）。

其余都不在范围内：播放列表、频道、主页、话题、专辑、合集、系列剧、直播、付费或 DRM 内容，以及
任何不是单条媒体的东西。那些是 MedioLoader Pro 覆盖的部分。

## 不做什么

- **不批量下载。** 没有播放列表、频道、用户主页、话题、专辑、合集或「全部下载」。
- **不录直播。** Twitch 频道页、YouTube 直播等都不是下载目标。
- **不转码。** 没有「MP4 兼容」步骤，不 remux、不重编码。下载到的 `.webm` / `.mkv` 如果系统播放器打不开，
  请用 VLC 播放；转码是 MedioLoader Pro 的功能。
- **不支持其它站点，也不免费下载 720P 以上。** 上面 3 个就是免费完整清单；Instagram、Twitch、Vimeo、
  Reddit、更高分辨率与 2000+ 其它站点由 MedioLoader Pro 支持。
- **内置浏览器不登录。** 它始终以未登录状态浏览。遇到需要登录的页面时，媒体面板会提供从 Chrome、Edge、Brave、Chromium 或
  Safari 导入 cookie（也可以手动选一个 `cookies.txt`），并且可以再从这里清除该登录态。登录态只用于下载，不用于浏览。
- **没有埋点。** 见[隐私](#隐私)。

## 系统要求

| 平台 | 最低要求 |
| --- | --- |
| macOS | **macOS 14（Sonoma）** 或更新，Apple 芯片或 Intel（选对应构建） |
| Windows | **Windows 10 1809** 或更新，或 Windows 11，x86_64；需要 **[WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)**（Windows 11 自带，Windows 10 由较新的 Edge 安装） |
| Linux | x86_64，**glibc 2.39** 或更新（Ubuntu 24.04 及以后），**GTK 4.14+**、**WebKitGTK 6.0** 和 **GStreamer 1.14+**（含常用的音视频插件） |

Windows 上没有 WebView2 时，应用会打开一个链接到微软安装器的页面，而不是浏览器。Linux 低于 GTK 4.14 /
WebKitGTK 6.0 时窗口里没有页面；Linux 构建是 best-effort（见 `docs/superpowers/notes/spike-results.md`）。

## 隐私

- 没有服务器、没有账号、没有遥测、没有分析。应用不上传关于你的任何信息。
- 设置、下载队列、导入的 cookie 和日志都留在平台的应用数据目录：
  `~/Library/Application Support/com.medioloader.lite`（macOS）、`%APPDATA%\com.medioloader.lite`（Windows）、
  `$XDG_DATA_HOME/com.medioloader.lite` 或 `~/.local/share/com.medioloader.lite`（Linux）。
- 下载完成的文件只去一个固定目录：系统「下载」下的 `MedioLoader Lite/`（首次使用时创建）。本版本没有"改目录"这一项设置,所以任何页面、文件或导入操作都改不了文件落点;设置 → 下载 里的**打开下载目录**可以直接过去,之后想挪位置由你的文件管理器决定。
- 应用只向你访问的站点、GitHub（应用与组件更新）以及你点击推荐链接时的 MedioLoader Pro 官网发请求。
  外链带 UTM 参数；推荐效果只在官网自己的访问分析里统计，应用本身不上报任何东西。
- 内置浏览器会像普通浏览器一样保留站点数据（cookie、localStorage）。应用无法清除它，设置里的
  **释放空间** 也刻意不碰它：只清本应用的缓存、旧日志和残留的半截下载。

## 许可与第三方组件

MedioLoader Lite 自己的代码是 **Apache-2.0**；见 `LICENSE` 与 `NOTICE`。

应用随包分发三个以子进程方式运行的独立程序：媒体解析库、脚本引擎、合并工具。它们是聚合分发——本应用不链接、
不修改、不内嵌它们。每个程序保留自己的许可，`THIRD_PARTY_LICENSES.md`（由 `scripts/fetch-components.sh`
生成）逐项列出上游仓库、Release tag、资产名、SHA-256、许可全文和获取对应源码的位置：

- 媒体解析库的官方单文件可执行程序是 PyInstaller 构建，内含 GPLv3+ 代码（其自身源码是 Unlicense）；
- 脚本引擎是 MIT；
- 合并工具是 GPL 授权的静态构建；对应源码按 GPLv3 §6(b) 在 `NOTICE` 里给出书面提供承诺，二进制自报的版本
  与构建配置记在 `THIRD_PARTY_LICENSES.md`。

该承诺是：每个版本发布后至少三年内，收到该版本的人都可以在
<https://github.com/nextwhale/medioloader-opensource/issues> 索取合并工具二进制的源码，以及解析库可执行文件
里未随包提供的 GPL 组件的源码，只收执行源码分发本身的成本价。

每个发布压缩包都带有解析库自身的源码 `vendor/yt-dlp-<tag>.tar.gz`，与 `vendor/gpl-3.0.txt` 及上述
许可文件放在一起。缺少这些文件、或包内源码与它自己通知里记录的 SHA-256 不符时，`scripts/check-artifacts.sh`
会拒绝发布，并会复核包里的 `ffmpeg` 自报版本与抓取时记录的版本一致。不内置 `ffprobe`。

## MedioLoader Pro

MedioLoader Pro 是商业桌面版：支持 1000+ 站点的 m3u8 / mp4 嗅探与批量下载，并支持系统播放器打不开的格式的
转码。其它站点上的推荐卡、新标签页和「关于」页会链接过去。它的站点清单属于 Pro 产品，不在本仓库里。

## 从源码构建

需要 **Rust 1.97 或更新** 和 **nsh 0.9.x**（`nsh.json` 里钉的是 `nsh >=0.9, <0.10`）。安装 nsh：

```sh
# macOS 与 Linux
curl -fsSL https://nsh.dev/install.sh | sh

# Windows（PowerShell）
irm https://nsh.dev/install.ps1 | iex
```

Linux 构建前先装 GTK 4 与 WebKitGTK 6.0 的开发包（以 Ubuntu 24.04 为例）：

```sh
sudo apt-get install libgtk-4-dev libwebkitgtk-6.0-dev pkg-config clang
```

然后抓取内置组件并运行：

```sh
git clone https://github.com/nextwhale/medioloader-opensource.git
cd medioloader-opensource
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux，arm64|x86_64
nsh run
```

`scripts/fetch-components.sh` 会把对应目标的三件套下载到 `build/bin/`，校验 SHA-256，并重新生成
`THIRD_PARTY_LICENSES.md` 与 `src/components_gen.rs`。要打另一个 macOS 架构，换 `--arch` 再跑一次。

测试：

```sh
cargo test        # Rust 单元与集成测试
nsh test          # 无头应用测试（App.test.tsx，如果有）
```

按 CI 的方式打包：

```sh
bash scripts/fetch-components.sh --os macos --arch arm64
nsh package --target macos --arch arm64 -o dist
```

发布工作流（`.github/workflows/release.yml`）先跑 `cargo fmt --check`、`cargo clippy --all-targets -- -D
warnings`、`cargo test` 与 `nsh check`，并断言装上的 nsh 就是 `NSH_VERSION`、且在 `nsh.json` 的范围
内；然后把组件、解析库的对应源码与许可文件放进安装包、重签 macOS 应用、生成压缩包与更新清单，并用
`scripts/check-artifacts.sh` 检查每个资产。

## 项目结构

```
src/            Rust 应用：浏览器外壳、媒体面板、下载队列、设置
locales/        en.yml 与 zh-CN.yml，通过 t! 加载
assets/         图标与公开的推荐卡 deny 列表
scripts/        组件抓取与发布产物检查
.github/        发布工作流
docs/           设计文档、实现计划、spike 结果
```

## 参与贡献

问题反馈：
[github.com/nextwhale/medioloader-opensource/issues](https://github.com/nextwhale/medioloader-opensource/issues)。
提交改动前请读 `CONTRIBUTING.md`：里面有开发环境、界面规则和发布签名密钥的说明。
