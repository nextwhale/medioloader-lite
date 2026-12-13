# MedioLoader Lite（开源版）实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 造一个 Rust + Native Shell 的桌面"下载浏览器"：在 7 个白名单站点上下到单条视频，其它站点命中媒体时弹出专业版推荐卡。

**Architecture:** 全 Rust 的 nsh 应用（无 QuickJS、无产品 TSX）：`web_view()` 当标签页，工具栏/浮窗/侧栏全是 nsh 原生视图；下载与元数据解析一律 fork 内置的 `yt-dlp` 子进程（配内置 `qjs` 引擎与 `ffmpeg`），所有状态落在 `data_dir()` 的 JSON 文件里；组件更新与应用自更新都只读 GitHub Releases，没有后端。

**Tech Stack:** Rust 2021、Native Shell（nsh）0.9.x（`nsh-core` / `nsh-base`）、serde + serde_json、`psl`（eTLD+1）、`sha2`、`md5`、rust-i18n（`locales/`）、GitHub Actions。

**Spec:** `docs/superpowers/specs/2026-12-12-medioloader-opensource-design.md`（本计划按它的节号引用，执行时两份一起读）

---

## Global Constraints

- 技术栈：Rust + nsh，`nsh init --template rust` 的全 Rust 模板；**不引入 QuickJS、不写产品 TSX**（spec §3.1）。
- `nsh.json` 固定值：`"name": "MedioLoader Lite"`、`"id": "com.medioloader.lite"`、`"nsh": ">=0.9, <0.10"`、`"singleInstance": true`、`"appearance": "system"`、`"updater": { "github": "nextwhale/medioloader-opensource" }`、`"root": "App"`（spec §17、§5.1、§10）。
- 平台下限：macOS 14+、Windows 10 1809+（需 WebView2 Runtime）、Linux 运行时需 GTK 4.14 + WebKitGTK 6.0；**macOS 分别打 `arm64` 与 `x86_64`，不打 universal**（spec §3.2、§13.1）。
- 白名单只有 7 站：**YouTube、TikTok、X（Twitter）、Instagram、Twitch、Vimeo、Reddit**；其它站一律不下载（spec §7.1）。
- **所有 yt-dlp 调用必须带 `--no-playlist`**；永不解析播放列表 / 频道 / 主页 / 合集 / tag / 直播（spec §7.1 硬边界）。
- **`--no-playlist` 之外一律再带 `--playlist-items 1`**：Vimeo 的 `/album|showcase/<id>`、Reddit 图集帖、Instagram `/p/<code>` 轮播这三类抽取器完全不读 `noplaylist`（`yt_dlp/extractor/vimeo.py:1447,1527`、`reddit.py:371-391`、`instagram.py:208-221`），只靠 `--no-playlist` 会把合集整批拉走；`-J` 顶层若是 `type:"playlist"` 或有 `entries`，一律按"不是单条资源"处理（Task 6 的 `SniffError::NotASingleVideo`、Task 8 的 argv、Task 10 的结果校验都要遵守）。
- **不做任何转码**：没有 `mp4Compatibility` 设置项、没有 `Converting` 状态、不传 `--embed-subs`（spec §7.3）。
- 内置组件与上游：媒体解析库 = `yt-dlp/yt-dlp-nightly-builds`（默认通道，可切 `yt-dlp/yt-dlp` stable）；脚本引擎 = `quickjs-ng/quickjs`；合并工具 = `eugeneware/ffmpeg-static`。**不用无后缀的 `yt-dlp` 资产**（zipimport 版需要 Python）；**不内置 ffprobe**（spec §9）。
- 引擎调用形式恒为 `--js-runtimes quickjs:<data_dir>/bin/qjs`（Windows 下 `qjs.exe`）（spec §3.5、§7.2）。
- 界面上**不得出现** `yt-dlp` / `ffmpeg` / `qjs` / `deno` 字样，一律"媒体解析库 / 合并工具 / 脚本引擎"（spec §7.2）。
- 无后端、无埋点、零数据上送；对外链接只带 UTM（spec §8.4）。常量单点：`PRO_SITE_URL = https://www.medioloader-pro.com/`（占位待换）、`SITES_CLAIM = "1000"`（spec §17.2、§8.2）。
- 所有面向用户的字符串走 `t!`，**包括后台线程产生的错误文本**；颜色只用 `AdaptiveColor::rgb(light, dark)` 或 theme token，间距只用 4 的倍数，不自带字体（spec §11、§5）。
- 下载队列：并发 3、重试上限 3、进度推送 250ms 合并、去重键 `md5(page_url + "::" + format_id)` + `小写文件名 + 来源域`（spec §7.5）。
- 每个任务收尾再跑一次 `cargo clippy --all-targets`：**本任务改过的文件必须 0 告警**（他人文件的既有告警不要顺手改）。`rustfmt --edition 2024 --check` 同样只要求本任务的新文件干净。
- 每个任务结束时 `cargo test` 全绿并提交一次；纯逻辑用 `cargo test`，真 UI 用 nsh 的 headless 测试（同一 `cargo test` 入口）。
- **提交只用显式 pathspec**（`git commit --only <文件…>` 或 `git add <显式文件…>`，工作目录就是 `medioloader-opensource/`）。**绝不 `git add -A` / `git add .` / 裸 `git commit`** —— 仓库根的工作树里有其它进行中的改动（`medioloader-desktop/` 若干文件），不能被扫进提交。
- 工具链：`nsh` 装在 `~/.local/bin/nsh`（当前 0.9.0），跑任何 nsh 命令前先 `export PATH="$HOME/.local/bin:$PATH"`；`cargo` 是 huacnlee/cargo（nsh 官方推荐的那支）；开发机是 **Intel x86_64 macOS 14**。
- **nsh 0.9 实测约定（Task 1 踩出来的，后续任务照做）**：
  - `WindowAttributes` / `TitleBarOptions` 是 `#[non_exhaustive]` → 只能 `TitleBarOptions::default()` + 逐字段赋值，再 `app_window().attributes(..)`；计划里凡出现 `current_window().set(TitleBarOptions { .. })` 字面量写法都按此改（否则 E0639）。
  - `#[component]` 的函数名必须 UpperCamelCase（小写会 E0428 + 非驼峰警告）；组件函数不能直接当 `.content(fn)` 传（`content` 要 `impl Fn()`），要写闭包。
  - 模板是 `edition = "2024"`（Tech Stack 里写的 2021 以模板为准，不要改）。
  - `cfg::PRO_SITE_URL` **无尾斜杠** → 所有外链写成 `format!("{PRO_SITE_URL}/?utm_…")`。
  - 新模块先 `pub mod xxx;` 接线，再写测试：**接线后让测试引用尚不存在的函数/类型**（编译失败或断言失败）才算真红；只加文件不接线时 `cargo test` 是 `running 0 tests` 的假绿。
  - 提交一律用显式 pathspec：`git commit --only <本任务的文件> -m …`。裸 `git commit` 会把别人已暂存的 `medioloader-desktop/` 删除写进历史（Task 2 已踩过一次，靠 `git reset --soft HEAD^` 回退）。**各任务末尾代码块里残留的 `git add -A && git commit` 一律视为笔误**，以本条为准（Task 2 评审专门点了这一条冲突）。
  - `t!` 的键表来自 `.nsh/rust/translations.json`，只在 `nsh check/build/run` 之后存在 → Task 19 的双语奇偶校验测试直接读 `locales/*.yml`，不要依赖 `available_locales()`。
  - `src/main.rs` 的 `app_id` 必须与 `nsh.json` 的 `id` 一致（否则 `data_dir()` 落错目录）。
- **上游 `vcodec` 拼写不统一，判断分两种口径**（Task 8 复核 + 源码核查）：YouTube 是带 profile 的 `avc1.4d4015` / `vp09.00.10.08` / `av01.0.17M.08`；**TikTok 抽取出字面量 `h264`**（`extractor/tiktok.py:465,474,570`）；HEVC 分 `hvc1` 与 `hev1`（QuickTime 只认 `hvc1`，我们不 remux）；`avc3` 只出现在 HLS 清单（`utils/_utils.py:3069 parse_codecs`）。因此：
  - **家族归一只有一份**：`sniff::vcodec_family`（`avc1|avc3|h264→avc`、`hvc1|hev1|hvc3|hev2→hevc`、`vp09→vp9`、`av01→av1`），Task 11/15 判"能否直接播"必须复用它，**不得各写一张表**。
  - **但 `download/args.rs` 的 `is_avc1` 故意更窄**：高度选择器只能命名 `avc1.*`，所以 `h264`/`avc3` 行必须按 id 钉死。**Task 11 不许把 `is_avc1` "顺手统一"成家族检查**——那会重新引入"换个编码还宣称是 H.264"的行为。
  - `hvc1` 与 `hev1` 在"能否播"这一层要再细分（家族归一把它们合并了），Task 11 自己加一层并给测试。
- **变异取证一律在临时副本里做，不许在共享工作树原地改再还原**：多个 agent 同时在写，别人可能正好读到你植入的变异（已发生一次：T13 在共享树上把 `consume_badge` 改成写 `promo_seen`，T14 在那 60 秒窗口读到并报了一条假缺陷）。用 `/tmp` 影子副本或 `git worktree`，还原后 `cmp` 一遍。
- **共享工作树里禁止任何改 HEAD 的命令**（`git checkout <commit>`、`git switch`、`git restore --source`、`git reset`、`git stash`）：多 agent 并发时，detached HEAD 窗口里别人产生的提交会挂在匿名 HEAD 上、从分支里消失。已发生一次误操作（无损失，纯属 `dev` 恰好指在同一提交）。要历史版本一律 `git archive <sha> | tar -x -C /tmp/xxx` 或 `git worktree add /tmp/wt <sha>`。
- **`Scroll` 的高度要显式给**（做法约束，**不是可证不变量**）：Task 15 在真机浮层面板上实测到"无确定高度的 `scroll()` 测量为 0、首轮只剩头行"，所以面板/侧栏/设置这类容器**必须给确定高度或按内容估算后封顶**（浮层按窗口高 62%、挤压档按整列）。但 Task 14 给了反证：新标签页里去掉 `flex_1().min_h(0)` 的变异在 headless 下**仍然通过** —— 这条**没有测试能钉住**，只能靠真机截图复核（已列进 Task 21）。谁也别把它写成"有测试保护"。
- **nsh 0.9 的"引擎线程 + 首帧之前"清单（三条实测结论合并，后续改动别忘）**：
  - `run_on_main_thread` / `element::spawn` / `set_interval` / `set_timeout` / 任何 `Signal` **只能在引擎线程**用：`CURRENT` 是 `thread_local!`，异线程第一次调用就炸在 `nsh-core/src/element/reactive.rs:168` 的 `assert!`（不是 `ambient.rs:336` 那句 `expect`，`with_data` 先 panic）。跨线程回投走 channel + 引擎侧 tick 排空。
  - `set_color_scheme`（`element/ambient.rs:1468` → `core/classes.rs:387-392`）与 `set_locale`（`i18n.rs:259` → `core/components.rs:8280` → `nsh-engine/src/lib.rs:4878`）都只是**把改动排进下一次 mount batch**，因此**必须在组件体里、首帧之前调用**：放在 `main.rs` 或 worker 线程会 panic；晚于首帧会先画一帧系统主题/语言再整棵文字重排。
  - `when(condition, then: impl Fn() -> E + 'static)`（`nsh-core/src/element/flow.rs:288-297`）的闭包**会被重建**，所以不许在 `then` 里 move 一个只该用一次的值（`E0507` 的真实原因）；用 `Rc<dyn Fn()>` 之类的可克隆句柄。
  - **内嵌 SVG 的渲染入口**：`svg(ImageSrc)`（`element/host.rs:407`，prelude 已导出）+ `ImageSrc::svg_markup(&str)`（`element/asset.rs:223`，把 markup 百分号编码成 `data:` URI，**不读网络也不读文件**）。开 `svg` feature 时节点是 `Tag::Canvas`，否则 `Tag::Image` —— 测试要写成 `matches!(kind, Canvas | Image)`，别只断言一种。
  - **aria-hidden 的真 API 是 `.accessibility_elements_hidden(true)`**（`element/builder.rs:1850`，"hides it and everything inside it"）；**`.accessible(false)`（:1625）不是**——它只控制"是否作为单个元素暴露"，节点仍留在 a11y 树里（Task 14 先用了后者，headless 立刻红）。装饰性图形要挂前者。
  - **测试侧样式模型只暴露 `background_color`/`opacity`**（`nsh-testing/src/screen.rs:407` 的 `ViewStyle`），**读不到 border**。所以"描边/边界"这类视觉约束要落成**可断言的等价物**（例如 1px padding 的 ring 容器带 `theme().border` 底色），否则只能退化成"不断言"。另注意暗色的 `border` token 是**半透明**的（实测 `#ffffff1a`），比较亮度要先把它合成到底色上再算。

---

## Spike 落点（spec §15 → 哪个任务把它变成真代码）

| spike | 落在 | 判定 |
|---|---|---|
| S1 子进程流式读取 / kill / 跨线程传信号 | Task 3（读取与杀进程）+ Task 10（回投引擎线程） | Task 3 的 `spawn` 回调**在读线程上直接调用**（普通 `cargo test` 没有引擎循环，回投会永不执行）；把 `ProcLine` hop 回主线程是 **Task 10 队列**的责任，用 `nsh_core::prelude::run_on_main_thread` |
| S2 Windows 浮层与 WebView2 的遮挡顺序 | Task 14（开关）+ Task 15（落地）+ Task 21（CI 截图） | 不通 → `panel_overlays=false`，面板改挤压式右列 |
| S3 打包后置拷入 + 运行时定位 | Task 2 + Task 21 | `.app/Contents/Resources/bin` 与目录式产物都能找到 |
| S4 `nsh-updater` 在全 Rust 应用的真实形态 | Task 20 | 不通 → 自写检查/下载/替换（工作量 +1 天） |
| S5 多 webview 内存与丢弃策略 | Task 14 | 活动 + 最近 2 个之外的标签卸载 |
| S6 Linux 依赖可复现性 | Task 21 | 不通 → Linux 只发源码 |
| S7 `distinctStreams` 阈值校准 | Task 12 + Task 13 | 固定到常量 `PROMO_MIN_STREAMS` |
| S8 arm64 runner 交叉打 x86_64 | Task 21 | 不通 → 加 Intel job |
| S9 住宅网络下 7 站成功率 | Task 21 的发布前检查清单（人工） | 决定白名单增删与是否弃 qjs |

---

## File Structure

```
nsh.json  Cargo.toml  locales/{en,zh-CN}.yml  assets/promo-deny.txt  assets/icon.png
scripts/{fetch-components.sh,release-notes.md}
.github/workflows/release.yml
src/lib.rs                 根组件 App、路由（shell / settings）
src/cfg.rs                 常量：APP_ID、PRO_SITE_URL、SITES_CLAIM、UPDATER_REPO、PROMO_MIN_STREAMS
src/sites.rs               白名单表 + classify() + oembed 模板
src/proc.rs                子进程：run() / spawn() / Handle::kill()
src/error.rs               用户可读错误类别（Task 6 定义，Task 9 产出，Task 15 取文案）
src/store.rs               原子 JSON 读写（temp + rename）
src/settings.rs            Settings 结构与默认值、迁移态字段
src/components.rs          包内 bin → data_dir/bin 的解包与定位、COMPONENTS 常量
src/sniff/mod.rs           MediaInfo 解析 + 10 分钟缓存
src/sniff/oembed.rs        首屏元数据
src/download/args.rs       yt-dlp argv 构造
src/download/progress.rs   进度行解析
src/download/queue.rs      队列、状态机、持久化、恢复
src/download/finish.rs     落盘校正 + 格式提示判定
src/pageprobe.rs           注入脚本源码 + 消息解析（distinctStreams）
src/promo.rs               推荐卡判定（A/B、日预算、seen、deny 表）
src/account.rs             cookie 导入与 Netscape 解析
src/update.rs              自更新接线（latest.json / 校验 / 安装）
src/ui/shell.rs            标签条、工具栏、地址栏、新标签页
src/ui/panel.rs            浮窗：清晰度面板 / 推荐卡 / 错误态
src/ui/sidebar.rs          下载侧栏
src/ui/settings.rs         设置六节（下载 / 媒体 / 组件 / 账号 / 外观 / 关于）
src/ui/first_run.rs        使用须知、空状态、WebView2/组件缺失提示
tests/fixtures/*.json      yt-dlp -J、oEmbed、latest.json 的真实样本（裁剪版）
```

---

## Review Focus

（这份列表来自 spec 但每个任务的测试没直接覆盖、而真实用户一定会撞到的输入。每行都要在下面标注它的归属任务，并把测试加进那个任务。）

1. **偶发媒体**：博客里嵌了一支视频、页面广告素材带一个 `.mp4` → 期望**不自动弹卡**（Task 12/13 用 1–2 条的样例钉住）。
2. **登录墙与解签失败**：Instagram/X 私密贴、`Sign in to confirm you're not a bot` → 期望落到四句人话之一，带「更新」或「导入登录状态」的可点动作，且不出现工具名（Task 9 的映射测试 + Task 15 的动作按钮）。
3. **下完打不开**：用户选了 1080p 的 `.webm`，双击 → 期望看到 `player.unsupported` 的原话文案 + 专业版转码链接，而不是"已完成"就完事（Task 11/15）。
4. **检查更新时断网或被限流**：GitHub 403 / 超时 → 期望静默降级，保留上次结果与「检查更新」按钮，不弹窗（Task 17/20）。
5. **迁移目录半途再点一次**：期望禁止并说明原因，绝不出现"目录一半在旧位置"（Task 17）。

---

## Task 1: 脚手架、常量与许可骨架

**Files:**
- Create: `nsh.json`, `Cargo.toml`, `src/lib.rs`, `src/cfg.rs`, `locales/en.yml`, `locales/zh-CN.yml`, `LICENSE`, `NOTICE`, `.gitignore`
- Test: `src/cfg.rs`（`#[cfg(test)]`）

**Interfaces:**
- Produces: `cfg::APP_ID: &str`、`cfg::PRO_SITE_URL: &str`、`cfg::SITES_CLAIM: &str`、`cfg::UPDATER_REPO: &str`、`cfg::PROMO_MIN_STREAMS: usize`、`cfg::PROMO_DAILY_CAP: u8`、`cfg::MAX_CONCURRENT: usize`、`cfg::MAX_RETRIES: u8`、`cfg::PROGRESS_FLUSH_MS: u64`、`cfg::SNIFF_CACHE_TTL_SECS: u64`；根组件 `App()`。

- [ ] **Step 1: 初始化并填死配置**

```bash
nsh init . --template rust --name "MedioLoader Lite"   # 在当前目录生成，不新建子目录
```
按 Global Constraints 写 `nsh.json`（`name`/`id`/`version: 0.1.0`/`build: 1`/`nsh`/`singleInstance`/`appearance`/`updater.github`/`root: "App"`/`features: ["updater"]`），`.gitignore` 加 `.nsh/`、`target/`、`build/bin/`。

- [ ] **Step 2: 写 `src/cfg.rs` 的常量与失败测试**

测试断言三件事：`PRO_SITE_URL` 以 `https://` 开头且无尾斜杠；`UPDATER_REPO` 形如 `owner/repo`（含一个 `/`、无空格）；`PROMO_MIN_STREAMS == 3`。

- [ ] **Step 3: 跑测试看红**

Run: `cargo test cfg::` — Expected: FAIL（模块不存在）

- [ ] **Step 4: 补 `LICENSE`（Apache-2.0 全文）、`NOTICE`（项目名 + 内置二进制声明指向 `THIRD_PARTY_LICENSES.md`）、两份 locale 种子文件**

`locales/*.yml` 本任务只放 `app.name`、`common.ok`、`common.cancel`、`promo.cta` 四个 key，en 与 zh-CN 都要有（Task 19 补全并加奇偶校验测试）。

- [ ] **Step 5: 写根组件最小窗口并跑起来**

`App()` 返回一个隐藏标题栏的窗口（`current_window().set(TitleBarOptions{ style: Hidden, height: Some(px(42.)) })`）+ 一行 `t!("app.name")`。

Run: `cargo test` → PASS；`nsh run` → 打开一个窗口，无 panic。

- [ ] **Step 6: 提交**

```bash
git commit --only nsh.json Cargo.toml Cargo.lock src LICENSE NOTICE locales README.md tsconfig.json App.test.tsx .gitignore -m "chore: 初始化 MedioLoader Lite 脚手架"
```

---

## Task 2: 组件解包与 `fetch-components.sh`（含 S3）

**Files:**
- Create: `src/components.rs`, `scripts/fetch-components.sh`, `build/.gitkeep`
- Test: `src/components.rs`

**Interfaces:**
- Consumes: `store::write_json_atomic`（Task 5 前先用 `std::fs` 直写）
- Produces:
  - `enum Comp { Ytdlp, Qjs, Ffmpeg }`，`Comp::all() -> [Comp;3]`，`Comp::ui_key() -> &'static str`（`"components.ytdlp"` 等）
  - `struct BinPaths { dir: PathBuf, ytdlp: PathBuf, qjs: PathBuf, ffmpeg: PathBuf }`
  - `fn bundled_dir(exe_dir: &Path) -> PathBuf`（macOS 走 `../Resources/bin`，其它走 `./bin`）
  - `fn ensure_installed(bundle: &Path, data: &Path) -> Result<BinPaths, CompError>`：按当前 `OS/ARCH` 从 `<prefix>-<os>-<arch>[.exe]` 挑一份，拷成 `yt-dlp[.exe]` / `qjs[.exe]` / `ffmpeg[.exe]`，非 Windows `chmod 0755`；已存在且 `.version` 相同则跳过
  - `fn js_runtime_arg(&BinPaths) -> Vec<String>` → `["--js-runtimes", "quickjs:<dir>/qjs[.exe]"]`
  - `const COMPONENTS: [CompVer; 3]`（`include!` 生成的 `src/components_gen.rs`，元素为 `(Comp, tag, sha256)`）
  - `CompError::{Missing(Comp), BadSha(Comp), NotExecutable(Comp)}`

- [ ] **Step 1: 写映射表失败测试**

```rust
#[test] fn picks_arch_specific_asset() {
    // 造一个临时 bundle：yt-dlp-macos-arm64 / qjs-darwin-arm64 / ffmpeg-darwin-arm64
    // ensure_installed 后断言 BinPaths 三个文件存在、名字是 yt-dlp/qjs/ffmpeg
}
#[test] fn skips_recopy_when_version_marker_matches() { /* 改内容后不被覆盖 */ }
#[test] fn rejects_universal_needing_python_asset() { /* bundle 里只有 "yt-dlp"（无后缀）→ Missing(Ytdlp) */ }
```

Run: `cargo test components::` → FAIL

- [ ] **Step 2: 实现 `ensure_installed`**

用 `std::env::consts::OS/ARCH` 组文件名候选（`[prefix-os-arch, prefix-os]` + Windows 加 `.exe`）；拷贝后写 `<name>.version`；`Missing` 时保留已拷的其它组件。

- [ ] **Step 3: 写 `scripts/fetch-components.sh`**

参数：`--os <macos|windows|linux> --arch <arm64|x86_64> [--channel nightly|stable]`，产物落 `build/bin/`，命名与 Step 1 候选一致。取版本号**只用** `HEAD https://github.com/<repo>/releases/latest` 的 302 `Location` 与 `GET .../releases/expanded_assets/<tag>`（不吃 REST API 配额，spec §9.2）；下载后写 `<file>.version` 与 `<file>.sha256`，并生成 `THIRD_PARTY_LICENSES.md`（每上游：repo、tag、资产名、sha256、许可说明）与 `src/components_gen.rs`。已存在且版本一致则跳过。

- [ ] **Step 4: 本机跑一次并校验**

Run: `bash scripts/fetch-components.sh --os macos --arch $(uname -m | sed 's/arm64/arm64/;s/x86_64/x86_64/')`
Expected: `build/bin/` 出现 3 个文件 + `.version`；`THIRD_PARTY_LICENSES.md` 含 3 个 tag；`./build/bin/qjs-* -e 'print(1+1)'` 输出 `2`。

- [ ] **Step 5: `cargo test` 全绿后提交**

```bash
git commit --only src/components.rs src/components_gen.rs scripts/fetch-components.sh THIRD_PARTY_LICENSES.md build/.gitkeep src/lib.rs -m "feat(components): 内置二进制的抓取与解包定位"
```

---

## Task 3: 子进程运行器（S1）

**Files:**
- Create: `src/proc.rs`
- Test: `src/proc.rs`

**Interfaces:**
- Produces:
  - `enum ProcLine<'a> { Out(&'a str), Err(&'a str) }`
  - `fn run(program: &Path, args: &[String], timeout: Duration) -> Result<RunOut, ProcError>`（`RunOut { code: i32, stdout: String, stderr: String }`，超时杀进程返回 `ProcError::Timeout`）
  - `fn spawn(program: &Path, args: &[String], on_line: impl FnMut(ProcLine) + Send + 'static) -> Result<Handle, ProcError>`（读线程各一条，行内去掉尾 `\r`；回调在读线程上串行执行，不做引擎线程回投；**doc 必须写明：行只按 `\n` 切，调用方必须给子进程传 `--newline`**，否则 yt-dlp 的裸 `\r` 刷新会塌成一行、进度永不更新）
  - `struct Handle { fn kill(&mut self); fn is_running(&self) -> bool; fn join(self) -> i32 }`（`kill` 在 Unix 走 `killpg` 杀整个进程组、Windows 走 `taskkill /F /T`；`try_wait` 非 `Ok(None)` 时不再发信号，避免命中已复用的 pgid；**`join` 要等两条读线程 EOF，组外后代能让它无限阻塞 → 不要在引擎线程上 join**）
  - `ProcError::{Spawn(String), Wait(String), Timeout}`（`Spawn` 的文本**不含可执行文件路径**——路径里有 `yt-dlp`，直接展示会撞界面禁词；`Wait` 与 `Spawn` 分开，队列才能区分"没起来"与"起来了但收状态失败"）

- [ ] **Step 1: 写失败测试**

用宿主自带的解释器/命令做夹具：断言 (a) 连续输出 200 行时 `on_line` 收到 200 次且顺序不乱；(b) `kill()` 后 `join()` 在 1s 内返回且退出码非 0；(c) `run()` 超时返回 `Timeout` 且子进程消失（用 `is_running` 与再次 `kill` 不 panic 验证）；(d) stderr 与 stdout 分别落到 `Err`/`Out`。

- [ ] **Step 2: 实现**

`std::process::Command` + `Stdio::piped()`；读线程内 `BufRead::read_line` 循环，通过 `nsh_core::prelude::run_on_main_thread` 把 `ProcLine` 投回引擎线程（回调只在主线程跑）。`kill()` 用 `Child::kill`，Windows 下先 `taskkill /F /T /PID`（`creation_flags(0x08000000)` 隐藏窗口）。

Run: `cargo test proc::` → PASS

- [ ] **Step 3: 用真实组件冒烟（人工，写进任务说明）**

Run: `proc::run(qjs, ["-e","print('ok')"], 5s)` → stdout `ok`。

- [ ] **Step 4: 提交**

```bash
git commit --only src/proc.rs src/lib.rs -m "feat(proc): 流式读取与可杀的子进程封装"
```

---

## Task 4: 站点白名单与 URL 判定

**Files:**
- Create: `src/sites.rs`, `tests/fixtures/site_urls.csv`
- Test: `src/sites.rs`

**Interfaces:**
- Produces:
  - `enum Site { Youtube, Tiktok, Twitter, Instagram, Twitch, Vimeo, Reddit }`（`Display` 输出稳定小写名）
  - `enum PageKind { Single, List }`
  - `struct SiteHit { site: Site, kind: PageKind }`
  - `fn classify(url: &str) -> Option<SiteHit>`
  - `fn oembed_template(site: Site) -> Option<&'static str>`（含 `{url}` 占位）
  - `fn single_selector_hosts() -> Vec<&'static str>`（给 README 与 §8.1 用）

- [ ] **Step 1: 写表驱动失败测试**

夹具 `tests/fixtures/site_urls.csv` 至少这些行（url,expect_site,expect_kind）：

```
https://www.youtube.com/watch?v=dQw,            youtube, single
https://youtu.be/dQw4w9WgXcQ,                   youtube, single
https://www.youtube.com/shorts/abc,             youtube, single
https://www.youtube.com/embed/abc,              youtube, single
https://www.youtube.com/live/abc,               youtube, single
https://music.youtube.com/watch?v=abc,          youtube, single
https://www.youtube.com/@channel/videos,        youtube, list
https://www.tiktok.com/@u/video/7312345678901,  tiktok,  single
https://www.tiktok.com/@user,                   tiktok,  list
https://x.com/foo/status/1789999999999999999,   twitter, single
https://twitter.com/foo,                        twitter, list
https://www.instagram.com/reel/CabcDEF/,        instagram, single
https://www.instagram.com/p/CabcDEF/,           instagram, single
https://www.instagram.com/someuser/,            instagram, list
https://www.twitch.tv/videos/1234567890,        twitch,  single
https://www.twitch.tv/foo/clip/Abc-123,         twitch,  single
https://www.twitch.tv/foo,                      twitch,  none
https://vimeo.com/76979871,                     vimeo,   single
https://vimeo.com/album/12345,                  vimeo,   list
https://www.reddit.com/r/sub/comments/1ab/name/ x, reddit, single
https://github.com/longbridge/nsh,              none
https://www.google.com/search?q=mp4,            none
```

Run: `cargo test sites::` → FAIL

- [ ] **Step 2: 实现 `classify`**

按 registrable domain 匹配站点，再按路径正则定 `Single` / `List`；**`twitch:stream`（直播）与任何未列形态返回 `None`**（spec §7.1 硬边界）。oEmbed 模板只给 `Youtube / Tiktok / Twitter / Vimeo` 四个站返回，其余 `None`。

- [ ] **Step 3: 断言 CSV 全通过 + 一条守卫测试**

额外断言 `classify("https://www.youtube.com/playlist?list=PL1").is_none()` 为 `true` —— 播放列表页**不进入下载面板**，只进 A 型推荐卡（`kind == List`）。

- [ ] **Step 4: 提交**

```bash
git commit --only src/sites.rs tests/fixtures/site_urls.csv src/lib.rs -m "feat(sites): 七站白名单与单条/列表页判定"
```

---

## Task 5: 设置存储

**Files:**
- Create: `src/store.rs`, `src/settings.rs`
- Test: `src/store.rs`, `src/settings.rs`

**Interfaces:**
- Produces:
  - `fn read_json<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T>`（缺失/坏 JSON 返回 `None`，不 panic）
  - `fn write_json_atomic<T: Serialize>(dir: &Path, name: &str, v: &T) -> io::Result<()>`（写 `<name>.tmp` → `rename`；同名 tmp 加 pid 后缀）
  - `struct Settings { download_dir: String, search_engine: SearchEngine, download_subtitles: bool, auto_sniff: bool, theme: ThemeMode, locale: Option<String>, promo_enabled: bool, promo_seen: Vec<String>, promo_day: DayCount, nudged: Vec<String>, agreed_notice: String, migrating: Option<Migration> }`（`nudged` = 角标抑制集，上界 64，见下方"两张集合的上界"；`promo_seen` 上界 512 由 `mark_promo_seen` 内部夹住）
  - `enum ThemeMode { System, Light, Dark }`；`enum SearchEngine { Google, Bing, DuckDuckGo, Yandex, Ecosia, Qwant }`（`search_url(query)`）
  - `struct DayCount { date: String, count: u8 }`
  - `fn default() -> Settings`、`fn load(dir)->Settings`、`fn save(dir,&Settings)->io::Result<()>`

- [ ] **Step 1: 写失败测试**

断言：默认 `auto_sniff=true`、`download_subtitles=true`、`theme=System`、`promo_enabled=true`、`promo_day` 为今天且 `count=0`；`download_dir=""` 表示"用默认目录"；改过的文件重读一致；写坏一半（截断 JSON）后 `load` 回落默认而不是 panic。

- [ ] **Step 2: 实现 store + settings**

未知字段忽略（`#[serde(default)]` + 不 deny_unknown_fields）；`migrating` 只在运行时用，落盘前清掉。

Run: `cargo test store:: settings::` → PASS

- [ ] **Step 3: 提交**

```bash
git commit --only src/store.rs src/settings.rs src/lib.rs Cargo.toml Cargo.lock -m "feat(settings): 原子 JSON 存储与设置默认值"
```

---

## Task 6: `yt-dlp -J` → MediaInfo（含缓存）

**Files:**
- Create: `src/sniff/mod.rs`
- Modify: `tests/fixtures/`（新增 `ytdlp-youtube.json`、`ytdlp-tiktok.json`）
- Test: `src/sniff/mod.rs`

**Interfaces:**
- Consumes: `proc::run`、`components::BinPaths`、`sites::classify`
- Produces:
  - `struct MediaFormat { id: String, label: String, height: Option<u32>, fps: Option<u32>, ext: String, vcodec: String, acodec: String, approx_size: Option<u64>, needs_audio_merge: bool, is_audio_only: bool }`
  - `struct MediaInfo { site: String, page_url: String, title: String, author: String, thumbnail: Option<String>, duration_secs: Option<u64>, formats: Vec<MediaFormat>, audio_formats: Vec<MediaFormat>, fetched_at_ms: u64 }`
  - `fn dump_json_args(page_url: &str, bins: &BinPaths, cookies: Option<&Path>) -> Vec<String>`（spec §7.2 那段：**必须含 `-J`**（R6 评审 P1：漏了它整条嗅探链拿不到 JSON，面板永远不出清晰度）、`--no-playlist`、`--playlist-items 1`、`--no-check-formats`、`--js-runtimes quickjs:…`；**不得含 `--no-warnings`**，否则上游版本告警被压制、`LibOutdated` 永不命中）
  - `fn parse_dump(json: &str, page_url: &str) -> Result<MediaInfo, SniffError>`
  - `struct SniffCache { … }` + `get(&mut self, url, now_ms) -> Option<&MediaInfo>`、`put`、`clear`
  - `src/error.rs`：`enum ErrorKind { Network, NeedsLogin, SiteLoginRequired, LibOutdated, Unknown }`（Task 9 的 `user_error_text` 产出它，Task 15 的浮窗按它取 `t!` key）
  - `SniffError::{NoFormats, Kind(ErrorKind), Timeout, Parse(String)}`（-J 文本里出现 `Sign in to confirm` → `Kind(NeedsLogin)`；`403` / `Private video` → `Kind(SiteLoginRequired)`）

- [ ] **Step 1: 造夹具并写失败测试**

夹具从真实 `-J` 输出裁剪（保留 40 条左右格式，含 `height-fps-ext` 重复项、纯视频轨、纯音频轨、`filesize_approx`）。断言：
1. 视频行按 `height-fps-ext` 去重后条数下降且保留最高 bitrate 那条；
2. `acodec == "none"` 的行 `needs_audio_merge == true` 且标签带 `+♪` 标记位；
3. 音频行按 `acodec-abr-ext` 去重，`label` 形如 `128kbps`；
4. `formats` 按 height↓ 再 fps↓，`audio_formats` 按 abr↓；
5. TikTok 夹具（单条 mp4，音视频同轨）→ `formats.len() == 1`、`needs_audio_merge == false`；
6. `label`：`format_note == "1080p"` 时用之，否则 `"{height}p"`。

- [ ] **Step 2: 实现解析**

只读 `formats[]`、`title`、`uploader`/`channel`、`thumbnail`、`duration`、`extractor`；解析失败但 JSON 里有 `"Sign in to confirm"` 文本 → `BotCheck`。

- [ ] **Step 3: 缓存测试**

`put` 后 `get(url, now)` 命中；`now + TTL` 后为 `None`（TTL = `cfg::SNIFF_CACHE_TTL_SECS`）；`clear` 清空。

- [ ] **Step 4: 提交**

```bash
git commit --only src/error.rs src/sniff/mod.rs tests/fixtures/ytdlp-youtube.json tests/fixtures/ytdlp-tiktok.json tests/fixtures/ytdlp-reddit-gallery.json src/lib.rs -m "feat(sniff): 解析库元数据转 MediaInfo 与页面级缓存"
```

---

## Task 7: oEmbed 首屏

**Files:**
- Create: `src/sniff/oembed.rs`
- Test: `src/sniff/oembed.rs`

**Interfaces:**
- Consumes: `sites::{Site, oembed_template}`
- Produces:
  - `fn oembed_request(site: Site, page_url: &str) -> Option<UrlSpec>`（`UrlSpec { url: String, fields: HeaderMap-ish Vec<(String,String)> }`）
  - `fn parse_oembed(json: &str) -> OEmbed`（`{ title: String, author: Option<String>, thumbnail: Option<String> }`）
  - `fn header_from(oem: Option<OEmbed>, page_title: String, site: Site) -> PanelHeader`（无 oEmbed 的站 → 站点名 + 页面标题，spec §7.2）

- [ ] **Step 1: 写失败测试**

模板 URL 表断言（YouTube `https://www.youtube.com/oembed?url={url}&format=json`、TikTok `https://www.tiktok.com/oembed?url={url}`、Vimeo `https://vimeo.com/api/oembed.json?url={url}`、Twitter `https://publish.twitter.com/oembed?url={url}`）；`parse_oembed` 对缺 `author_name` / 缺 `thumbnail_url` 的样本不 panic；`header_from(None, …, Site::Reddit)` 用站点显示名。

- [ ] **Step 2: 实现并接 `fetch`**

用 nsh 的 `fetch` 发请求，**deadline 由本模块强制**（`ambient::spawn -> Spawned<T>` 既是 Future 又有 `.cancel()`，配 `set_timeout`/`timer`；框架的 `HttpRequest` 没有 timeout 字段，deadline 必须我们自己写）。终态用三态枚举 `OEmbedAnswer { Pending, Answered, Unavailable }`，**不要用 `Option<OEmbed>` 同时表示"还没回"与"不会回了"**（R7 评审：那会让 Task 15 把面板永久停在"解析中…"）。超时逻辑用 nsh 的手动时钟在 headless 测试里推进到 deadline，断言回调必然收到 `ready == true`。首屏字段按实测降级：X 只有 `author_name`、TikTok 的 oEmbed 无任何文本字段且未登录时页面 `<title>` 是通用的 `"TikTok - Make Your Day"` → 这两站的真实标题要等 `-J`。

Run: `cargo test oembed::` → PASS

- [ ] **Step 3: 提交**

```bash
git commit --only src/sniff/oembed.rs src/sniff/mod.rs -m "feat(sniff): oEmbed 首屏元数据与站点回落"
```

---

## Task 8: 下载 argv 构造

**Files:**
- Create: `src/download/args.rs`
- Test: `src/download/args.rs`

**Interfaces:**
- Consumes: `components::BinPaths`、`settings::Settings`、`sniff::MediaFormat`
- Produces:
  - `struct DownloadSpec { page_url: String, format: MediaFormat, out_dir: PathBuf, title: String, source_host: String, out_stem: String, video_lang: Option<String>, sys_lang: Option<String> }`（`out_stem` 由调用方**入队前**算好并保证唯一，见 Task 11；`sys_lang` 是**系统语言**不是 `settings.locale`）
  - `fn build(spec: &DownloadSpec, bins: &BinPaths, st: &Settings, cookies: Option<&Path>) -> Vec<String>`

- [ ] **Step 1: 写表驱动失败测试**

每种情况断言 argv 里出现精确片段（spec §7.3 表）：

| 情况 | 必须出现的片段 |
|---|---|
| `label="1080p"`、mp4 | `-f bestvideo[height<=1080][ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo[height<=1080]+bestaudio/best` |
| 具体 id `248`、无音频 | `-f 248+bestaudio[ext=m4a]/bestaudio/best` |
| `is_audio_only` | `-f bestaudio --extract-audio --audio-format mp3 --audio-quality 0` |
| 无格式信息 | `bestvideo[ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo+bestaudio/best --merge-output-format mp4` |
| 全部情况 | `--ignore-config --newline --progress --continue --no-playlist --playlist-items 1 --js-runtimes quickjs:<dir>/qjs --ffmpeg-location <dir>/ffmpeg`（`--playlist-items 1` 是 Vimeo/Reddit/Instagram 那三类不认 `--no-playlist` 的抽取器的唯一闸门；**不含 `--no-warnings`**，理由见 spec §7.3；测试要断言它不存在） |
| `download_subtitles=true` | `--write-subs --write-auto-subs --sub-langs <候选码> --sub-format srt/best --convert-subs srt`（`<候选码>` = 完整 tag + zh 的 `zh-Hans`/`zh-Hant` + primary 子标签，逗号拼接；**传 `en-US` 这种系统 tag 会一个字幕都拿不到**；且它是 **OR 语义，全部命中都会下载** —— 实测 `pt-BR,pt` 落 2 个 `.srt`，见 spec §7.3） |
| `download_subtitles=false` | 断言**不含** `--write-subs` |
| 有 cookies | `--cookies <path>`；无则不含 |
| 任何情况 | **不含** `--embed-subs`、不含 `mp4Compatibility` 类参数 |

并断言 `-o` 后紧跟 `<out_dir>/<out_stem>.%(ext)s`（不是 `%(title)s`——同名文件已存在时 yt-dlp 会退出 0 且什么都不下），`out_stem` 含空格/中文/`%` 时整体仍是一个 argv 元素，且 URL 恒为最后一个参数。

- [ ] **Step 2: 实现**

字幕 `<code>` 取系统语言（`nsh_core::platform` locale）；`locale` 与视频语言相同时跳过 `--write-subs`（spec §7.3 的"只在与系统语言不同"）。

Run: `cargo test args::` → PASS

- [ ] **Step 3: 提交**

```bash
git commit --only src/download/args.rs src/download/mod.rs src/lib.rs -m "feat(download): yt-dlp 命令行构造（选择器/字幕/cookies）"
```

---

## Task 9: 进度行解析

**Files:**
- Create: `src/download/progress.rs`
- Test: `src/download/progress.rs`

**Interfaces:**
- Produces:
  - `enum ProgressEvent { Percent{ pct: f32, total: Option<u64>, done: Option<u64>, speed: Option<u64>, eta: Option<u32> }, Destination(PathBuf), AlreadyDownloaded(PathBuf), Merged(PathBuf), AudioExtracted(PathBuf), Fragments{ done: u32, total: u32 } }`
  - `fn parse_line(line: &str) -> Option<ProgressEvent>`
  - `fn user_error_text(raw: &str) -> ErrorKind`（`ErrorKind` 来自 Task 6 的 `src/error.rs`；按 spec §7.4 的四句人话 + 关键词表，关键词命中前**先剥工具名**）

- [ ] **Step 1: 写失败测试**

逐条断言（真实行）：
```
[download]  42.3% of ~  12.34MiB at    1.20MiB/s ETA 00:10
[download] 100% of  1.00GiB at unknown speed
[download] Destination: /x/Some Video [abc].webm
[download] /x/a.mp4 has already been downloaded
[Merger] Merging formats into "/x/Some Video [abc].mp4"
[ExtractAudio] Destination: /x/Some Video [abc].mp3
[download]  12/340 fragments
```
单位乘数（KiB/MiB/GiB/KB/MB/GB）与 `~` 前缀都要正确；无法识别的行返回 `None`。

- [ ] **Step 2: `user_error_text` 测试**

夹具：含 `Sign in to confirm you're not a bot` → `Bot`/`NeedsLogin`；含 `HTTP error 403`/`Private video` → `SiteLoginRequired`；含 `Requested format is not available` + `older than 90 days` → `LibOutdated`；含 `getaddrinfo failed`/`Unable to download` → `Network`；其它 → `Unknown`。断言返回值文本里**不含** `yt-dlp`、`ffmpeg`、`qjs`。

- [ ] **Step 3: 实现 + 提交**

Run: `cargo test progress::` → PASS
```bash
git commit --only src/download/progress.rs src/download/mod.rs -m "feat(download): 进度行解析与用户可读错误映射"
```

---

## Task 10: 队列、状态机与持久化

**Files:**
- Create: `src/download/queue.rs`
- Test: `src/download/queue.rs`

**Interfaces:**
- Consumes: `proc::spawn -> Result<Handle, ProcError>`（spawn 失败要落到"组件缺失/重试"分支，不能靠 `join()==-1` 猜）、`args::build`、`progress::{parse_line,user_error_text,scrub_tool_names}`、`store::*`；**本任务负责把 `ProcLine` 回投到引擎线程**——经 `std::sync::mpsc` + `Queue::tick()`（`run_on_main_thread` 在非引擎线程会 panic，见下方"架构定论"），S1 的第三项判据在这里收口。
- **执行顺序**：本任务在 **Task 11 之后**做 —— `DownloadSpec.out_stem` 必须在入队前唯一，而唯一化函数 `finish::unique_path` 属 Task 11；先做 11 可避免队列里搓出第二套重名逻辑（R8 评审后的调整）。
- **proc 侧的既定事实（Task 3 实测结论，按此设计，别回改 proc.rs）**：(1) `join()` 要等两条读线程都见 EOF（组外后代能让它无限期阻塞）→ 每个任务挂一条后台 worker 做 join，**回投经 `std::sync::mpsc` + `Queue::tick()`，不用 `run_on_main_thread`（见下一条）**，引擎线程上绝不 join；(2) kill 之后退出码恒为 `137`（128+9），proc 不区分"我杀的"与"它自己死的" → 队列自己记 `killed_by_us`，否则暂停/取消会被误判成失败并重试；(3) proc **不累积输出**，spec §7.4 要的"末 20 行原文"必须在回调里立刻 `to_string()` 进每任务的环形缓冲（两流交叉顺序不保证）；(4) `Handle` 是 `Send`，可放进 `HashMap<task_id, Handle>`，而 `ProcError::Spawn` 的文本**不含可执行文件路径**（路径里有 `yt-dlp`，会撞界面禁词）。
- **架构定论（R10 源码级核实，覆盖本行以上与 §S1 里"用 `run_on_main_thread` 回投"的说法）**：`run_on_main_thread` **在非引擎线程上不可用**——`nsh-core-0.9.0/src/element/reactive.rs:167-171` 的 `CURRENT` 是 `thread_local!`，只由引擎线程的 `Runtime::enter` 置位，异线程第一次调用就炸在 `reactive.rs:168` 的 `assert!`（**不是** `ambient.rs:336` 那句 `expect("the core sets the executor")`，因为 `with_data` 先 panic）。同一断言还堵死 `element::spawn`、`set_interval`/`set_timeout`、`animated_value` 与任何 `Signal`。所以队列的做法是：reader 线程立刻复制行进 `VecDeque`，worker 只做 `join`，两者经 `std::sync::mpsc` 发 `Wake`/`Exited`，**引擎侧 `Queue::tick()` 排空**。⚠️ 副作用要写进契约：**队列不会自己醒**，UI 不把 `tick()` 接到 250ms 定时器上，整条队列静止（进度、退出、重试全都不动）。后续任务**不许把这条"修回"成 `run_on_main_thread`**。
- **队列的三条落地口径（`7126670`，R10 评审后）**：(1) **`save_path` 是磁盘名、`spec.out_stem` 是模板名**——标题含 `%` 时两者差一个转义（`50% off.mp4` vs `50%% off`），`scan_output`/`delete_task_files`/`finish_success`/`restore` 一律用磁盘名，任何新代码不许拿模板名当路径（否则取消下载一个文件都删不掉）。(2) **预留校验走"模板往返"**：`sanitize_stem` → 按**消毒后**字节截（保 `%%` 成对）→ 拼 marker → `unescape_stem` 回喂 `unique_path` → 只有 `path.file_stem() == 候选` 才接受；`for round in 0..=128` 穷尽后返回 `unique_path(...)` 而不是无界循环。(3) **槽位与 join 台账分开**：`runs` 只放占并发的活 run，暂停立刻摘掉并把 `(id, generation)` 放进 `reaping`，`next_pending` 跳过 reaping 里的 id——否则暂停会静默把并发降到 0、resume 会重叠旧子进程同写一个 `.part`。**不做**的优化：`read_dir` 提到循环外（lite 没有批量入队路径，66 条同名只可能来自测试；若将来支持批量，再让 `finish` 开 `unique_path_with_taken`）。
- **输出缓冲与上屏（Task 9 交接）**：(1) 环形缓冲用 `VecDeque`，元素带 `(流标记 Out/Err, 到达序号, 截断后的行)`；(2) **到达序 ≠ 子进程写出序**，文档里不许宣称时间顺序；(3) 渲染 `error_raw` 前一律过 `download::progress::scrub_tool_names`（全仓唯一禁词出口、唯一 `TOOL_NAMES` 表），但 **`task.error` 只存 `ErrorKind`**（`user_error_text` 本来就不产出字符串，没有诱惑路径），原文只进 `error_raw`；(4) `Percent` 折叠要幂等（取最大或取最后），`100% … in HH:MM:SS` 汇总行也会来一条。
- **落盘名预留（Task 11 交接，`2009cc0`）**：`unique_path` 只查目录现状，**同一批次里两条同标题的行必须由队列预留名字**，否则第二个任务会撞上 `has already been downloaded`（退出码 0、静默什么都不下，R8 实测）。传给 `DownloadSpec.out_stem` 的就是 `unique_path` 结果的 `file_stem()`（**已做过 `%%` 转义，调用方不得再消毒一次**，否则 `%%`→`%%%%`）；扩展名要传任务**真正会拿到的**那个（音频行 `mp3`、VP9 配对 `mkv`），不是面板上那行的 `ext`。任务完成后必须用落盘的真实后缀再跑一次 `finish::correct_extension` + `playback_hint`，并把 `HintKey` 存进任务（Task 10 持久化 `key` + `format`，别每帧重算）。
- **预留的预算必须按"消毒之后"的长度算（R11 复审发现的 P0，`fd5cffd` 已修）**：`sanitize_stem` 在 200 字节处截断，而它**会膨胀**（`/`→U+29F8 是 3 字节、`%`→`%%` 翻倍），所以把 `" (n)"` 拼在按原始字节截好的标题上，后缀仍会被吃掉 → 每次返回同一路径、`number += 1` 永不收敛；`enqueue` 在引擎线程上带 `Arc<Mutex<Queue>>` 跑，**死循环就是整机 UI 冻死**。落地做法（`queue.rs:1468-1494`）：`head_for` 先按 `200 - marker_len` 截原始字节并对齐 char boundary，再用 `while sanitize_stem(head).len() + marker_len > STEM_CAP_BYTES` 逐字符回砍；编号探测上限 64 轮，之后走 12 位 digest 兜底（digest 同样按消毒后长度缩 head，所以它和它自己的 `(n)` 都装得下）；两轮上限全耗尽时**返回 `unique_path(dir, title, ext)` 而不是继续在引擎线程转圈**（宁可给一个只对盘唯一的名字）。常驻测试：`expanding_titles_still_reserve_inside_the_cap`（`"/"×200` 与 `"%"×100` 各两条同批 → 路径互异、stem ≤200B、`%%` 成对无孤立 `%`）、`reservations_past_the_numbered_probes_stay_distinct`（68 轮互异、digest 未被截）；变异 M13（删掉消毒后重算的 while）→ `slash: one name handed out twice`，M14（marker 拼原始标题尾部）→ `reserve repeated a name`。同批之外：`restore()` 必须对 `stem_key` 重复的行重跑预留并回写 `save_path`/`out_stem`（第一行保持原名以保住 `.part` 续传）；spawn 前补一次 `scan_output` 复核（命中占用就重新预留并清 `done_size/total_size/fragments`），因为 `has already been downloaded` 的形状是**退出 0 且什么都不写**，收尾链的 `while exists()` 根本没机会跑；`.part`/`.ytdl` 是续传状态**不算占用**，**字幕 sidecar 不占主文件名**（`Title.en.srt` 不把 `Title` 判成占用，与 `finish::occupied_stems` 同切分）。
- **提示的优先级与 token（Task 11 定稿）**：`playback_hint` 的判定顺序是 **容器不可播 > 编码不可播 > 动态范围**（先判 HDR 会把"QuickTime 连 demux 都不做"说成"不支持 hdr10"）。`format` 是**小写用户词集合 + 回退**：已知集合 `mp4`/`webm`/`mkv`/`m4a`/`mov`/`av1`/`vp9`/`hevc`/`mp4v`/`hdr`/`dolby vision`；家族不认识的 token 走"trim + 小写 + 去空白"的原样回退（`" H.264 "` → `h.264`），**不得透传上游原串**（`dovi with hdr`、`hdr10+` 一律收口）。**消费方（Task 15/16）因此不许断言 `format` 属于固定集合**，只断言形状：非空、无首尾空格、长度 ≥2、无控制字符。音频行（`is_audio_only`）**一律无提示**，依据是 `args.rs` 无条件 `--extract-audio --audio-format mp3`、落盘恒 mp3，与行的 `ext` 无关；该短路必须排在 `dynamic_range` 之前。复用 `sniff::vcodec_family` 时，`"" | "none"` 的守卫要留在家族调用**之前**（`vcodec_family("none") == "none"`，否则每条无视频行都会新增"QuickTime 不支持 none 格式！"）。
- **后缀校正的最终形状（`2d7f672`，Task 11 冻结）**：`correct_extension(path, fmt)` 是**纯函数**——只答"字节要求什么后缀"，**不看目标是否存在**（生产调用点只有 `queue.rs:1788` 一处，改它算接口变更）；占用与改名归 `correct_and_move`，它通过 **`finish::numbered_path(dir, 已消毒模板stem, ext, avoid)`** 这个**唯一编号出口**rebook（`unique_path` 现在是它的薄封装），`avoid` 并入其它行的内存预留 → 目标被占得到 `Mr (1).webm`，而不是"留着撒谎的 `Mr.mp4`"或覆盖别人。**理由**：宁可留错后缀会让用户拿到名字叫 `.mp4`、里面是 WebM 字节的文件，正是"mkv/webm 不假装成 mp4"要禁的行为；R11 当年"不许静默覆盖"这条不变量保留，只是落点从"放弃校正"改成"换个名字校正"。字幕搬运集合恒等于 `finish::sidecar_files` 的输出（改名与删除两条路径都以此为准，邻居 `Mr. Robot.en.srt` 不受 `Mr` 影响）。
- **进度契约（R9 评审已修，`f2ee1ec`）**：`ProgressEvent` 只有 `Percent{ pct, total, done, speed, eta, approx, fragments }` / `Destination` / `AlreadyDownloaded` / `Merged` / `AudioExtracted`——**`Fragments` 变体已删**，分片数读 `Percent.fragments`（来自上游真实的 ` (frag 170/340)` 后缀）。`total == None` 表示上游打了"总量未知"行（`downloader/common.py:397-398`），此时 **`pct` 恒 0 且无意义**，队列与侧栏必须按"未知大小"渲染（已下字节 + 速度，有 fragments 就显示片数），否则 HLS/长度未知任务看着像卡死。`approx == true` 表示总量是估算（上游的 `~`），UI 要显示"约"。读循环用 `download::progress::MAX_LINE_BYTES`（64 KiB）限长；`Merged` 的路径已是上游原文，**不要再做反转义**。
- Produces:
  - `struct Task { id: String, page_url: String, media_title: String, format_id: String, format_label: String, save_path: PathBuf, total_size: Option<u64>, done_size: u64, speed: Option<u64>, state: TaskState, error: Option<String>, error_raw: Option<String>, source_host: String, created_at_ms: u64, retries: u8 }`
  - `enum TaskState { Pending, Downloading, Paused, Done, Failed, Cancelled }`（**无 Converting**）
  - `struct Queue` + `enqueue(Vec<Task>) -> EnqueueOutcome`（`{ accepted: Vec<Task>, duplicates: Vec<Task> }`）、`pause(id)`、`resume(id)`、`pause_all()`、`resume_all()`、`cancel(id, delete_file: bool)`、`remove_all_done()`、`snapshot() -> Vec<TaskView>`、`tick()`、`restore(dir) -> usize`、`active_count()`；`is_paused_all()`（工具栏「全部暂停」按钮的字态由 Task 14/16 读）
  - `fn task_id(page_url,&str, format_id:&str) -> String`（`md5("url::id")` 小写 hex）

- [ ] **Step 1: 写失败测试（用假 runner 注入）**

```rust
#[test] fn runs_three_and_queues_the_rest()      // enqueue 5 → 3 Downloading, 2 Pending
#[test] fn duplicate_by_page_and_format_rejected() // 同一 (url,format) 第二次 → duplicates.len()==1 且 reason=="in_list"
#[test] fn same_name_same_host_is_duplicate_even_with_other_format_id()
#[test] fn pause_kills_child_and_keeps_progress() // done_size 不变、state==Paused、resume 后回 Pending
#[test] fn retry_caps_at_three_then_failed()
#[test] fn restart_maps_downloading_and_paused_to_pending()
#[test] fn progress_flush_coalesces_within_250ms() // 注入 10 条行 → 快照只更新一次
#[test] fn tasks_json_roundtrip_strips_runtime_fields()
#[test] fn pause_all_then_resume_all_restores_running_set()   // 工具栏「全部暂停」的语义
```

Run: `cargo test queue::` → FAIL

- [ ] **Step 2: 实现**

单一 `tokio`? 不：nsh 的 `background` 任务 + `run_on_main_thread` 回投；`Handle` 存在 `HashMap<id, Handle>`（仅运行时字段）；文件名去重键 = `小写(media_title) + source_host`；写盘用 `store::write_json_atomic`，快照变化后 250ms 内合并一次。

- [ ] **Step 3: 提交**

```bash
git commit --only src/download/queue.rs src/download/mod.rs -m "feat(download): 并发队列、去重、暂停恢复与持久化"
```

---

## Task 11: 落盘校正与"格式不支持"提示（Review Focus 3）

**Files:**
- Create: `src/download/finish.rs`
- Test: `src/download/finish.rs`

**Interfaces:**
- Consumes: `sniff::MediaFormat`、`Task`
- Produces:
  - `fn correct_extension(path: &Path, fmt: &MediaFormat) -> Option<PathBuf>`（真实容器与后缀不符时改名，`mkv`/`webm` 不假装成 `mp4`）
  - `fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf`（` (1)`、`(2)` 递增）——**必须在入队前算好交给 `DownloadSpec.out_stem`**：同一 `-o` 撞已有文件时 yt-dlp 打 `has already been downloaded`、退出码 0、什么都不下（R8 实测）。**且 stem 必须已消毒成安全文件名**：不含 `/`、`\`，不是绝对路径（`Path::join` 遇绝对路径会整个替换掉下载目录），`%` 按模板转义（实测 `-o` 里的 `%(id)s` 会被 yt-dlp 替换、含 `/` 会建子目录，而旧的 `%(title)s` 路径本来有 `⧸` 消毒、换成我们自供 stem 后消失了）。
  - `fn playback_hint(fmt: &MediaFormat, os: Os) -> Option<HintKey>`（`HintKey{ key: &'static str, format: String, links_pro: bool }`）

- [ ] **Step 1: 写失败测试**

| 输入 | 期望 |
|---|---|
| `.webm` + macOS | `key == "player.unsupported.mac"`、`format == "webm"`、`links_pro == true` |
| `.mkv`(av1) + macOS | 同上，`format == "av1"` |
| `.mp4`(avc1) + macOS | `None`（不打扰） |
| `.webm` + Windows | `key == "player.unsupported.win"`、`links_pro == true` |
| `.webm` + Linux | `key == "player.unsupported.linux"`、**`links_pro == false`** |
| 临时目录里已有 `a.mp4`、`a (1).mp4` | `unique_path` → `a (2).mp4` |

- [ ] **Step 2: 实现 + 文案入两份 locale**

`player.unsupported.mac` 必须是 owner 给的原话：**"QuickTime 不支持 %{format} 格式！请在 Finder 中通过其它播放器（如 VLC 等）播放，或下载专业版转码。"**（rust-i18n 的占位写法 `%{format}`）

Run: `cargo test finish::` → PASS

- [ ] **Step 3: 提交**

```bash
git commit --only src/download/finish.rs src/download/mod.rs -m "feat(download): 落盘校正与系统播放器不支持格式的提示"
```

---

## Task 12: 页面媒体信号注入脚本（含 S7 一半）

**Files:**
- Create: `src/pageprobe.rs`, `assets/probe.js`（编译期 `include_str!`）, `scripts/probe-parity.mjs`（本机真跑注入脚本的对照 harness，零联网）
- Create: `tests/fixtures/probe-hls.html`、`probe-blog.html`（原计划名 `probe-single-video.html`）、`probe-mse.html`、`probe-flood.html`、`probe-lazy.html`
- Notes: `docs/superpowers/notes/promo-threshold.md`
- Test: `src/pageprobe.rs`（Rust 侧计数与折叠）+ `scripts/probe-parity.mjs`（脚本侧）

**Interfaces:**
- Produces:
  - `const INJECT_BEFORE: &str` / `const INJECT_AFTER: &str`（**同一份文本**：脚本幂等、按 `document.readyState` 自判相位，两个 nsh 槽都喂它）。脚本**不替换任何页面函数**：媒体元素、资源时间线、`PerformanceObserver({type:'resource', buffered:true})`、`location.href` 轮询就是全部来源；开头 `if (W.top !== W) return;` 只让主帧说话。
  - 载荷 `{v:2, href, candidates:[…], hasBlob:bool, truncated:bool}`（候选上限 500；`truncated` 的语义是"**候选清单被截断**"，折叠之后它不再意味着"streams 是下界"；`href` = 报告那一刻的 `location.href` 原值，shell 拿它和 tab.url 比——口径必须一致，`pageprobe` 只原样转交；**一份快照 = 一个页面视图**：站内换地址（`pushState`）时脚本把上一视图的候选降级，旧数字不会被贴到新地址上）
  - `struct ProbeReport { streams: usize, samples: Vec<String>, has_blob: bool, truncated: bool, href: String }`
  - `fn on_message(json: &str) -> Option<ProbeReport>`（**脏报文/异版本/超长载荷一律 `None`，不 panic**；shell 只在 `Some` 时写状态，所以页面脚本随手 `postMessage("hi")` 不能熄灭自己的角标机会；入口先按 `MAX_MESSAGE_BYTES` 早退）
  - `fn dedup_count(entries: &[String]) -> usize`：与 `on_message` 共用 `distinct_keys`（去重 → `fold_manifests`），不存在第二套计数规则
  - `fn registrable(host: &str) -> String`（只吃纯 hostname）、`fn root_host_of(url: &str) -> Option<String>`（**Task 13 唯一的 eTLD+1 入口**）、`pub fn is_ip_literal(host: &str) -> bool`

- [ ] **Step 1: 写失败测试（Rust 侧的计数规则）**

| 输入（媒体 URL 列表） | 期望 `streams` |
|---|---|
| 3 条不同 path 的 `.m3u8` | 3 |
| 同一条 `.m3u8` 带不同 `?token=` × 5 | 1 |
| `.mpd` + 该 `.mpd` 的 40 个 `.ts` 分片 | 1（**分片不计**） |
| `.m4s` × 60 + 1 个 `.mp4` | 1 |
| `blob:https://x/abc` × 3（同一页面） | 1 |
| `.mp4` 来自 `a.cdn.example.com/p` 与 `b.cdn.example.com/p`（同 path） | 1（按 registrable domain + path 去重） |
| `.jpg`/`.css`/`.js` 若干 | 0 |
| 空 / `null` / 非法 JSON | 0 |

- [ ] **Step 2: 写注入脚本**

只读页面自己能看见的东西：`document.querySelectorAll('video,audio,source')` 的 `src|currentSrc|srcObject`、`performance.getEntriesByType('resource')`、`PerformanceObserver({type:'resource', buffered:true})`、以及每秒一次 `location.href` 比较（站内导航不 hook `history`）；**忽略** `.ts/.m4s/.ogg-seg`；候选上限 500 与 timing buffer 500 是两个常量；懒挂 `MediaSource` 的信号必须自己触发一次 `schedule()`（否则"load 之后才挂源"的页面永远没有第二份快照）。整段包在 `(() => { try { … } catch(e) {} })()` 里——脚本任何异常都不许影响页面。

- [ ] **Step 3: 对照 harness + 真引擎验证 + 阈值记录（S7）**

`node scripts/probe-parity.mjs`（DOM/网络/定时器全 stub，零联网）真跑两遍注入：三个 fixture 的候选集合与折叠后 `4 / 1 / 2`、`probe-flood.html` 停在 500 且 `truncated:true`、`probe-lazy.html` 的挂载后第二份快照、iframe 零上报、SPA 4→6→8、以及"注入前后每一个页面函数逐字节相同"。再按本 Step 原文在 **macOS WKWebView（JSC）** 跑一次真引擎：`scripts/probe-engine-check.jxa.js`（已入库，第三个参数 `mainFrameOnly` 对应 macOS/Linux 与 Windows 两种注入范围），把 `String(window.fetch)`、`Object.getOwnPropertyDescriptor(window,'fetch')` 与 `window` 自有属性的原文记进 `docs/superpowers/notes/promo-threshold.md`（Windows/Linux 明确标未验证）。折叠的九个形状落成 `the_fold_matches_the_acceptance_table`：dash-single 2 / hls-watch 4 / blog 1 / flat-dash 2 / hls-levels 2 / 20-reprs 2 / siblings 3 / cross-cdn 4 / dash-noblob 1；`siblings` 与 `hls-watch` 是防过折叠的两只眼睛。`PROMO_MIN_STREAMS` 是否从 3 改成 2 是产品决定，本任务不动。
- **R12 评审后的硬约束（Task 12 回炉，`FAIL`）**：(1) 脚本只在主帧运行（`if (W.top !== W) return;`）——Windows 连子帧一起注入而桥没有帧身份，iframe 空快照会把主帧计数替换掉；(2) 计数之后必须做**目录折叠**（同 registrable 内出现清单则该目录及其子层的 init/分片折一条），验收值 DASH 单视频 **2** / HLS watch **4** / 博客单 mp4 **1**，第二组掉到 3 以下是折叠过度；(3) `on_message` 入口加**字节长度闸**（合法上限 ≈ `MAX_CANDIDATES × MAX_ENTRY_BYTES`），注释不许再声称"这一侧不解析过上界"——`serde_json::from_str` 已经分配了整个数组（实测 200k 条 = 6.8MB = 125ms 主线程）；(4) `MediaSource` / `createObjectURL` 回调置位后要 `schedule()`（懒挂源的页面否则永远发不出第二份快照）；(5) stealth 断言改成"与注入前基线串严格全等"，并至少跑一次 **macOS WKWebView 真引擎**（JSC 下 `String(proxy)` 是 `function ProxyObject() { [native code] }`，是比缺名字更强的指纹；harness 只 grep `[native code]` 对发布引擎恒过）；(6) 导出 **`pageprobe::root_host_of(url) -> Option<String>`** 给 Task 13 用，`registrable` 只吃纯 hostname（实测 `registrable("example.com:8080")` 原样返回，会让 `promoSeen` 与计数键折叠粒度错位）。
- **R12 复验判 PASS（锚点 `2564808`）**：九数字验收表在提交内容上实测全中（`dash-single 2` / `hls-watch 4` / `blog 1` / `siblings 3` / `flat-dash 2` / `hls-levels 2` / `root-anchor 1` / `20-reprs 2` / `cross-cdn 3–4`）；**探针不再替换任何页面函数**，真 WKWebView/JSC 实测 `String(window.fetch)` 与注入前基线逐字节相等、`getOwnPropertyNames(window)` 零新增、symbols 恰好 0→1，且 404 的 `.mp4`、XHR 取的清单、懒挂 MSE、`pushState` 后命中内存缓存的请求全部进得来（无丢报）。三条收尾（T12 落地中）：(a) 新增具名出口 `pageprobe::injection() -> (&'static str, &'static str)`，读 `cfg` 开关，关闭时返回 `("","")`——**外壳只准接这一处，不许直接引用 `INJECT_BEFORE`/`INJECT_AFTER`**；(b) 超长载荷被拒时返回 `ProbeReport{ streams: 0, truncated: true }`（全零与"这页没媒体"无法区分）；合法最坏载荷 2,049,522B vs 闸门 2,064,000B，余量仅 14.5KB，**调大 `MAX_ENTRY_BYTES` 会撞闸**；(c) `probe-lazy.html` 用的是合成 `loadedmetadata` 事件，钉的是"我们的监听会响应"，真播放器时机归 §15-S7。接线：JS 侧 `NAV_POLL_MS = 1000` 只是冗余，**原生导航回调必须自己触发一次 `reported` 清零 + 重新判定**（后台标签的定时器会被 WebKit 压到 30–60 秒）。已知项：`1ed8745`/`6525820`/`d5dfabf` 三个提交各自树上编译不过（bisect 洞），共享分支不重排历史；要做逐提交 CI 需先补。

- [ ] **Step 4: 提交**

```bash
git commit --only src/pageprobe.rs assets/probe.js scripts/probe-parity.mjs tests/fixtures/probe-hls.html tests/fixtures/probe-blog.html tests/fixtures/probe-mse.html tests/fixtures/probe-flood.html tests/fixtures/probe-lazy.html docs/superpowers/notes/promo-threshold.md src/lib.rs Cargo.toml Cargo.lock -m "feat(probe): 页面媒体信号统计脚本与去重计数"
```

---

## Task 13: 推荐卡判定（A/B、预算、seen、deny 表）

**Files:**
- Create: `src/promo.rs`, `assets/promo-deny.txt`
- Test: `src/promo.rs`

**Interfaces:**
- Consumes: `sites::{Site, SiteHit, PageKind, classify, site_for_url}`（Task 4 实测语义：`classify` 只在**白名单站的单条资源页或列表页**返回 `Some`；`site_for_url` 只看 host，playlist / 频道主页等是 `classify == None` 但 `site_for_url == Some`）、`settings::{promo_enabled, promo_seen, promo_day}`、`pageprobe::ProbeReport`、`psl`
- Produces:
  - `enum CardKind { Batch, Other }`（Batch = A 型，Other = B 型）
  - `struct PromoInput { url: &str, streams: usize, today: &str, enabled: bool, seen: &[String], day_count: u8 }`
  - `fn decide(input: &PromoInput, deny: &DenyList) -> Option<CardKind>`
  - `fn root_host(url: &str) -> String`（eTLD+1，`psl`）
  - `struct DenyList { fn denies_page(&self, url: &str) -> bool; fn load() -> DenyList }`（读 `assets/promo-deny.txt`，`#` 注释）。**三种行语义**：可注册域（含其子域）、**精确主机**（只关这一个主机，用于"商店页该关、同域媒体子站该开"这一类，如 `apps.apple.com` 关而 `tv.apple.com` 开）、`label.*` 模式（SLD 相同且余下部分是 PSL 真列出的后缀，用于 `google.*`/`yandex.*` 这类几十个 ccTLD 前台）。**判定只用 `pageprobe::{host_of, registrable}` 这一条切分**，promo 侧不许有第二份 URL 解析——R13 的 P1 就是"两处用不同粒度回答同一个问题"。
  - `fn after_shown(settings: &mut Settings, url: &str, today: &str)`：内部依次 `settings.promo_day.roll(today)` → `if settings.mark_promo_seen(&root_host(url)) { settings.promo_day.bump() }`。**它不落盘**——写文件由调用方做 `settings::save(dir, …)`（`nsh_core::data_dir()` 只在引擎线程可用，`promo.rs` 拿不到 dir）。**必须走 `Settings::mark_promo_seen`**（Task 5 已实现去重、空 host 丢弃与 512 FIFO 上界），不要再自己操作 `Vec<String>`（R5 评审的交接项）。**调用契约**：只在"`decide` 或 `decide_manual` 真的开出一张卡"之后调；角标那条路径本身不得调它。同站重复调不会多占名额（去重后 `bump` 不发生）。
- **角标出口（业主已定，`nudge`）**：`streams == PROMO_MIN_STREAMS - 1`（即 2）且其余闸门通过时 `decide` 仍回 `None`，另有一个并列出口（T13 命名，如 `nudge`）回 `true` 供工具栏点亮红点。**必须与 `decide` 共用同一条闸门链**（复制两份条件迟早不同步），**绝不写 `promoSeen`、绝不 bump 日预算**（角标不是展示），`promo_enabled=false` 时必须为 `false`，页面尚未上报过也必须为 `false`（别拿默认 `streams` 推断"有 2 条"）。
- **两张集合的上界（业主已定）**：`nudged` 上界 64、`promo_seen` 上界 **512**，都在 `Settings` 侧同形实现（去重 + 插入序淘汰最老 + 空 host 丢弃），夹在具名动作里（`consume_badge` / `mark_promo_seen`），**调用方不得绕过它自己 push**。理由：`settings.json` 是被整体重写的文件，装机期内随访问站点数线性增长不可接受；而日预算 5 意味着 512 个站要 100 天以上才可能绕回来，被淘汰的站重新获得一次弹出机会是可接受的。
- **deny 表不收成人视频站（业主已定）**：这类站恰好是 m3u8 下载需求最集中的高流量类别，写进随包公开的 deny 文件等于主动砍掉一大块潜在用户，而且那是一条**产品立场声明**而不是技术判断。deny 表只收"绝对没有可下载媒体"的确定集合（密码管理、网页邮箱/协作、网盘、搜索引擎、代码托管、应用商店等），**总量 ≤210**（上界的目的不是"210 是魔法数"，而是防止这张表长成媒体地图；卡在 200 会逼人在"漏掉 Google 的几十个 ccTLD 前台"和"删掉有用的行"之间二选一，那是错的取舍。`label.*` 一行可覆盖几十个前台，所以 210 够用）。

- [ ] **Step 1: 写失败测试**

| 场景 | 期望 |
|---|---|
| 非白名单、streams=5、未 seen | `Some(Other)` |
| 非白名单、streams=cfg::PROMO_MIN_STREAMS | `Some(Other)` |
| 非白名单、streams=2 | `None`（只在手点时显示，见 Step 3） |
| 非白名单、streams=0 | `None` |
| 白名单站的单条资源页（`classify → Some(Single)`）、streams=9 | `None`（走下载面板，绝不弹卡） |
| 白名单站的**非单条页**（`site_for_url → Some` 且 `classify` 不是 `Some(Single)`；含 `/playlist`、`/@chan` 主页、`/@chan/videos`、`twitch.tv/<user>/videos`）、streams=3 | `Some(Batch)`（A 型的判据就是这一条，不要只认 `PageKind::List`） |
| YouTube 的具体单条形态（`youtube.com/watch?v=…`、`youtu.be/<id>`、`music.youtube.com/watch`）、streams=9 | `None`（走下载面板）。**注意不是"YouTube 任意页都 `None`"**：`/@chan`、`/playlist`、`/feed/trending` 必须走上一行的 `Some(Batch)`——早期表格里那句"youtube.com 任意页 → None"与本判据矛盾，会在最主要的站点上把 A 卡永久关死，已废（R4 复核 S6） |
| host 在 deny 表（`github.com`、`google.com`）+ streams=50 | `None` |
| 该 root_host 已 seen | `None` |
| `day_count == 5` | `None`，**且 seen 不增加**（Review Focus：预算挡住不算弹过） |
| `enabled == false` | `None` |
| `a.cdn.x.com` 弹过之后再访问 `b.cdn.x.com` | `None`（同 eTLD+1 只算一次） |
| 脏输入（`streams` 极大 / today 为空串） | 不 panic，按规则正常判定 |

Run: `cargo test promo::` → FAIL

- [ ] **Step 2: 实现 + deny 表**

`assets/promo-deny.txt` 起步内容：主流搜索引擎、代码托管与包管理（github/gitlab/stackoverflow/npm/pypi）、邮件、网盘、银行支付、政务、医疗、新闻社、购物、应用商店——**只写域名本身，不含专业版站点信息**；日预算常量 `5` 放 `cfg::PROMO_DAILY_CAP`。

- [ ] **Step 3: 手动模式分支**

`decide` 之外导出 `fn decide_manual(input) -> Option<CardKind>`：用户手点「媒体」按钮时 **streams ≥ 1 即弹**（含 1–2 条的情况），其余条件照旧。UI 在 Task 15 接。

- [ ] **Step 4: 提交**

```bash
git commit --only src/promo.rs assets/promo-deny.txt src/lib.rs -m "feat(promo): 专业版推荐卡判定与弹出预算"
```

---

## Task 14: 浏览器外壳（标签条 / 工具栏 / 地址栏）（含 S2 开关、S5）

**Files:**
- Create: `src/ui/shell.rs`
- Test: `src/ui/shell.rs`

**Interfaces:**
- Consumes: `sites::classify`、`settings::*`、`cfg::*`
- Produces:
  - `struct TabModel { id: u32, url: String, title: String, favicon: Option<String>, loading: bool, can_go_back: bool, can_go_forward: bool, site: Option<SiteHit>, streams: usize, discarded: bool, last_active_ms: u64 }`
  - `struct Tabs { open(url), close(id), switch(id), mark_discarded(id), revive(id), active() -> &TabModel, keep_live_ids() -> Vec<u32>, record_visit(&TabModel), visits() -> Vec<Visit> }`（`Visit { host, url, title, at_ms }`，上限 100、同 url 去重前插，落 `recent-visits.json`，供 `new_tab_page()` 显示 8 条）
  - `fn set_all_media_muted(&Tabs, bool)`：向每个存活 webview `inject_java_script` 一段 `document.querySelectorAll('video,audio').forEach(m => { m.muted = …; })`；静音状态存 `Tabs.muted_all` 供按钮字态
  - `enum MediaButtonLabel { Idle, Download, Pro, Disabled }` + `fn media_label(tab: &TabModel) -> MediaButtonLabel`
  - `fn address_input_submits(text: &str, engine: SearchEngine) -> Navigation`（`Navigation::{Url(String), Search(String)}`）
  - `pub fn panels_overlay() -> bool`（**平台感知**：Windows `false`、macOS/Linux `true`；nsh 文档定案——Windows 的 webview 是跟随视图的子窗口、"NSH content drawn over it stays under it"，Linux 明写覆盖。Task 21 真机截图只做复核，不做首次判断。**Task 15/16 只读这一个出口**，不许读死值，也不许用"打开面板时隐藏 webview"这种会闪屏的做法）
  - 视图：`tab_bar()`、`toolbar()`、`nav_bar()`、`new_tab_page()`
- **工具栏「媒体」按钮的红点是 `promo::nudge` 的唯一消费点**：面板未开、探针已上报、`nudge == true` 时画 4px 圆点（深浅色主题各一档），不弹浮窗、不抢焦点、不进 Tab 焦点环。**按下即无条件 `promo::consume_badge`**（写 `nudged` 抑制集，**不写 `promo_seen`、不占日预算**）；若随后真开出一张卡，那条卡路径自己走 `after_shown` 记账。
- **本任务负责驱动队列**：`Queue::tick()` 每 `PROGRESS_FLUSH_MS`（250ms）在引擎线程调一次（Task 10 实测：`run_on_main_thread` 在非引擎线程会 panic，所有跨线程回投都汇聚到 `tick()`）。标签切换/窗口失焦**不许**停 `tick()`——停了等于下载进度冻结。侧栏（Task 16）只读快照，不自己排程。
- **两处待接的线（Task 14 的收尾项，按顺序做）**：① `src/ui/shell.rs` 里 `Queue::with_proc(dir, bins, settings.clone(), None)` 的最后一个参数是 cookies 路径——**只在 `account::import_status(&dir) == Loaded` 时传 `Some(account::cookies_path(&dir))`**，否则传 `None`（argv 侧已有 `args.rs::cookies_are_passed_only_when_a_file_exists` 钉住，只需测这个 `Option` 本身）。不接的后果：**导入成功但下载不带 cookie**，用户看到的是一条断链。② 任何调用 `account::import_from_browser(...)` 的入口**必须在引擎线程之外**（它 `proc::run` 阻塞到 `IMPORT_TIMEOUT = 120s`，故意留长给 macOS 钥匙串授权框），进行中按钮置灰 + 显示"正在导入…"，回投走 channel/effect（`run_on_main_thread` 在非引擎线程 panic）。

- [ ] **Step 1: 写失败测试（模型层，不是像素）**

```rust
#[test] fn keep_live_caps_to_active_plus_two_recent()          // S5
#[test] fn label_is_download_for_youtube_single_with_formats()
#[test] fn label_is_pro_for_non_whitelist_with_streams()        // 1–2 条时为 Disabled? 否 → Idle（不自动弹，但可手点）
#[test] fn label_is_disabled_when_streams_zero_on_media_site()
#[test] fn address_treats_domain_and_url_like_as_url()          // "example.com" → https://example.com
#[test] fn address_treats_plain_words_as_search()               // "cat video" → 引擎搜索 URL 含 query
#[test] fn empty_input_does_nothing()
#[test] fn record_visit_dedupes_same_url_and_caps_at_100()
#[test] fn muted_all_flips_and_is_readable_by_toolbar()
```

- [ ] **Step 2: 实现模型 + 视图**

`web_view()` 只给 `keep_live_ids()` 里的标签挂载（其余 `discarded` → 不渲染，切回时以原 URL 重载）；导航回调走 `on_navigation_state_change`；`window_drag(true)` 落在标签条空白，`.window_control(Close/Minimize/Maximize)` 只在 Windows 侧需要；`Ctrl/⌘+L/T/W` 用 `nsh/desktop` 的 `Menu` 快捷键注册。

- [ ] **Step 3: S2 结论落地**

macOS 上确认面板能盖在页面上后，把 Windows 的验证写进 Task 21 的检查清单（CI 起一个 dev build 截图）；在 `shell.rs` 顶部注释里记录：`PANEL_OVERLAYS=false` 时 `ui/panel.rs` 走挤压式布局。

- [ ] **Step 4: 提交**

```bash
git commit --only src/ui/shell.rs src/lib.rs -m "feat(ui): 标签条、工具栏与地址栏外壳"
```

---

## Task 15: 浮窗（清晰度面板 / 推荐卡 / 错误态）

**Files:**
- Create: `src/ui/panel.rs`
- Test: `src/ui/panel.rs`

**Interfaces:**
- Consumes: `sniff::MediaInfo`、`promo::{CardKind,decide,decide_manual,consume_badge,rearm_badge}`、`cfg::PRO_SITE_URL`、`download::queue`、`ui::shell::panels_overlay`（Windows 走挤压腾位、macOS/Linux 走覆盖，两套几何同一个组件）
- **格式提示的唯一出口（Task 11 交接）**：面板底部与侧栏任务行都只许调 `download::finish::playback_hint(fmt, os)`，**不许自己判断编码**；面板在选择变化时算一次存进 `PanelState.hint`（它返回 `String`，不能每帧算）。侧栏那条要在 `correct_extension` 之后用**落盘真实后缀**重算，唯一允许与面板不一致的地方就是那个"容器词"（合并成 mkv / 音频成 mp3），编码与 HDR 结论不会变。
- **`HintKey.format` 与清晰度徽标的对齐方式（Task 11 `991b69e` 定稿，覆盖此前写法）**：`format` 是**小写用户词**，只有 `mp4`/`webm`/`mkv`/`av1`/`vp9`/`hevc`/`hdr`/`dolby vision` 这几种；优先级是 **容器不可播 > 编码不可播 > 动态范围**（`.webm`+vp9 报 `webm`，因为 QuickTime 在解封装就失败；`.mp4`+vp9 才报 `vp9`；文件本来能播时才报 `hdr`/`dolby vision`）。与按钮徽标对齐时**把徽标小写化**（`· AV1` → `av1`），**不要** `format.to_uppercase()`——`dolby vision` 不是 codec tag。上游原串（`hdr10+`、`dovi with hdr`）一律不许进中文句子。
- **不许新增 locale 键**：提示只有 `player.unsupported.{mac,win,linux}` 三个键、占位符恰好一个 `%{format}`，键由 Task 11 返回、**文案由 Task 19 落进两份 locale**（现在两份里都还没有，这是既定分工，不是 bug）。
- **点角标的调用序（Task 13 `3d8643a` 定稿，覆盖此前所有写法）**：读当前 tab 的 `ProbeReport` → **无条件 `promo::consume_badge(settings, url)`**（消费发生在按下那一刻，与面板随后显示什么无关）→ 出卡则 `after_shown`（唯一记账点，手动出卡也算一次展示）→ **只有"点击时该 tab 已经没有 `ProbeReport`（`reported == false`，导航竞态）"才 `rearm_badge`**。**禁止**把 `rearm_badge` 用在"量过但没出卡"的分支上——那会把红点变成可反复点的循环。不许手写 `mark_nudged`（会绕过 64 的上界）。参考实现见 `src/ui/shell.rs:718-727` 与 `:741-746`。
- Produces:
  - `struct PanelState { open: bool, kind: PanelKind, auto: bool, header: PanelHeader, info: Option<MediaInfo>, selected: Option<String>, error: Option<ErrorKind>, hint: Option<HintKey> }`
  - `enum PanelKind { Detecting, Formats, CardBatch, CardOther, Empty, LibraryBroken }`
  - `fn kind_for(state: &PanelState) -> PanelKind`
  - `fn format_buttons(info: &MediaInfo) -> Vec<FormatButton>`（每行 3 个由布局层负责）
  - `fn panel_view(state: &PanelState, on: &PanelEvents) -> impl IntoElement`
  - `struct PanelEvents { on_auto_toggle, on_download, on_rescan, on_dismiss(host), on_update_library, on_open_pro }`

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn single_format_becomes_one_big_button()          // formats.len()==1 → kind_for 走 Formats 但 buttons.len()==1
#[test] fn six_formats_produce_six_buttons_with_ext_tag()  // 按钮标签含 webm/mp4 与 ≈ 大小
#[test] fn needs_audio_merge_marks_plus_note()
#[test] fn card_other_shows_stream_count()                 // 文案参数 count == streams
#[test] fn card_batch_used_for_whitelist_list_page()
#[test] fn auto_off_does_not_autoopen_but_manual_works()   // decide_manual 路径
#[test] fn detecting_state_shows_header_without_formats()
#[test] fn library_broken_state_offers_repair_action()
#[test] fn advancing_clock_past_deadline_ends_the_waiting_frame()   // nsh headless 时钟：`fetch` 永不返回时也必须脱离"解析中"（R7 判定的唯一真测点；若 `app.advance` 在纯 Rust root 下不可用，才授权加 nsh-testing dev-dep，并在报告里说明）
#[test] fn held_spawned_is_required_and_drop_is_documented()        // Spawned 掉线即取消：面板必须持有句柄（`spawn` 处断言或类型层约束）
#[test] fn author_none_hides_the_row_and_empty_media_author_maps_to_none()
#[test] fn site_label_is_never_used_as_a_translation_key()          // 禁 `t!(site_label(..))`
```

- [ ] **Step 2: 实现**

浮窗几何严格按 spec §5.2（宽 340、右缘 = 窗口右缘 − 8、上缘 = 工具栏下沿 + 8、最大高度 = 窗口高 62%、内部 `Scroll`；**锚定按钮的形态在 nsh 0.9 上只在窗口内容根挂载时布局**，经 shell 槽位挂载不布局，故浮层档用固定浮层，`panel_overlay()` 留给根部挂载）；**`panels_overlay() == false`（Windows）时不画锚定浮层**，改为内容区右侧的固定列（320–340 宽），webview 因 `flex_1` 收窄——**同一条渲染路径、只换布局容器**，不要在 `if` 里长第二套界面；文案全走 `t!`；`player.unsupported` 一行 + `format!("{}/?utm_medium=format-hint", cfg::PRO_SITE_URL)` 链接（`PRO_SITE_URL` 无尾斜杠，必须补 `/`）。

Task 7 交给本任务的硬约束（照做，别在 `oembed.rs` 里改）：先画 `pending_header`（`ready=false`）再调 `sniff::oembed::fetch(...)`，**返回的 `Spawned<()>` 必须存在面板 owner 里直到面板关闭**（drop 即取消、永不回调）；回调恰好一次且恒为终态头（`FirstScreen` 已 settle-once，迟到答案不会改写）；`author: None` 隐藏该行、`MediaInfo.author == ""` 映射成 `None`、`thumbnail: None` 保留 64×48 占位；`subtitle` 是站点显示名且**不得**作为 `t!` 的键。首屏字段按实测降级：YouTube 全套；X 只有 `author_name`（端点 301 要跟随）；TikTok 无字段且页面 `<title>` 是营销串 → 标题实际要等 `-J`。

- [ ] **Step 3: 提交**

```bash
git commit --only src/ui/panel.rs src/lib.rs -m "feat(ui): 媒体浮窗（清晰度面板与专业版推荐卡）"
```

---

## Task 16: 下载侧栏

**Files:**
- Create: `src/ui/sidebar.rs`
- Test: `src/ui/sidebar.rs`

**Interfaces:**
- Consumes: `download::queue::{Task,TaskState,snapshot}`、`account`（Task 18 之前先用占位动作）
- Produces:
  - `enum Filter { All, Active, Done, Failed }`
  - `fn row_state_button(state: &TaskState) -> RowAction`（`{ label_key: &'static str, action: Act }`，规则：Pending→`开始`、Downloading→`暂停`、Paused→`继续`、Failed→`重试`、Done→`播放`）
  - **未知大小的行**：`total == None` 时不画百分比条，改显示 `已下 12.3 MB · 1.2 MB/s`（有 `fragments` 时显示 `第 170/340 片`）——这是 R9 对照上游模板定下的契约，漏了它 HLS 任务会看着像卡死。
  - `fn visible(tasks: &[TaskView], f: Filter, query: Option<&str>) -> Vec<TaskView>`
  - `fn badge(tasks: &[TaskView]) -> usize`（进行中的数量）
  - `fn sidebar_view(...) -> impl IntoElement`（折叠态 = 圆形水位气泡，宽度 `320`）

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn filter_active_excludes_done_and_failed()
#[test] fn badge_counts_downloading_and_pending_only()
#[test] fn failed_row_label_is_retry_not_resume()
#[test] fn delete_with_file_flag_removes_task_and_calls_trash_or_delete()
#[test] fn empty_list_shows_empty_state_copy()
```

- [ ] **Step 2: 实现 + 错误详情**

失败行展开显示 `t!(错误人话)` + 可折叠的 `error_raw` 末 20 行；来源站点可点击跳到 `page_url`（新开标签）。

- [ ] **Step 3: 提交**

```bash
git commit --only src/ui/sidebar.rs src/lib.rs -m "feat(ui): 下载侧栏、筛选与状态按钮"
```

---

## Task 17: 设置界面（目录迁移 / 释放空间 / 组件更新 / 外观）

**Files:**
- Create: `src/ui/settings.rs`, `scripts/free-space.md`（口径备忘，可省）
- Test: `src/ui/settings.rs`

**Interfaces:**
- Consumes: `settings::*`、`components::{BinPaths,ensure_installed}`、`store::*`、`sniff::SniffCache`
- Produces:
  - `enum SettingsTab { Downloads, Media, Components, Account, Appearance, About }`
  - 组件检查（不吃 REST API 配额）：`struct LatestCheck { comp: Comp, local: String, remote: String, asset: String }`
  - `fn resolve_latest_tag(repo: &str) -> Option<String>`（跟 302 的 `Location`）
  - `fn asset_names(tag: &str, repo: &str) -> Vec<String>`（抓 `releases/expanded_assets/<tag>`）
  - `fn is_newer(comp: Comp, local: &str, remote: &str) -> bool`（yt-dlp `2026.12.10` 日期式 / qjs `v0.18.0` semver / ffmpeg `b6.1.1` 三种规则）
  - `fn free_space(dir: &Path, keep_parts: &[String]) -> io::Result<u64>`（只管 `cache/`、`logs/`、下载目录里遗留的 `*.part`；**孤儿 `*.tmp` 由 `store::sweep_stale` 在存储层自清**（Task 5 评审项），不要在这里重复实现，也不要把 tmp 计入"可释放"数字）
  - `fn migrate_dir(from: &Path, to: &Path, on_progress: impl FnMut(Migration)) -> io::Result<()>`（复制→校验→删旧，进度含总文件数/已完成/百分比）

- [ ] **Step 1: 写失败测试（Review Focus 4、5）**

```rust
#[test] fn newer_date_tag_detected_as_update()                 // local 2026.08.19 vs remote 2026.12.10 → true
#[test] fn same_version_is_not_update()
#[test] fn ffmpeg_semver_compare_handles_b_prefix()             // b6.0 vs b6.1.1 → true
#[test] fn check_failure_leaves_previous_state()                // 解析不到 tag → 保持"上次检查失败"，不清空、不弹窗
#[test] fn free_space_skips_active_task_parts()                 // 正在下载的 .part 不删、不计入
#[test] fn free_space_counts_cache_and_old_logs_only()          // >7 天或 >5MB 的日志才删
#[test] fn migrate_rejected_while_running()                     // 迁移中第二次发起 → Err(AlreadyMigrating)
#[test] fn migrate_blocks_new_downloads()                       // Settings.migrating.is_some() 时入队被拒
```

- [ ] **Step 2: 实现下载与替换**

下载到 `<file>.part` → sha256 校验 → 原子改名 → 跑一次 `--version` 冒烟 → 失败回滚旧文件；Windows 替换失败重试 5×1.5s，仍失败提示"重启后生效"。

- [ ] **Step 3: 实现六个 tab 的界面**

严格按 spec §5 的朴素纪律；下载目录一行显示当前占用与"迁移中"的转圈文案；「释放空间」按钮旁实时显示可释放量，点完 toast `已释放 X MB`；**没有任何按钮清 cookie / localStorage**；每个组件行只有 `检查更新` 与 `下载更新` 两个动作（无自动下载）。

- [ ] **Step 4: 提交**

```bash
git commit --only src/ui/settings.rs src/lib.rs -m "feat(ui): 设置面板（目录迁移、释放空间、组件更新、外观）"
```

---

## Task 18: 账号导入

**Files:**
- Create: `src/account.rs`
- Test: `src/account.rs`

**Interfaces:**
- Consumes: `proc::run`、`components::BinPaths`、`store`（写 cookies.txt）
- Produces:
  - `enum BrowserChoice { Firefox, Chrome, Edge, Brave, Chromium, Safari }`（`as_arg()`，默认 `Firefox`）
  - `fn import_args(browser: BrowserChoice, out: &Path) -> Vec<String>`
  - `fn parse_netscape(text: &str) -> Result<Vec<CookieRow>, CookieError>`（7 字段校验、只保留 `youtube` / `google` 域）
  - `fn cookie_count(path: &Path) -> usize`
  - `fn clear(dir: &Path) -> io::Result<()>`
  - `fn import_status(dir) -> ImportStatus::{None{..}, Loaded{ rows, at_ms }}`

- [ ] **Step 1: 写失败测试**

```rust
#[test] import_args_has_no_playlist_and_writes_file()   // 断言含 --cookies-from-browser、--cookies、--simulate、--skip-download
#[test] parse_netscape_accepts_valid_and_drops_other_domains()
#[test] parse_netscape_rejects_malformed_line_counts()  // 字段数 ≠7 → CookieError::BadRow(行号)
#[test] cookie_file_mode_is_0600_on_unix()
#[test] clear_removes_file_and_reports_none_state()
```

- [ ] **Step 2: 实现**

写入后立即 `set_permissions(0o600)`（非 Windows）；导入失败映射成三句原因（没装该浏览器 / 浏览器还在运行 / 系统拒绝读取），全部走 `t!`；面板文案与兜底路径严格按 spec §12.1、§12.2。

- [ ] **Step 3: 提交**

```bash
git commit --only src/account.rs src/lib.rs -m "feat(account): 从浏览器导入登录状态与 cookies.txt 兜底"
```

---

## Task 19: 文案完整性、主题与首启体验

**Files:**
- Modify: `locales/en.yml`, `locales/zh-CN.yml`
- Create: `src/ui/first_run.rs`
- Test: `src/i18n_parity.rs`（`tests/` 下）

**Interfaces:**
- Consumes: `nsh_core::prelude::{t!, set_locale, set_color_scheme}`
- **被动更新提示（本任务新增）**：`updater::start(dir, notify)` 已把状态置成 `Published`，但目前只有"关于页"能看见——本任务把它做成一条**可关闭、每版本只出现一次**的轻量提示（位置由 `panels_overlay()` 决定，Windows 走挤压档），文案键 `update.available` / `update.dismiss`，**不许自动重启应用**（安装仍只走 `install_on_quit()`）。审计口径：代码引用而 locale 缺失的真实键只有下一条那 3 个 + `shell.*` 19 个（导航/菜单/地址栏/标签/媒体按钮四态）。
- **必须补的三个键（Task 11 交接，代码里已在用、locale 里现在没有）**：`player.unsupported.mac` / `.win` / `.linux`，**每份语言恰好一个 `%{format}` 占位符**（`t!(hint.key, format = hint.format)`）。中文按业主原话：mac「QuickTime 不支持 %{format} 格式！请在 Finder 中通过其它播放器（如 VLC 等）播放，或下载专业版转码。」；win 同句式改「资源管理器」；linux「需要支持 %{format} 的播放器（如 VLC）」——**linux 那句不许出现专业版**（`HintKey.links_pro == false` 是它唯一的强制点，文案与标志必须同向）。奇偶校验测试要把"代码里出现的键都在两份 locale 里"作为断言，而不是只比两份 locale 互相比。
- Produces:
  - `fn notice_key_for_current_build() -> &'static str`（`NOTICE_VERSION`，改动即重弹）
  - `fn should_show_notice(settings: &Settings) -> bool`
  - `enum EmptyState { NoTabs, NoMedia, NoDownloads, NoComponents, NoWebView2, NoNetwork }` + `fn empty_view(EmptyState) -> impl IntoElement`
  - `fn theme_mode_from(settings) -> ColorSchemeArg`

- [ ] **Step 1: 写 key 奇偶校验测试（先失败）**

`tests/i18n_parity.rs`：解析两份 YAML 的 key 集合（含 `%{...}` 占位符集合），断言完全相同，且 `app.*`、`promo.*`（A/B 两套）、`download.*`、`settings.*`、`components.*`、`account.*`、`player.unsupported.*` 三平台 key、**以及 `error.*` 五个 key（`error.network` / `error.needs_login` / `error.site_login_required` / `error.lib_outdated` / `error.unknown`，来自 `src/error.rs` 的 `t_key()`）** 都存在。注意 `site_label()` 返回的是专有名词，**不得**作为 `t!` 的键（R7 建议 4）。

Run: `cargo test --test i18n_parity` → FAIL

- [ ] **Step 2: 补齐两份文案**

`promo.line`（zh-CN）必须与 owner 原话一致：**"这个站点的视频，用 %{pro} 专业版可免费下载"**；`promo.cta` = "免费下载专业版"；`promo.dontshow` = "不再提示这个站点"。

- [ ] **Step 3: 实现首启须知与空状态**

须知只讲三句：用途限制（下载你有权保存的内容）、无后端零上送、同意按钮（`settings.agreed_notice = NOTICE_VERSION`）；`NoWebView2` 给"安装 WebView2 Runtime"外链（仅 Windows 出现）；`NoComponents` 给「修复组件」按钮（调 `ensure_installed`）。

- [ ] **Step 4: 主题与语言接线**

工具栏地球与主题按钮 → `set_locale`/`set_color_scheme` + 写回 settings；启动时按 settings 恢复，`None` 表示跟随系统。两处类型按 R5 实测结论接：`Locale::parse` **接受**下划线写法并规范化（`en_US → en-US`、`zh_CN → zh-CN`、`de_DE@calendar=gregorian → de-DE`，只有 `english`/空串返回 `None`），所以取值为 `settings.locale.as_deref().and_then(Locale::parse)`，解析不出来就跟随系统；`ThemeMode → platform::Appearance` 必须写三臂 match（两个独立枚举，不能 cast；`set_color_scheme` 的入参是 `Appearance` 而非 `ColorScheme`）。

Run: `cargo test` → PASS（含 parity）

- [ ] **Step 5: 提交**

```bash
git commit --only locales/en.yml locales/zh-CN.yml src/ui/first_run.rs tests/i18n_parity.rs src/lib.rs -m "feat: 双语完整性校验、主题切换与首启体验"
```

---

## Task 20: 应用自更新接线（S4）

**Files:**
- Create: `src/update.rs`
- Test: `src/update.rs`

**Interfaces:**
- **架构更正（实测，覆盖本节原有"自己查 API + 下 tar.gz + 脚本自替换"的写法）**：nsh 0.9 自带自更新，且本项目 `nsh.json` **已经配好** `"updater": { "github": "nextwhale/medioloader-opensource" }` + `"features": ["updater"]`。`nsh-updater 0.9.0` 提供 `Config::check`（拿 manifest 字节判版本）、`Download`（边下边校验）、`install::Installation::{can_install, install, stage, remove_leftovers, delta_base}` 与 `delta`（增量），manifest 走 **`releases/latest/download/latest.json`——不需要 API、没有速率限制、自动跳过 draft/prerelease、不带设备标识**，并用 **ed25519 签名**（`latest.json.sig`，`nsh keygen` 产密钥）；`install` 覆盖 macOS/Windows/Linux。运行时侧入口是 `UpdaterHost`（`nsh-core-0.9.0/src/runtime/updater.rs:68`：`config()` 给 `nsh-updater.json` 字节、`get(url, from, sink)` 做带 `Range` 的分段拉取）+ `app.set_updater(...)`（`core/mod.rs:2842`）。因此：**先把"能否用内置"判清楚，再决定是否保留手写路径**；若能换，删掉自替换脚本/403 降级/`dmg` 分支，只留 UI 出口与 `Unsupported` 文案。`cfg::UPDATER_REPO` 与 `nsh.json` 的 `updater.github` 重复，是漂移源，二选一。CI 侧对应 `nsh update-manifest --key`（Task 21）。
- **落地路线（T20 可行性判定后定稿，零新依赖）**：走 `nsh_core::runtime::prompt_for_update(options)`（`runtime/updater/prompt.rs:61-76`，Rust app 的官方路径；引擎已给 Rust app 装好 `UpdaterOverNetwork::of(network, assets)`，`nsh-engine-0.9.0/src/lib.rs:2957-2963`，host 读 `asset:/nsh-updater.json`、`get` 走平台网络并支持 `Range`）。`set_update_presenter(Fn(&UpdatePrompt)->bool)`（`prompt.rs:85-91`）接管内置弹窗，`UpdatePrompt` 自带 `download(on_progress)` / `install_and_restart()` / `install_on_quit()` / `open_url()`。**删除**：sha256 自实现、macOS 自替换脚本、`dmg`/`tar` 排名与解包、API→抓页面降级、`pick_asset`、直接用 `Download`/`Installation`。**保留**：`UpdateInfo`/`UpdateBadge`/`UpdateState` + 24h 缓存、presenter→notify 出口、`Unsupported` 文案、资产命名表；`~/Downloads` 直接运行的场景在我们 presenter 层把 `can_install` 压成 `false`。自动检查 = 24h 闸门后 `spawn(prompt_for_update(quiet(true)))`；关于页 = `prompt_for_update(default())`。
- **"本机架构没发包"的语义（已定）**：`Config::check` 对 manifest 里缺失的 platform 返回 `Ok(None)`，运行时当"已是最新"、presenter 不触发。**自动检查接受静默**（不打扰是对的）；但**关于页的显式"检查更新"不许对未发布架构说"已是最新版本"**——允许一次廉价探测：`proc::run(curl -fsS <latest.json>)` + `serde_json` 看我们的 platform key 在不在，**只用于决定措辞**（"此平台暂无发布版本" vs "已是最新"），任何失败一律回退"已是最新"，**永不据此声称有更新、永不驱动下载、不验签**（它不是安全决策，注释要这样写）。探测只在显式点击时发生，不进 24h 自动路径。
- **`platform key` 与产物文件名不同形**：`nsh package --arch arm64` 出 `…-macos-arm64.tar.gz`，而 `nsh_updater::platform()` 给 `macos-aarch64`（`lib.rs:754-765`），归一靠 `nsh update-manifest`。`updater.rs` 里要留注释 + 一条映射表测试，Task 21 用 throwaway tag 实测。
- **密钥**：`nsh.json` 加 `updater.publicKey`（`nsh keygen keys/update` 的 `.pub`）；**私钥不进仓库**，生成与存放位置写进 `CONTRIBUTING.md`；`set_update_presenter` 接管后内置 UI 不再弹（需真机确认，标"未验证"则进 Task 21）。
- Consumes: `nsh_core::runtime::{prompt_for_update, set_update_presenter, UpdatePrompt}`（**不新增 `nsh-updater` 直接依赖**——它会拉 ed25519-dalek/sha2/semver/thiserror/base64/flate2/tar/zip/zstd 含 C 构建，且配置字节要自己读）；`proc::run`（仅用于关于页那一次 `curl -fsS latest.json` 措辞探测）；`store::*`（24h 缓存落盘）。
- Produces:
  - `struct UpdateInfo { version: String, notes: String, url: String, can_install: bool }`
  - `enum UpdateBadge { None, Available(String), Downloading(f32), ReadyToRestart }`
  - `fn pick_asset(manifest: &Manifest, os: &str, arch: &str) -> Option<Asset>`
  - `fn badge(tasks_active: bool, state: &UpdateState) -> UpdateBadge`
  - `fn check_now() / download(on_progress) / install_and_restart() / open_release_page()`

- [ ] **Step 1: 写失败测试**

```rust
#[test] fn manifest_picks_matching_os_and_arch()          // 夹具含 macos-arm64 / macos-x86_64 / windows-x86_64 / linux-x86_64
#[test] fn older_or_prerelease_offers_nothing()            // Review Focus：draft/prerelease 不推
#[test] fn badge_suppressed_while_tasks_active()
#[test] fn cannot_install_falls_back_to_open_page()        // can_install=false → 返回打开动作而非报错
#[test] fn sha_mismatch_returns_error_and_keeps_old_files()
#[test] fn notes_use_current_locale_when_present()
```

- [ ] **Step 2: 实现 + 接线**

启动 +10s 后检查（在组件检查之后），每 24h 一次，设置 → 关于 一个手动按钮；`install_and_restart` 前若队列有活动任务 → 显示"下载完成后会提示重启"，不打断。

- [ ] **Step 3: 提交**

```bash
git commit --only src/update.rs src/lib.rs -m "feat(update): GitHub Releases 自更新接线与角标状态"
```

---

## Task 21: README、发布流水线与平台验证（S2/S3/S6/S8/S9）

**Files:**
- Create: `README.md`, `README.zh-CN.md`, `CONTRIBUTING.md`, `.github/workflows/release.yml`, `docs/superpowers/notes/spike-results.md`
- Test: `scripts/check-artifacts.sh`（产物命名自检）

**Interfaces:**
- Consumes: 前面所有任务的产物；`nsh package`、`nsh update-manifest`、`gh`、`hdiutil`、`codesign`

- [ ] **Step 1: 写 release.yml（严格按 spec §13.2 七步）**

matrix：`macos-latest`（跑两次 package：`--arch arm64`、`--arch x86_64`）+ `windows-latest` + `ubuntu-24.04`（best-effort，失败 `continue-on-error: true`）。每步：`fetch-components.sh` → `nsh package` → **拷 bin → 重签** → 归档（mac 每架构各出 tar.gz + `.dmg`；win 出目录 zip，Inno 的 `.iss` 后处理加 `bin/`；linux tar.gz）→ `nsh update-manifest` → `gh release upload`。

- [ ] **Step 2: 产物命名自检**

`scripts/check-artifacts.sh <dir>`：断言每个文件名都匹配 `^MedioLoaderLite-[0-9]+\.[0-9]+\.[0-9]+-(macos-(arm64|x86_64)|windows-x86_64|linux-x86_64)\.(dmg|zip|tar\.gz)$`（自更新 tar.gz 必须严格匹配 `nsh update-manifest` 能读的名字），不匹配就退出 1。
- **updater ↔ CI 的资产契约（Task 20 定，`check-artifacts.sh` 必须同口径）**：自更新只认 `MedioLoaderLite-<version>-<os>-<arch>.<ext>`；`ARCH` 映射 `aarch64 → ["arm64","aarch64"]`、`x86_64 → ["x86_64","amd64"]`（**CI 恒发 `x86_64`，`amd64` 只作受入别名**）；扩展名优先级 `tar.gz > zip > dmg`，**`.dmg` 只用于手动安装、不进自动更新路径**；找不到本架构资产时必须是"暂不支持 + 给 release 页"，**绝不回退到别的架构**（选错架构的后果是用户拿到起不来的二进制）。CI 里必须有一条"同一 release 同时含 `macos-x86_64` 与 `macos-arm64` 时，x86_64 机器选前者"的断言——这是最容易写反的地方。另：这套名字还要与 `nsh update-manifest` 能读的格式一致（上一条就是这个约束），Task 21 里若两者冲突，**以 `nsh update-manifest` 为准**并回改 `cfg::UPDATER_REPO` 侧的解析。

- [ ] **Step 3: 三平台各跑一次并记录结论**

在 `docs/superpowers/notes/spike-results.md` 写死四条：S2 Windows 浮层是否盖得住（决定 `PANEL_OVERLAYS`）、S3 bin 定位、S6 Linux 依赖是否够新、S8 交叉打 x86_64 是否成。任何一条不通就按 spec §15 的"不通怎么办"落地改动，并把结论回写进 spec 对应节。
- **Task 21 真机清单（各任务留下的"代码修了 ≠ 观测过"，写进 `spike-results.md`，逐条给证据或明标未验证，不许因测试绿就勾掉）**：
  ① 两档布局与卡片态截图（浮层档固定右上角 / 挤压档 340 列；Formats、CardBatch、CardOther、Empty、LibraryBroken 各一张 + 侧栏"长列表"与"折叠态水位气泡"各一张）——**`Scroll` 必须给确定高度这条约束在测试层防不住**（Task 16 实测：把确定高度换成 `flex_1` 的变异仍 GREEN），只有截图能证；
  ② **SPA 累计复写**：真 webview 里开 pushState 型站点（X / YouTube 首页），先角标亮，再点进一条时间线条目，观察 **≤1.5s 是否复亮**（复亮即 `href` 过滤或 JS 清集失效）；
  ③ **关窗后队列静止**：macOS 关掉最后一个窗口但进程存活（`applicationShouldTerminateAfterLastWindowClosed` 为 false），观察 `tasks.json` 的 mtime 与进度是否继续推进——静止说明 ticker 的 owner 仍挂在窗口内容上；
  ④ Windows 挤压档下**面板 + 侧栏并存**的宽度行为（660 列并排是否可接受，或按已定策略折叠）；
  ⑤ 自更新端到端：throwaway tag 上验证 `nsh package` 产物名 `…-macos-arm64.tar.gz` 与 manifest platform key `macos-aarch64` 的归一、签名 `latest.json`/`.sig` 校验、presenter 接管后**只弹一个**、`/Applications` 下真替换与 `~/Downloads` 下拒绝自替换；Windows/Linux 安装、公证 DMG 与 tar.gz 同 bundle 一致性仍未验证；
  ⑥ `nsh package` 整包体积在加 dev-dep 前后对比（`cargo build --release` 已证明逐字节同哈希、`rquickjs/zstd/zip` 未进发布图，这条只补包级证据）；
  ⑦ 真 SIGKILL 下子进程组是否留孤儿（`Drop`/`shutdown` 都不跑的场景）；
  ⑧ §15-S7 真站点 15–20 例的**折叠后**媒体地址条数（含带 iframe 与懒挂 MSE 两类），据此决定是否调 `PROMO_MIN_STREAMS`；
  ⑨ Linux（WebKitGTK）/ Windows（WebView2）引擎上的探针注入与浮层层级。
  ⑩ **Windows 小屏与窗口尺寸恢复**：侧栏 + 面板并存时 `MIN_WINDOW_WIDTH = 1020`（1366×768 下页面主体是否被挤到看不见），以及上次窗口尺寸小于该下限时 `min_size` 与恢复尺寸的冲突行为。
  ⑪ **品牌 mark 的真机栅格化**（Task 14 只到 headless 的节点 kind/bounds/corners，读不到像素）：1280×800 新标签页深浅各一张，确认 **X / TikTok 的黑底方块在暗色下有边界、YouTube 的白底方块在亮色下有边界**，以及 44pt 圆角 ring 与 mark 自身圆角的接缝不难看；顺带确认 `svg_markup` 在 Windows/Linux 的 svg 后端能出图。

- [ ] **Step 4: 写 README（第一屏就要有）**

必须包含：一句话定位；**支持 7 站的清单**（从 `sites::single_selector_hosts()` 生成或手抄，二者需一致）；**明确不做**（批量/列表/直播/转码/其它站）；macOS 14+ 与 WebView2 要求；未签名说明（macOS"右键 → 打开"、Windows"更多信息 → 仍要运行"）；Privacy 段落（无后端、零上送、无埋点、数据都在本机）；第三方许可指引；开发上手（装 nsh → `bash scripts/fetch-components.sh` → `nsh run` → `cargo test`）。

- [ ] **Step 5: 跑一次 throwaway tag 验证自更新链路（spec §17.6）**

打 `v0.1.0-throwaway` 触发 workflow → 确认 `latest.json` 与资产齐全 → 在 macOS 上装一次，改 `version` 再发一次，确认端上能检测到（此步通过后自更新才算真完成）。

- [ ] **Step 6: 提交**

```bash
git commit --only README.md README.zh-CN.md CONTRIBUTING.md .github/workflows/release.yml scripts/check-artifacts.sh docs/superpowers/notes/spike-results.md -m "docs+ci: README、双语说明与 GitHub Releases 发布流水线"
```

---

- [x] **Step 7: 发布前的许可合规收口（阻塞项，Task 2 评审遗留）**

`THIRD_PARTY_LICENSES.md` 现在只有 repo / tag / 资产名 / SHA-256，还不足以对公众分发。发第一个正式 release 之前补齐四条：

1. **许可证全文随包**：yt-dlp 的官方 exe 是 PyInstaller 构建、含 GPLv3+ 代码 → 抓 `GPL-3.0.txt` 全文进 `LICENSES/`；quickjs-ng 是 MIT，MIT 要求分发时附带许可全文，也要抓进来。
2. **源码对应**：从 yt-dlp release 一并抓 `yt-dlp.tar.gz` 与其中的 `THIRD_PARTY_LICENSES.txt`（列出 PyInstaller 打进去的 GPL 组件），把这份清单与获取途径写进文档；FFmpeg 侧写明构建脚本与对应源码位置，并按 GPLv3 §6 的形式给出"可按要求提供源码"的书面声明。
3. **版本来源核实**：ffmpeg-static 的 macOS `README` 资产声称 8.0，而二进制自报 `6.1.1-tessus`（evermeet 构建）→ 文档以**二进制自报版本**为准，并在 CI 加一步断言 `ffmpeg -version` 首行与记录版本一致，防上游偷换构建。
4. **全部进脚本**：以上抓取都写进 `scripts/fetch-components.sh`（可重复、不手改生成物），release job 里加 `sha256sum -c` 复核。

---

## 完成定义（DoD）

一次发布前逐条过：

1. `cargo test` 全绿；`nsh check`（若有 TSX 才需要，本项目应无输出）与 `nsh package --target macos/windows` 均成功。
2. 新机器（干净 macOS 14、干净 Windows 11）上：装好 → 打开 YouTube 视频 → 浮窗出标题（<1s）→ 出清晰度（<20s）→ 1080p 下载完成、文件存在、`Done` 无转码步骤；选了 `.webm` 时能看到 owner 那句 `player.unsupported.mac`。
3. 访问一个非白名单视频站：命中 ≥3 条流才弹卡，卡片数字与实际一致；访问 GitHub / 搜索引擎不弹；同站不再第二次弹；改日再弹。
4. 断网点「检查更新」「下载更新」：无崩溃、无静默清空调查、按钮仍在。
5. 抓包（或日志）确认：除 GitHub 与用户自己访问的页面外，**无任何第三方请求**（favicon 必须来自站点自身）。

---

## 变更记录（业主 2026-12-13 追加）

| 改动 | 落点 | 说明 |
|---|---|---|
| 主窗口 1280×800、新标签页改成站点网格 + 空态三步引导、磁贴用内嵌品牌 mark | Task 14 | 已交付（simple-icons CC0，`NOTICE` 署名，无 favicon 服务） |
| 首页「免费下载专业版」比周围说明大 1 号并加下划线 | Task 14 | `shell.rs::pro_note_view`，spec §8.5 |
| **删掉"显示专业版提示"总开关，推荐卡固定显示** | Task 13 / 15 / 17 | `Settings::promo_enabled` 与 `PromoInput::enabled` 一并移除（不是留字段不用），设置页去掉"推荐"一节 → 5 节；spec §8.1.6 已改写 |
| 工具栏 ⚙ 左侧增加深浅色切换按钮，**默认浅色** | Task 14 / 17 | `settings.rs::{next_theme, theme_toggle}`，`ThemeMode` 默认改 `Light`；`System → Dark` 是单向出口（引擎读不到系统方案），spec §11 |
| Shorts 在本应用与 Safari 里都报"视频无法播放" | 不修 | 见 spec §15-S10：WebKit 在本机解不了 shorts 的自适应流，与 cookie/consent 和本应用配置无关；下载路径不受影响 |
| **发现：Task 15 的浮窗从未挂载**（`lib.rs` 传 `panel: None`，`media_request` 无人读） | Task 15 补集成 | 后果是点「媒体」/「下载」没有任何可见反应，DoD 第 2、3 条不可能通过。补：`PanelOwner` 进 `App()` 组件体、`effect` 消费 `media_request` 与探测答案、`panel_slot` 挂进 `ShellSlots.panel`、面板控件加 test id、`tests/panel_mount.rs` 三条集成测试 |
| 挂载后的三处补刀：启动即铺装内置组件、下载任务带上用户语言、把「下载」与格式提示钉在浮窗底部 | Task 5 / 15 | `lib.rs::install_bundled`（此前只有面板「更新」会装，新装机器第一次下载必失败）；`DownloadSpec.sys_lang` 用 `settings.locale` 否则 `element::locale()`，留 `None` 会让 `args.rs::subtitle_lang` 静默不要字幕；`panel.rs::footer/footer_height` 把主操作移出滚动区（40 多行清晰度时按钮原本在折叠线以下） |
| **补做 spec §9.2 的组件更新**（Task 17 当时漏了整节） | Task 17 / 2 | 新模块 `src/components/update.rs`：`HEAD releases/latest` 跟 302 拿 tag → `GET releases/expanded_assets/<tag>` 判资产 → 校验值优先取上游 `SHA2-256SUMS`/`<asset>.sha256sum`、取不到再退 GitHub 的 `clipboard-button-sha256`（实测 quickjs-ng 与 ffmpeg-static 不发自带校验文件）；下载到 `bin/<name>.part` → 平台自带工具算 SHA-256（`shasum -a 256` / `sha256sum` / `certutil`，**不加依赖**）→ 冒烟跑 `--version` → 原子改名；Windows 改名失败重试 5×1.5s，仍失败留 `.part` 由下次启动 `finish_pending` 落地。设置 → 组件 三行（媒体解析库 / 脚本引擎 / 合并工具）各带 `检查更新` / `下载更新` / 进度条 / 上次检查时间，另有 nightly⇄stable 通道下拉（默认 nightly）。**只有按钮会写 `bin/`**；`update::sweep` 按 §9.2 的后台策略在启动 +10s 与每 24h 跑一次，产出只有行内文字与 ⚙ 上一个小圆点（`update_available` 要求"更新且可校验"才亮）。 |
| §9.2 的两处有意偏离 | Task 17 | (1) 上游资产名走新的 `components::release_asset`，不是包内改名后的 `asset_candidates`——yt-dlp 的 macOS 资产上游只有一个 `yt-dlp_macos`（universal2，打包时复制成 arm64/x86_64 两份），ffmpeg 的 Windows 资产没有 `.exe`；(2) 冒烟测试放在改名**之前**跑（spec 写的是改名后失败再回滚），这样线上名字永远不会指向一个没跑起来的二进制，保证更强、还省掉回滚分支 |
| Windows 挤压式右列在面板关闭时仍占 340px | 待 Task 21 | `ShellSlots` 只看有没有 panel 元素、不知道面板开没开；真机跑 Windows 截图时要么让 `slot()` 关闭时返回 `None`，要么接受空列 |
| **Task 21 Step 7 许可合规收口** | Task 2 / 21 | ① yt-dlp 的对应源码真进包：`build/vendor/yt-dlp-<tag>.tar.gz` + `gpl-3.0.txt` 拷进每个产物（macOS `Contents/Resources/vendor/`，Windows/Linux `vendor/`），清单由 `fetch-components.sh --print-vendor` 生成；`check-artifacts.sh` 解包每个压缩包，缺文件、或包内源码的 SHA-256 与包内 `THIRD_PARTY_LICENSES.md` 记录不符，就拒绝发布。② FFmpeg 不假装有可复现源码：通知里只写二进制自报的版本、`configuration:` 行和 README 里逐库的上游地址，`NOTICE` 给出 GPLv3 §6(b) 三年书面承诺（经 issue tracker 索取）；原来"对应源码已随包/可从上游取"的断言全部删掉。③ `fetch-components.sh` 补 `--print-vendor`、`--notice-only`（离线重生成通知，不动 `src/components_gen.rs`），ffmpeg 的 LICENSE/README 也落进 `build/vendor/`；生成器现在给 `components_gen.rs` 写 SPDX 头。④ CI 新增 `check` job（fmt / clippy / test / `nsh check`）作为 build 的 `needs`；`NSH_VERSION` 由新增的 `scripts/check-nsh-version.sh` 断言（同时校验 `nsh.json` 范围）；`check-artifacts.sh` 加 ffmpeg 自报版本断言与 `build/{bin,vendor}/*.sha256` 复核，macOS/Windows build job 用 `--bundles-only` 在本机先跑一遍。⑤ 有意偏离：Step 7 第 1 条的 `LICENSES/` 改为包内 `vendor/`；第 2 条 FFmpeg 侧取不到可复现源码，按 §6(b) 承诺处理而不是写一句做不到的话。 |
| 直播不再当可下载单条 | Task 4 / 6 | `sites.rs` 摘掉 `youtube /live/<id>` 与 `x /i/spaces/<id>` 的 `Single` 判定（落回推荐卡），`sniff::parse_dump` 另加 `is_live` / `live_status=="is_live"` 守卫——`watch?v=` 形态的直播与点播同形，只有 `-J` 结果能分辨；`was_live` 仍可下。spec §7.1 的表与规则随之改写，README 的"No live recording"从此刻才为真 |
| 自更新接成可用 | Task 20 | `UpdateStatus` 换成真实状态机（`Checking/UpToDate/NotPublished/Available{version,can_install}/Downloading/Ready`），廉价的 manifest 探测在类型上就不可能产出 `Available`——此前 `settings.rs:256` 把"本架构有发布"直接渲染成"发现新版本，退出时安装"；接上 下载更新→进度→重启安装/退出时安装，`can_install=false` 时给"打开发布页 + 原因"；`install_blocker` 的位置规则改为仅 macOS（否则 Windows/Linux 正式包全被判"开发版"而永远禁掉自更新）；`armed_prompt()` 让重启后从 `update.json` 恢复的 Ready 是真按钮。新增 `tests/update_flow.rs` 四条（只种状态文件，不碰网络） |
| 浮窗与安全的两处小修 | Task 15 / 7 | 缩略图是远端答案里唯一被"取用"而非"打印"的字段，新增 `remote_image` 只放行 `https://`（此前无 capabilities 时 `file:` 与任意主机照收）；`tests/panel_mount.rs` 补 `the_picked_format_lands_on_disk_and_the_row_finishes`——假 `bin/yt-dlp` 认 `-J` 与 `-o` 两种调用，真 spawn、真写文件，断言文件落在选定目录且行不再停在下载中（DoD 2 的落盘那半此前无测试） |
| 队列两项按业主决定不做 | — | 业主 2026-12-13"下载任务不用做太好"：`pause` 丢弃 `kill()` 结果导致已完成的子进程被记成"已暂停"并可能重下；`report.already` 进兜底链 + `scan_output` 大小写敏感与占位逻辑不一致。两项证据与位置记在 `docs/CODE_REVIEW.md` §2，不在本轮范围 |
| **账号导入接成完整界面,Firefox 整族移除** | Task 18 | 业主 2026-12-13"不考虑 firefox":`BrowserChoice` 干净删掉变体/参数/标签与默认值,默认 Chrome,可选 Chrome/Edge/Brave/Chromium/Safari。代价写进 §12.1 —— Chrome 系在 Windows 127+ 有 app-bound 加密,能不能读要逐平台验,所以**手动 `cookies.txt` 兜底从可选项变成必需品**。面板一处 `account_body` 被两处复用(登录墙、墙清除后的网格底部),画全:浏览器选择、导入(单飞锁)、`sign_in_hint`+`open_login`(系统浏览器,`utm_medium=account-hint`)、状态行、失败原因、`quit_hint`、手动导入(`account::import_path`,先量大小再读,失败归闭合枚举)、清除(`account::clear`)。README 两份原写"在设置里导入",改为如实描述面板 |
| TLS 与 cookie 互斥、oEmbed 采信收紧、探针判重改线性 | Task 6 / 7 / 12 | 业主定:"带 cookie 的元数据读恢复证书校验,不带的保留 §7.2 容错"——此前 `--no-check-certificates` 恒定出现,而同一条调用会送 `--cookies`,中间人可一次拿走登录态并编造格式列表。oEmbed 只接受 2xx + 最终 host 仍是所请求端点(X 的 `publish.twitter.com→publish.x.com` 记为唯一允许的一跳)+ body ≤ 64KiB。`distinct_keys` 的线性 `contains` 改集合(500 条 × KB 级 memcmp 跑在应用线程上,条数由页面决定)。§7.2 的 argv 块同步改写 |
| 嗅探路径不再读盘 | Task 18 | `import_status` 会数 `cookies.txt` 行数,原先挂在 `Sniffer::run` 上等于每个页面一次引擎线程 IO;改为启动后一次性后台播种,导入/清除各自直接写标志(值只在这两处变) |
