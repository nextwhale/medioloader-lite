# 鸿蒙（HarmonyOS / OpenHarmony）桌面版可行性

状态只写实际观察到的东西，取值同 `spike-results.md`：**已验证** / **未验证** / **不适用**。

记录于 2026-12-14，nsh 0.9.0（`24aaed6`），Intel Mac / macOS 14，本机没有 OpenHarmony SDK 与 DevEco Studio。

## 结论

**这一版不出鸿蒙包。** 界面层是够得着的（社区平台 `nsh-platform-harmonyos` 提供 `harmonyos` target，支持
Rust 应用、ArkWeb 网页视图、2in1/PC 多窗口与托盘），但这个产品的本体是「把媒体解析器、脚本引擎、合并器
当子进程跑起来」，这三样在鸿蒙上没有可用的构建，鸿蒙的应用沙箱也不允许执行随包的可执行文件。缺任何一条，
装上去也下载不了东西，那就不是一个「下载浏览器」。

## 证据

| # | 项 | 状态 | 证据 | 结论 |
| --- | --- | --- | --- | --- |
| H1 | nsh 自带的 target 里有没有鸿蒙 | 已验证 | `nsh package --help` 的 `--target` 取值只有 `ios`、`ios-simulator`、`android`、`linux`、`macos`、`windows`、`web`、`tui`；`nsh component list` 只有 `android`、`ios`、`web`、`gpui`、`tui` | 官方没有鸿蒙后端，必须走平台扩展 |
| H2 | 平台扩展能不能覆盖本产品需要的东西 | 已验证 | nsh.dev《Building a platform》：外部平台以 `nsh-platform-<name>` 可执行文件的形式接 `nsh package/run/test --target <name>`；Rust 应用由 `$NSH build` 生成 `nsh_rust_app`，平台 runner 一行 `app!(app_ui_sets(), root())` 接上。`huacnlee/nsh-platform-harmonyos` README 的 Status 一节写明支持 Rust 应用（`nsh.json` 的 `rust` + `root`，正是本仓库的形态）、web views（ArkWeb）、video、`2in1`/PC 的多窗口/菜单/托盘 | UI 壳可行：本应用是 Rust + `root`，且核心控件（网页视图、滚动、输入、弹层）都在后端覆盖范围内 |
| H3 | CPU 架构 | 已验证 | 平台 README：`rustup target add aarch64-unknown-linux-ohos`，`--arch arm64\|armv7a\|x86_64`（`package` 默认 arm64，另两个主要给模拟器）；HarmonyOS NEXT 与 OpenHarmony 共用 ArkUI C API / N-API / NDK / `aarch64-unknown-linux-ohos` ABI | 真机就是 ARMv8-A 64 位（arm64 / aarch64）；x86_64 是模拟器与少数设备，不是发布目标 |
| H4 | 平台在 nsh 0.9 上能不能装 | 已验证 | `nsh add github:huacnlee/nsh-platform-harmonyos` 解析并安装的是 **v0.8.1**；crates.io 上该 crate 只有 0.1.0 / 0.7.0 / 0.8.0 / 0.8.1，且 0.8.1 的依赖是 `nsh-core ^0.8`、`nsh-base ^0.8`、`nsh-bundler ^0.8`；仓库 `main` 分支的 `Cargo.toml` 是 `version = "0.9.0"`，README 说「builds against NSH's released `0.9` crates」 | 对齐 nsh 0.9 的那版还没发 crates.io，也没打 tag。要接只能钉 `main`（未发布、未打 tag 的提交），本仓库的发布流程不接受这种依赖 |
| H5 | 本机能不能构建 | 已验证 | `rustup target list --installed` 里已有 `aarch64-unknown-linux-ohos`；但 `/Applications` 下没有 DevEco Studio，`OHOS_NDK_HOME` / `OHOS_BASE_SDK_HOME` / `DEVECO_STUDIO_HOME` 全空，`hdc`、`hvigorw`、`ohpm` 都不在 PATH。`nsh package --target harmonyos --no-hap` 跑了 20 分钟仍停在「Building platform harmonyos (nsh-platform-harmonyos v0.8.1)」，没进到 OHOS 原生库那一步 | 平台 CLI 本身要先从源码编译 nsh 0.8 全家桶（很慢）；真到 OHOS 那一步还需要 OpenHarmony NDK（API 20+）与 DevEco/hvigor 才能出 `.so` 和 HAP |
| H6 | 随包的三个子进程 | 不适用（阻塞） | `src/components.rs` 把组件装到 `data_dir()/bin/` 再执行；`THIRD_PARTY_LICENSES.md` 记录媒体解析器是上游官方单文件可执行程序（PyInstaller 打包） | PyInstaller 不支持 OHOS，上游没有鸿蒙产物；ffmpeg 的静态构建同样只有 Linux/macOS/Windows；quickjs 是纯 C，可用 NDK 交叉编译。三个里两个直接没有 |
| H7 | 沙箱能不能执行随包 ELF | 未验证 | 平台 README 结尾提醒「Apps that deliver modules at run time: check AppGallery's review rules on code delivered after installation」 | 鸿蒙对「运行随包/后交付的原生代码」是审核红线，且 HAP 的 `libs/arm64-v8a` 是给 `dlopen` 的 `.so`，不是拿来 `exec` 的。要真做，先拿一台鸿蒙设备验证 `exec` 是否被允许，再谈产品形态 |
| H8 | 下载目录 | 不适用（阻塞） | `src/ui/settings.rs` 的 `download_dir_with(xdg, home)`：先取 XDG 的 downloads 目录，退到 `$HOME/Downloads`；README 承诺文件固定落在 `<系统下载>/MedioLoader Lite` | 鸿蒙应用沙箱没有「系统下载」这个概念，对外可见的文件要走鸿蒙自己的 fileManager/媒体库接口（平台侧的 `fileManagerService` 在 `--runtime-os openharmony` 下还是 `Unsupported*Provider`）。这条得改代码，不是配置 |
| H9 | 自动更新 | 不适用（阻塞） | `nsh.json` `"features": ["updater"]`，`src/updater.rs` 从 GitHub Releases 读 `latest.json` 并替换自身 | 鸿蒙应用只能经 AppGallery 更新，内置更新器在这个平台上是死代码，且与商店规则冲突 |
| H10 | CI 能不能出 HAP | 不适用（阻塞） | `actions/runner-images` 只提供 macOS / Windows / Ubuntu 镜像，没有 OpenHarmony SDK；HAP 还要签名（DevEco 的 debug 证书或 AGC 的发布证书） | 需要自建 runner（装 DevEco 命令行工具 + NDK + 密钥），或把鸿蒙包做成手动出包、不进 release 批次 |

## 真要往下做，顺序是

1. 先解决「没有解析器」这件事：要么上游出鸿蒙构建，要么把解析换成能在 OHOS 进程内跑的实现。这一步不做完，
   后面全是白搭。
2. 拿一台鸿蒙设备验证 H7（能否 `exec` 随包二进制）。
3. 等平台发布了 nsh 0.9 对应的版本（`nsh-platform-harmonyos` 0.9.x 上 crates.io 或打 tag），再
   `nsh add nsh-platform-harmonyos`。
4. 代码侧要改的：H8 的下载目录、H9 的更新器开关、`src/ui/shell.rs` 的 `panels_overlay()`（OHOS 目前会落到
   「覆盖」那一支，需要真机确认层级），以及 `scripts/fetch-components.sh` 的 `--os` 取值。
5. 出包：`OHOS_NDK_HOME=… nsh package --target harmonyos --runtime-os harmonyos`，DevEco 里过一次签名，
   `nsh run --target harmonyos` 装到设备。
