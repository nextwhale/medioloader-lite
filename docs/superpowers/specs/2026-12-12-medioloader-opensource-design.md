# MedioLoader Open（开源版）设计文档

- 日期：2026-12-12
- 状态：**已批准**（owner，2026-12-12）；实现计划见 `docs/superpowers/plans/2026-12-12-medioloader-lite.md`
- 产品名：**MedioLoader Lite**（owner 已定），bundle id `com.medioloader.lite`
- 代码目录：`medioloader-opensource/`（本文件所在仓库根）
- 参照物：`../medioloader-desktop`（专业版，Electron + Vue3，闭源）。**只借鉴功能与流程，不借鉴它的界面实现，不共享它的代码或站点清单。**
- 修订：2026-12-12，按独立 builder 评审修正事实（§3.4/§3.5/§9/§10/§13）并收紧推荐卡规则（§8）

---

## 1. 意图与为什么

一个**免费、开源、只支持 YouTube** 的桌面"下载浏览器"：用户像用浏览器一样逛 YouTube，右上角浮窗列出可选清晰度，点一下就下到本地。访问其它视频站点时，同一位置换成一张**专业版推荐卡**，把用户送到专业版官网。

它存在的目的，按优先级：

1. **为专业版（MedioLoader 桌面版）引流**：开源版是漏斗上端，专业版是变现端。非 YouTube 站点的嗅探能力**只在专业版有**，开源版每次遇到这种站点都要提示一次。
2. **建立知名度与信任**：开源 + 无后端 + 零上传，是"敢装"的理由，也是 Reddit / V2EX / Hacker News 上能被推荐的理由。
3. 顺带做一件好事：给普通用户一个比命令行 yt-dlp 容易得多的 YouTube 下载器。

**成功长什么样**：一个不懂终端的用户，下载、双击、装完，30 秒内下到第一个 YouTube 视频；访问一个非 YouTube 的视频站时，看到一次专业版提示，并且**不觉得被骚扰**。

### 反目标（做成了也算失败）

- 做成"全站点下载器"——把专业版的核心卖点开源掉。
- 界面做得精致好看——竞品可以直接搬走当壳。够用、朴素、略糙是刻意的。
- 把专业版的站点清单（`sites_manual.json` / `sites_generated.js`）任何形式的子集带进本仓库——那是专业版的资产，且开源等于公开。
- 把 Google 账号登录搬进内置浏览器——技术上不可行（见 §3.4），且这是专业版的差异点之一。
- 任何形式的用户行为统计或埋点——开源版一旦有埋点，"无后端、零上传"的信任卖点就没了。引流效果靠官网链接的 UTM 参数衡量（§8.4），不靠本地上送。

---

## 2. 目标与非目标

### 目标（v1 必须有）

| # | 能力 | 说明 |
|---|---|---|
| G1 | 仿浏览器外壳 | 多标签、地址栏、后退/前进/重载、新标签页、搜索引擎、全局静音、全部暂停/继续 |
| G2 | 媒体浮窗 | 白名单站点（§7.1）单条资源的清晰度面板；信息结构与状态机照搬专业版 `SniffPopup.vue` 的 YouTube 段，视觉自己画（§5.2、§7） |
| G3 | 下载队列 | 并发 3、暂停/继续/重试/删除（可选删文件）、去重、重启后恢复 |
| G4 | 下载列表侧栏 | 进度、速度、大小、来源页、右键菜单（播放/打开目录/删除）、清空已完成、状态筛选 |
| G5 | 专业版推荐卡 | **A 型**：白名单站点的批量/列表页；**B 型**：非白名单站点且页面确有媒体资源。可永久关闭单站，每天总量封顶（§8） |
| G6 | 设置 | 下载目录**固定在系统「下载」下的 `MedioLoader Lite/`,不可改**(业主 2026-12-14 定,因此也没有迁移这一项)、搜索引擎、自动嗅探、语言、主题;另有「释放空间」。**没有**「MP4 兼容转码」——本版不做转码;字幕开关也不做(字幕按 §7.3 跟随用户语言,默认开) |
| G7 | 组件更新 | 媒体解析库 / 脚本引擎 / 合并工具 三行，从各自 GitHub Release 检查并下载，界面有手动"下载更新"按钮（§9） |
| G8 | 应用自更新 | 直接对比本仓库 GitHub Releases（§10） |
| G9 | 多语言 | 内置 en（默认+回退）、zh-CN/zh-Hans 与 fr、pt、es、ja、ko、ar、hi、vi、id 共 11 门；框架级 i18n，加语言是纯文案工作（§11） |
| G10 | 深浅色 | 跟随系统 / 强制浅色 / 强制深色，运行时切换；**默认浅色**，工具栏 ⚙ 左侧一个图标按钮一键浅⇄深（§11） |
| G11 | 账号导入 | 一键把已有浏览器里的登录态导成 cookie 文件喂给下载器（YouTube 为主，Instagram / X 亦受益）（§12） |
| G12 | 站点白名单 | 7 站：YouTube、TikTok、X、Instagram、Twitch、Vimeo、Reddit；**只下当前这一条**，批量 / 列表 / 频道 / 直播一律不做（§7.1、§7.6） |

### 非目标（明确不做）

其它站点（快手、B 站、Facebook、Dailymotion、短剧站…）的嗅探与下载；**播放列表 / 频道 / 主页 / 合集 / tag 页的批量下载**；直播录制；**任何转码**（remux、重编码、MP4 兼容处理，owner 已定）；系列剧/分集；付费、额度、账号、邀请、定价页；锁屏与隐私改名；去广告；浏览器指纹伪装；Cloudflare 挑战处理；插件/脚本；后端服务与任何数据上送；移动端；Mac App Store / Microsoft Store 上架；命令行工具。

---

## 3. 约束

### 3.1 技术栈（已定）

Rust + **Native Shell（nsh）**，用 `nsh init --template rust` 的全 Rust 模板：UI、状态、逻辑都是 Rust（`nsh_core` / `nsh_base`），**不引入 QuickJS、不写一行产品 TSX**。理由：界面朴素、无 Web 前端产物可被搬走，且业务逻辑本来就在 Rust。

- nsh 版本钉在 `nsh.json`：`"nsh": ">=0.9, <0.10"`。它是 pre-1.0，API 会变，必须锁。
- nsh 本身 Apache-2.0（Longbridge）；本项目以 GPL-3.0 发布，Apache-2.0 许可的运行时与 GPL-3.0 应用兼容（nsh 作为库被链接，不构成反向侵权）。

### 3.2 平台下限（nsh 决定，不是我能选的）

| 平台 | 运行时要求 | 对发布的影响 |
|---|---|---|
| macOS | **14+**；WKWebView | 专业版（Electron）支持更老的系统，开源版不支持；README 要写 |
| Windows | 10 1809+，**需 WebView2 Runtime** | 缺失时 `web_view_available()` 为 false 或 `onError` 给 `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` → 必须有兜底页引导装 Runtime |
| Linux | **GTK 4.14+、Pango、WebKitGTK 6.0**；AppImage 不带 GTK/WebKitGTK | 老发行版直接没有页面 → Linux 只做 best-effort（§13.4） |

### 3.3 许可与分发

- 我们的代码 **GPL-3.0**（`LICENSE` 全文 + 每文件 `SPDX-License-Identifier: GPL-3.0-only` 头 + `NOTICE`）。
- 内置的 yt-dlp **官方单文件可执行**内含 PyInstaller 打包的 GPLv3+ 代码（yt-dlp 源码本身是 Unlicense）；ffmpeg 静态构建同样带 GPL 组件。处理办法：以**独立子进程二进制聚合分发**（我们的程序通过 argv 调用它们，不链接、不修改、不内嵌进我们的可执行文件），随包与 README 提供 `THIRD_PARTY_LICENSES.md`，列明各二进制的来源 release、版本、许可证与获取源码的途径。这是 yt-dlp GUI 类项目的通行做法。
- `THIRD_PARTY_LICENSES.md` 由 `scripts/fetch-components.sh` 在抓二进制时**自动生成**（上游 repo、tag、资产名、sha256、许可证来源），人工维护必然过期。ffmpeg-static 的资产旁就带 `<name>.LICENSE`，直接取用。
- **不内置 `ffprobe`**（ffmpeg-static 没有这个资产，实测 b6.1.1 只有 `ffmpeg-*`；yt-dlp 把它列为"强烈推荐"而非必需）：MP4 兼容检测改为解析 `ffmpeg -hide_banner -i <file>` 的 stderr 流信息，少一个二进制、少一条许可链。
- 不搬运专业版任何代码、资源、站点表、图标。

### 3.4 内置浏览器的登录限制（决定形态的约束）

- Google 对非 Chrome 引擎的 accounts 域名有 bot 检测，专业版自己也是撞了墙才改成"系统浏览器登录 + 导入 cookie"（专业版 commit `75ecfa3 feat(browser): Google/YouTube 登录改用系统浏览器并导入 Cookie`）。
- nsh **没有 cookie 读写 API**，内置浏览器无法注入登录态。
- 结论：内置浏览器**永远以未登录状态浏览**；需要账号的内容走 §12 的 cookie 导入，只服务于下载，不服务于浏览。这条同时是专业版的卖点（"在应用内登录并浏览订阅/历史 = 专业版"）。
- 附带事实：nsh 的 webview 站点数据（cookie/localStorage/IndexedDB）持久且跨标签共享，所以未登录浏览也会留痕。**已定（owner）**：开源版**不提供清除网页站点数据**——它的目的是释放空间，清掉 cookie 会让用户每次重开站点重填同意与偏好，得不偿失。释放空间只清本应用自己的 `cache/` 与残留 `.part`（§12.3）。隐私文案因此只写两句真话：本程序无后端、不上传任何数据。

### 3.5 YouTube 侧的运营约束（实测得出）

- YouTube 现在需要外部 JS 引擎跑签名/挑战脚本（yt-dlp EJS）。**官方 PyInstaller 二进制已内置 ejs 脚本，引擎要自备**：`--js-runtimes quickjs:<绝对路径>`（文件名必须是 `qjs` / `qjs.exe`）。
- 实测（2026-12-12，本机，单条视频的单次观测）：同一个 qjs 引擎配 2026.08.19 的 yt-dlp 报 `TypeError: not a function` 解签失败，配 2026.12.10 nightly 则 38 个视频流全出、零警告。**当时的失败更像是 ejs 版本对不上（它被钉死在 yt-dlp 二进制里），不是引擎本身**——单次观测，不能当结论引用。但它指向的判断是稳的：**解析库必须随时能换新**（§9），因为当前 stable（2026.12.06）的 changelog 已经带上了 "Update ejs to 0.9.0"。**引擎定 qjs（owner 已定：先用着看看）**，省掉 38–42MB 的 deno；真撑不住再通过组件更新换 deno（§9.1）。
- 云 IP 下会撞 `Sign in to confirm you're not a bot`，与引擎无关 → §12 的 cookie 导入是唯一解药。

---

## 4. 方案对比（Approaches）

| 方案 | 做法 | 换来什么 | 代价 |
|---|---|---|---|
| A | Rust 核心 + 系统 WebView（wry/Tauri 2），外壳用极简 HTML 画 | 打包、多架构、GitHub Releases 自更新全是现成的；webview 管理成熟 | 界面是 web 绘制，不是原生控件；"仿浏览器"的多 webview 标签在 Tauri 要开 unstable 特性 |
| B | 原生 UI 库（Slint / egui）画外壳 + 把 wry 的 webview 当子窗口贴进内容区 | 真·原生控件，竞品最难照搬 | HWND / NSView / GTK 三平台的父子窗口、DPI、焦点、显隐、遮挡全要自研；是全项目最容易翻车的地方，工期约 2–3 倍 |
| C | cxx-qt + QtWebEngine（Chromium 内核） | webview 就是普通 widget，嵌入是已解决的问题；带请求拦截与 cookie API，将来还能嗅探别的站 | 安装包 150–250MB；Rust+Qt 的 CI 门槛高；arm64 Windows 基本没戏；另需 LGPL 合规说明 |
| **D** | **Native Shell（nsh）**：全 Rust 应用，`web_view()` 是框架自带的原生子视图 | **B 的原生观感 + A 的现成打包/自更新/多语言/主题，全在同一套官方 API 里**（`updater.github` 直读 GitHub Releases；`locales/` + `t!`；`AdaptiveColor` + `set_color_scheme`；`nsh package --arch universal`） | pre-1.0（要锁版本）；没有 `extraResources`，外部二进制要 CI 后置拷入；macOS 14+ / Linux GTK 4.14+ 的门槛；浮层遮挡在 Windows 上需实测（§15-S2） |

**选择：D（nsh）**。这个选择是**你（项目 owner）定的**，依据是 §3/§4 的调研：本项目"仿浏览器"这一条把原生 UI 库最大的坑（webview 嵌入）变成了硬需求，而 nsh 是唯一把它做成内建能力的原生框架。A/B/C 都被这一条否掉或代价过高。

---

## 5. 界面形态

刻意朴素，但**界面由本设计自己定，不参考专业版的布局与配色**（行为与状态机照搬，视觉不照搬）。系统默认字号、不自带字体、不做阴影渐变与动效、间距一律 4 的倍数、颜色只来自 theme token 与 `AdaptiveColor`。看起来像"内部工具"而不是消费级产品——这是刻意的：界面本身不该有被竞品抄走的价值。

### 5.1 窗口：标签条一行，工具栏一行

```
┌──────────────────────────────────────────────────────────────────────┐
│ ▍tab1 ✕ │ tab2 ✕ │ tab3 ✕ │ + │                     🌗 🌐 ⟳ ⚙ 官网  │  ← 标签条（拖拽区）
├──────────────────────────────────────────────────────────────────────┤
│ ← → ⟳ │🔒 输入网址或搜索词………………………│ [▶ 媒体] [≡ 5] [⏸] [🔇] │      ← 工具栏
├──────────────────────────────────────────────────────────────────────┤
│                                          │  ┌────────────────────┐  │
│           web_view（当前标签）            │  │  下载列表（可折叠） │  │
│                                          │  └────────────────────┘  │
└──────────────────────────────────────────────────────────────────────┘
```

- 隐藏系统标题栏：`TitleBarStyle::Hidden`，用 `title_bar()` 读左右系统控制位宽度留白，标签条空白处 `.window_drag(true)`。macOS 的红黄绿落在标签条左上，Windows 的控制按钮落在右上，同一套代码。
- 与专业版刻意不同（降低可抄性）：导航按钮不单独占一行左端，而是和地址栏同排；「媒体」按钮带**动词前缀**，按状态变字——未就绪 `媒体`、YouTube 解析好 `下载`、非 YouTube 命中媒体 `专业版`、置灰 `无媒体`；系统组只有 主题 / 语言 / 更新 / 设置 / 官网 五项，**没有**用户头像、皇冠、锁形、去广告盾（那些属于专业版）。
- 地址栏：URL 与搜索词同一个输入框；`Ctrl/⌘+L` 聚焦、`Ctrl/⌘+T` 新标签、`Ctrl/⌘+W` 关标签、`Enter` 导航。左侧锁形只在 https 时显示；加载中该位置换成可点的 ⟳（点了停止）。
- 新标签页：居中一个大输入框（走设置的搜索引擎）+ 最近访问 8 条（站点首字母色块 + 标题）+ 底部一行说明："本版本只支持 YouTube 下载，其它网站请用 MedioLoader 专业版"（外链，`utm_medium=newtab`）。
- **favicon 不用任何第三方服务**（Google `s2` 之类会把用户访问的每个域名汇报出去，直接砸掉 §1 里最值钱的信任卖点）。做法：注入脚本读 `<link rel="icon">`，把绝对 URL 报给 Rust，Rust 用 nsh 的 `fetch` 从站点自己取图，取不到就用站点首字母色块。
- **关窗与多实例**：`nsh.json` 设 `"singleInstance": true`（两个实例抢写 `tasks.json` / `bin/` 是事故）；`quitMode: "platform"`。Windows/Linux 上还有任务在跑时关窗先问一次（"还有 N 个任务在下载：最小化到托盘继续 / 停止并退出"），托盘（`nsh/desktop` 的 `Tray`）只在这时出现；没任务时关窗即退出。macOS 关窗不退出，按平台习惯。

### 5.2 浮窗（锚在「媒体」按钮下方，一个面板位三种内容）

宽 340；上缘 = 工具栏下沿 + 8；右缘 = 窗口右缘 − 8；最大高度 = 窗口高的 62%；内部自己滚。**右缘不是与「媒体」按钮对齐**：2026-12-13 在 macOS 开发机实测，nsh 0.9 的 anchored `overlay()` 只在挂到**窗口内容根**时才参与布局（340×383 实测），经 shell 的内容行槽位挂载时整块不布局；因此浮层档改用内容区右上角的固定浮层（见平台差异段），「锚定到「媒体」按钮右缘」**标为 deferred（待 nsh 修复挂载限制）**：`panel::panel_overlay()` 保留、当前不接入。面板头一行：**Auto 开关**（关了只手动扫描）+ 标题 + 右上 ✕。同一时刻只可能有一个浮窗，内容随页面类型切换：

- **白名单站点的单条资源页 → 清晰度面板（§7）**：上半 缩略图 64×48 + 标题（两行省略）+ 作者/频道 + 时长；中段 `视频` 按钮网格（每行 3 个，写 `1080p` + `60` + `mp4|webm` + `≈86 MB`，需合并音频的加 `+♪`）；再一段 `仅音频` 行（只在有独立音轨的站点显示）；底部主按钮「下载」。只解析出 1 条格式时不画网格，直接一个大按钮写清 `720p · mp4 · ≈8 MB`。选中态用边框 + 反色，不加阴影。
- **专业版推荐卡（§8）**：同宽同锚点、同一套头部（含 Auto 与 ✕）；A/B 两种文案（白名单站点的批量页 / 非白名单站点命中媒体）。
- **未命中 → 什么都不弹**，「媒体」按钮置灰。
- **手动模式（Auto 关）**：点「媒体」才扫一次；面板显示上次结果 + 一个「重新扫描」。

**平台差异（已按 nsh 文档定案，S2 转为真机复核）**：nsh 文档明写 Linux "NSH content over it covers it"、Windows 上 webview 是"WebView2 control in a **child window**"，且"NSH content drawn over it (a dialog, a sheet) **stays under it**"。所以：**macOS / Linux 用浮层**（内容区右上角、工具栏下沿 +8 的固定浮层，覆盖页面；锚定「媒体」按钮的形态只在挂到窗口内容根时布局，当前 deferred，见 §5.2 的实测注记）；**Windows 用挤压式**（面板作为内容区右侧一列，webview 因 `flex_1` 自动收窄、不覆盖页面）。这不是二选一待定，而是按文档直接实现：`ui::shell::panels_overlay()` 返回 `false` on Windows，Task 15/16 只读这一个出口、不许读死值。若 Task 21 真机截图证伪（WebView2 实际能覆盖），再把 Windows 翻成浮层；反过来若挤压式在 Windows 上体验不可接受，"独立 always-on-top 子窗口跟随"是备选，**不要**用"打开面板时隐藏 webview"这种会闪屏的做法。

### 5.3 下载列表侧栏

右侧一列 320，可折叠成「≡」上的数字徽标 + 内容区左下角一个圆形水位气泡。行：标题（1 行省略）、状态按钮（开始 / 继续 / 暂停 / 重试 / 播放）、进度条 + %、`已下/总` 与速度、来源站点（点了跳到该页）。行菜单：播放 / 打开目录 / 复制文件名 / 删除（勾选"同时删除文件"）。顶部：筛选（全部 / 进行中 / 已完成 / 失败）+ 清空已完成 + 打开下载目录。没有「系列」页签（§2 非目标）。失败行展开显示 §7.4 的人话 + 原始末 20 行（方便提 issue）。

---

## 6. 模块与数据

### 6.1 代码划分（`src/`）

```
src/
  lib.rs            根组件 App、窗口与路由（shell / settings / about）
  shell/            工具栏、标签条、地址栏、浮窗宿主
  browser/          标签模型、web_view 生命周期、导航事件、页面注入脚本、丢弃与回收
  sniff/            YouTube 判定、oEmbed、yt-dlp 元数据解析、格式表构建与缓存
  promo/            媒体信号判定、域名 allow/deny、弹出预算、推荐卡 UI
  download/         任务模型、队列、yt-dlp 子进程、进度解析、完成处理、持久化
  components/       内置二进制的定位/解包、版本检查、下载与校验
  update/           应用自更新（nsh-updater）
  settings/         设置读写与设置界面
  account/          cookie 导入（§12）
  i18n/             仅 locales/，无代码
  store/            settings.json / tasks.json / 最近访问 的原子读写
```

### 6.2 磁盘位置（`nsh_core::data_dir()`，即各平台规范目录下的本应用自己的目录：`~/Library/Application Support/Medioloader-lite`、`%APPDATA%\Medioloader-lite`、`$XDG_DATA_HOME/Medioloader-lite`；旧版的 `com.medioloader.lite` 目录在首次启动时整体改名搬过来）

```
settings.json      设置（原子写：临时文件 + rename）
tasks.json         下载任务（同上；运行时字段不落盘）
recent-visits.json host/url/title/时间，上限 100
cookies.txt        导入的 Netscape cookie，权限 0600
bin/               首次启动从包内拷出的 yt-dlp / deno / ffmpeg（可覆盖，非 win 下 chmod 0755）
logs/              nsh 自带 app.log 与子进程日志（默认只留 error/warn）
cache/             嗅探元数据缓存（可随时删）
```

下载目录**固定**为系统「下载」下的 `MedioLoader Lite/`(不存在就建),与专业版的默认目录同一个位置。业主 2026-12-14 定:**本版不提供改目录**,所以 §6.2 原先的"改目录 = 复制旧目录再删新的 + 进度 + 迁移中禁止二次迁移与新下载 + 目录被删时标红回退"整块**不做**,`settings.json` 也不存这一项(旧文件里残留的 `downloadDir` 一律忽略,不报错)。省下的是整类失败模式:目录被外部删掉、迁移中断、可移动盘被拔走、以及把下载目录指到敏感位置。要换位置由用户在系统文件管理器里移动成品文件,应用只提供「打开下载目录」。

搜索引擎一项**要做**(§5.1 的新标签页与地址栏都从它取):六个选项(Google 默认 / Bing / DuckDuckGo / Yandex / Ecosia / Qwant),引擎名是专有名词不进 `t!`,只翻行标题。

### 6.3 关键数据结构（Rust）

```rust
struct Tab { id, url, title, favicon_url, is_loading, can_go_back, can_go_forward,
             site: Option<Site>, media_signals: u8, discarded: bool, last_active_at }
struct Site { id /* youtube | tiktok | twitter | instagram | twitch | vimeo | reddit */,
              is_single_resource: bool /* 当前 URL 是单条资源页还是列表页（§8.1 的 A/B 之分）*/ }
struct MediaFormat { id, label /*720p*/, height, fps, ext, vcodec, acodec,
                     approx_size: Option<u64>, needs_audio_merge: bool, is_audio_only: bool }
struct MediaInfo { site, page_url, title, author, thumbnail, duration_secs,
                   formats: Vec<MediaFormat>, audio_formats: Vec<MediaFormat>, fetched_at }
struct Task { id /*md5(page_url + "::" + format_id)*/, page_url, media_title, format_id,
              format_label, save_path, total_size, done_size, speed, state, error,
              source_host, created_at, retries }
enum TaskState { Pending, Downloading, Paused, Done, Failed, Cancelled } // 无 Converting：本版不转码
```

---

## 7. 媒体嗅探与下载流程（白名单站点）

### 7.1 站点白名单与页面判定

开源版**只在这些站点提供下载**，其它一律走 §8 推荐卡。全部交给 yt-dlp 解析（抽取器存在性已用 `--list-extractors` 逐个核实），我们自己只维护这张表：

| 站点 | 允许的单条 URL 形态 | 备注 |
|---|---|---|
| YouTube | `youtube.com/watch?v=`、`youtu.be/`、`/shorts/`、`/embed/`、`music.youtube.com/watch`、`m.youtube.com/watch` | 体验最完整：清晰度、仅音频、字幕。**`/live/` 不在内**（见下） |
| TikTok | `tiktok.com/@user/video/<id>` | `tiktok:user` / `:tag` / `:sound` 上游已标 BROKEN → 不做 |
| X（Twitter） | `x.com/<user>/status/<id>`、`twitter.com/…` | 含 amplify 嵌入视频；部分推文需登录。**`/i/spaces/<id>` 不在内**（直播语音房间） |
| Instagram | `instagram.com/reel/<id>`、`instagram.com/p/<id>` | `instagram:user` / `:tag` 上游已标 BROKEN → 不做 |
| Twitch | `twitch.tv/videos/<id>`（VOD）、`twitch.tv/<user>/clip/<id>` | **不录直播**：`twitch:stream` 不进白名单 |
| Vimeo | `vimeo.com/<id>` | 部分视频要求站点 token，失败走 §7.4 的提示 |
| Reddit | `reddit.com/.../comments/<id>/...` | 只取帖子托管的那条视频，不做 gallery 批量 |

**直播一律不做**（§2/G12 与 README 的"No live recording"）：`/live/`、`/i/spaces/` 这类 URL 不判为可下载单条，落回推荐卡路径；而 `watch?v=` 形态的直播 URL 与点播完全同形，靠 URL 分不出来，所以真正的守卫在 `-J` 结果上——`is_live` 为真或 `live_status == "is_live"` 时按"不是可下载的单条"处理（`was_live` 不算：已结束的直播就是能下的 VOD）。

SPA 站内跳转（YouTube 播放列表里切下一条、X 时间线里点推文）按 `on_navigation_state_change` 的新 URL 重跑判定，并清掉上一个页面的浮窗状态。

**硬边界（专业版的护城河，代码里写死）**：所有下载一律带 `--no-playlist --playlist-items 1`，**永不**解析或列出播放列表 / 频道 / 主页 / 合集 / tag 页 / 直播。命中这些形态时走 §8.1 的 A 型推荐卡。

> **为什么还要 `--playlist-items 1`**（Task 4 评审实测）：`--no-playlist` 只被读取 `noplaylist` 的抽取器尊重，而 `vimeo.py`、`reddit.py`、`instagram.py` 里 `noplaylist` 出现 **0 次**——Reddit 一帖多视频会直接返回 playlist（`reddit.py:371-391`）、Instagram `/p/<code>` 轮播同理（`instagram.py:208-221`）、Vimeo 的 `/album|showcase/<id>` 本身就是合集（`vimeo.py:1447,1527`）。所以白名单站里"页面 URL → 单条"这个契约必须由 `--playlist-items 1` 兜住；此外 `-J` 的返回若顶层是 `type: "playlist"` 或带 `entries`，**不得**当成单条视频解析，要按"这页不是单条资源"处理。

### 7.2 两段式浮窗（因为解析库慢）

1. **立刻（<300ms，不依赖 yt-dlp，字段是尽力而为）**：有 oEmbed 端点的站点（YouTube、TikTok、Vimeo、X）先 `GET <oembed>?url=<page>` 拿标题 / 作者 / 缩略图，浮窗立刻显示"解析中…"+ 这条视频是什么；没有 oEmbed 的（Instagram、Twitch、Reddit）用站点名 + 页面 `<title>` 顶上去。**实测限制（2026-12-12，Task 7）**：X 的 `publish.twitter.com/oembed` 会 301 到 `publish.x.com/oembed` 且响应**不含** `title` / `thumbnail_url`；TikTok 的 `/oembed` 只回 `html/provider_*/尺寸` 一类字段，同样没有标题与缩略图。因此这两站的首屏头部实际来自页面 `<title>`，头部字段一律按"可空"处理，`-J` 回来后再补全 —— 不许把"拿到 oEmbed 字段"当成前提。
2. **后台（约 5–20s）**：`yt-dlp --dump-json` 拿全量格式，回来后填清晰度按钮。用户不会面对一个空面板等。

```
yt-dlp -J --ignore-config --skip-download
       --no-playlist --playlist-items 1 --no-check-formats --newline
       --js-runtimes quickjs:<dataDir>/bin/qjs
       [--no-check-certificates  —— 仅在没有 cookie 时]
       [--cookies <dataDir>/cookies.txt 若有] <page_url>
```

**`--no-check-certificates` 与 `--cookies` 互斥**（业主 2026-12-13 定，覆盖此前"恒定带该 flag"的写法）：这条容错是为了让证书链有问题的站仍能列出格式，但代价是连接可被冒充。把导入的登录态发在这样的连接上，等于把 cookie 交给监听者，而同一个攻击者还能顺手编造面板上那份"格式列表"。所以：带 cookie 的读必须验证书，不带 cookie 的读保留容错。

`-j` 解析成 `MediaInfo`（原 `YtInfo` 泛化）：视频行按 `height-fps-ext` 去重、音频行按 `acodec-abr-ext` 去重；标签用 `format_note` 或 `Np`；`>30fps`、`ext`、`filesize(_approx)`、`+♪ 需合并音频` 四个标记照专业版。排序 height↓ / abr↓。缓存 key = page_url，TTL 10 分钟。

**UI 上不得出现 "yt-dlp / deno / ffmpeg" 字样**，一律称"媒体解析库 / 脚本引擎 / 合并工具"。

### 7.3 不做转码，但 ffmpeg 必须留

**owner 已定：本版不做任何转码**（remux、重编码、QuickTime 兼容处理全部去掉，设置里没有 `mp4Compatibility`，任务状态里没有 `Converting`）。

但 **ffmpeg 不能去掉**，实测证据：同一条 YouTube 视频里，**自带音轨的单文件只有 1 条格式——itag 18，360p**；另外 **37 条（最高 2160p）全是纯视频轨**，必须与音轨合并才能得到一个能播的文件。拿掉 ffmpeg 等于把 YouTube 清晰度上限锁死在 360p，产品当场不成立。ffmpeg 在本版只干三件事：**音视频合并（`--merge-output-format`）、`--convert-subs srt`、`--extract-audio mp3`**。

选择器仍优先 H.264 + AAC（不转码，就让产物天然可播）：

| 选择 | selector |
|---|---|
| `Np` 且 mp4 | `bestvideo[height<=N][ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo[height<=N]+bestaudio/best` |
| 具体 format_id（无音频） | `<id>+bestaudio[ext=m4a]/bestaudio/best` |
| 仅音频 | `-f bestaudio --extract-audio --audio-format mp3 --audio-quality 0` |
| 未给格式信息 | `bestvideo[ext=mp4][vcodec^=avc1]+bestaudio[ext=m4a]/bestvideo+bestaudio/best --merge-output-format mp4` |

**必须写进 UI 的代价（文案由 owner 定）**：YouTube 的 1080p 以上基本没有 H.264，只有 VP9 / AV1，产物会是 `.webm` / `.mkv`，系统自带播放器可能打不开。本版不做自动救，**缓解 = 如实标注 + 把"转码"当成专业版的卖点告知**：

- 清晰度按钮上如实带 `webm` / `mkv` / `av1` 标记（§5.2）。
- 用户选了系统播放器大概率打不开的格式时，在浮窗底部与下载完成的任务行显示 `player.unsupported`，按平台取词：
  - macOS：**"QuickTime 不支持 %{format} 格式！请在 Finder 中通过其它播放器（如 VLC 等）播放，或下载专业版转码。"**
  - Windows：**"Windows 播放器可能不支持 %{format} 格式！请在资源管理器中通过其它播放器（如 VLC 等）播放，或下载专业版转码。"**
  - Linux：只说"需要支持 %{format} 的播放器（如 VLC）"，**不提专业版**（专业版没有 Linux 包，§13.4）。
- `%{format}` 填实际扩展名或编码名（`webm` / `mkv` / `av1`），占位写法按 rust-i18n 的 `%{name}`；"下载专业版"是链接，走 §8.3 的 `PRO_SITE_URL`，`utm_medium=format-hint`。

公共参数：`--newline --progress --continue --no-playlist --playlist-items 1 --ignore-config --ffmpeg-location <bin/ffmpeg> --js-runtimes quickjs:<bin/qjs> -o <dir>/<唯一 stem>.%(ext)s`；字幕开时加 `--write-subs --write-auto-subs --sub-langs <候选码> --sub-format srt/best --convert-subs srt`（**不做 `--embed-subs`**——内嵌属后处理，属"不转码"范围）。两条实测约束：

- **`--sub-langs` 必须传候选码而不是系统完整 tag**。站点写的是 `en`、`zh-Hans`/`zh-Hant`；实测同一视频 `--sub-langs en-US` 与 `zh-CN` 都是 `There are no subtitles for the requested languages`、**一个字幕文件都不落**，而 `en` 正常出 `.en.srt`。候选 = `[完整 tag, 简繁拆分的 zh-Hans/zh-Hant, primary 子标签]` 逗号拼接（专业版 `lib/download/subtitles.js:99-105` 同一做法）。测试要钉"能匹配"（`en-US` 含 `en`、`zh-CN` 含 `zh-Hans` 且不含 `zh-Hant`），不许只钉"值相等"。
- **候选码是 OR、不是优先级**：`--sub-langs` 是 regex fullmatch 的逗号列表，**每个命中都会下载**（实测 TED `pt-BR,pt` 落 `x.pt-br.srt` + `x.pt.srt` 两个；裸 `zh` 在有简繁双轨的站上会同时选 `zh-Hans` 与 `zh-Hant`）。因此**落盘校正与任务收集必须按 `<stem>.*.srt` 归集，不得假定恰好一个文件，也不得用文件名猜语言**。yt-dlp 没有"取第一个命中"的语法，多 sidecar 是既定代价。
- **`--no-warnings` 一律不传**：上游"版本超过 90 天"走 `report_warning`，带该 flag 时只在 verbose 下打印，那样 §7.4 的"解析库过旧"分支永远不会触发。JSON 只吃 stdout（`proc` 两条流本就分开），stderr 交给错误映射。

### 7.4 进度、完成、失败

- 逐行读 stdout，语义照搬 `yt-dlp-progress.js`（`%`、`of ~X`、`at X/s`、`X of`、`frag i/N`），另外识别 `Destination:`、`has already been downloaded`、`[Merger] Merging formats into`、`[ExtractAudio] Destination:` 以拿到真实落盘路径。进度推送 **250ms 合并一次**。
- 完成：以磁盘真实大小为准 → 校正扩展名 → 直接 `Done`（没有 `Converting` 阶段）。**重名必须在入队前解决**（由 `DownloadSpec.out_stem` 携带唯一 stem）：实测同一 `-o` 第二次下载时 yt-dlp 打 `has already been downloaded`、**退出码 0 且不产生新文件**，落盘后再改名救不了"根本没下"。跨站同标题与用户自己放的同名文件都会命中。
- 失败：错误文本里**剥掉工具名**，映射成四句人话：网络问题 / 这个视频需要登录（→ §12）/ 这个站点或该页需要登录（IG、X 常见，→ §12）/ 解析库过旧（→ §9，就地「更新」按钮）。stdout/stderr 末 20 行原样存进任务详情。**"解析库过旧"有两个判据**：(1) stderr 里出现上游的版本过期告警（所以不能传 `--no-warnings`，见 §7.3）；(2) 本地组件版本距今超过 90 天（不依赖文案，由 §9 的版本检查给出）—— 文案会变，日期不会。

### 7.5 队列与恢复

并发 3；优先级：刚点继续的 > 进度最高的 > 最早的。去重两道：`md5(page_url::format_id)` 已存在任何状态的任务 → 提示"已在列表中"；文件名（小写）+ 来源域重名 → 同提示。删除任务释放两道键。重试上限 3。启动时 `Downloading|Paused` 一律回落 `Pending` 并重新入队（保留已下部分给 `--continue`）。子进程 kill 即暂停，分片文件保留。

### 7.6 白名单怎么维护

这张表就是 `src/sites.rs` 里的一个常量数组（host + 单条 URL 正则 + oEmbed 端点 + 备注），README 用同一份生成。加站要克制：**移出比加入容易**——上游把某抽取器标成 BROKEN、或真实失败率明显高，就在下一个 release 移出白名单（加入靠它拉新，移出靠它保口碑）。"只支持 7 站"这件事本身是产品边界，不是遗漏，写在 README 第一屏。

---

## 8. 专业版推荐卡（本项目的业务核心）

### 8.1 弹出条件（全部满足才弹，任一不满足就静默；第 3 条只对 B 型有意义，A 型的 host 本来就在白名单里）

1. **先定卡片类型**（后面几条两种类型共用）：
   - **B 型（推站点能力）**：当前 host **不在 §7.1 白名单**内。
   - **A 型（推批量）**：当前 host 在白名单内，但 URL 命中该站的**列表形态**——`/@user`、`/hashtag/`、`/playlist`、`/videos`、`/clips`、Twitch 的 `/profile`、Vimeo 的 `/album` 等，即用户站在"不是一条视频"的页面上。
   白名单站点的**单条资源页永远走 §7 的下载面板，不弹卡**。
2. **该页面确实存在媒体资源**——这是"是不是视频/音乐/流媒体站"的判据，不靠维护站点表（那会泄露专业版资产，也永远追不上）。注入脚本（`injected_java_script_before_content` 开始观察，`injected_java_script` 在页面加载完后汇总）**产出的是候选 URL 列表，不是数字**：载荷 `{v:2, href, candidates:[…], hasBlob:bool, truncated:bool}`（候选上限 500，超限置 `truncated`，语义是"候选清单被截断"而不是"streams 是下界"）。`href` 是报告那一刻的 `location.href` **原值**（不折大小写、不剥 query/hash）：shell 拿它和 tab 的 url 比，口径不同就整份丢弃——所以**一份快照只描述一个页面视图**，站内换地址时脚本把上一视图的候选降级，`pushState` 不换文档也不会让旧数字被贴到新地址上（R14 的 stale-count）。读不懂、超长或版本不符的报文**不产出报告**（`on_message -> Option`），shell 只在拿到报告时写角标状态。**计数只在 Rust 侧 `pageprobe::dedup_count` 实现一份**——注入脚本里没有 public suffix list，自己"取后两段"会把 `example.co.uk` 折成 `co.uk`，等于出现第二套近似。脚本**只在主帧运行**（`if (W.top !== W) return;`）：nsh 的注入范围三平台不一致（macOS `forMainFrameOnly:YES`、Linux `UserContentInjectedFrames::TopFrame`、**Windows `AddScriptToExecuteOnDocumentCreated` 连子帧一起注入**），而桥只把字符串交给 Rust、没有帧身份，iframe 的空快照会把主帧计数替换掉。真引擎复现（macOS WKWebView，把注入范围调成 `forMainFrameOnly:false` 模拟 Windows 那种连子帧）：有守卫时子帧 `childReports = 0 / childLast = null`，去掉守卫后子帧照样往同一个 handler 塞自己的快照。
   - 计入的扩展名只到"一条流"这一层：`.m3u8 .mpd .mp4 .webm .mkv .mov .flv .m4a .mp3 .aac .opus`。**`.ts` / `.m4s` 一类分片一律忽略**——一条 HLS 视频会产生 40+ 个分片请求，直接计数会让任何站点都变成"检测到 200 个视频"，既失真又吵。
   - 去重 key = `registrable domain + path（剥 query、hash、端口，大小写折叠）`；`blob:` 的 MSE 视频算 1 条（并记 `MediaSource` 命中）。**之后再做一层目录折叠**：同一 registrable 下，非清单条目并入"目录是其路径前缀"的清单，嵌套在另一清单目录下的清单也并入那条（hls.js 的 level playlist）；**同目录的兄弟清单各自独立**（否则一个目录三条 m3u8 会被读成一条），`blob:` 永不并入。不折叠的话，**一支** DASH 视频（blob + `.mpd` + video/audio 两个 `init.mp4`）天然就是 4 条，`>= 3` 这条防骚扰线就失去意义。折叠后留下的已知高估残差：清单在 A 域、init 分片在 B 域的跨 CDN 站——不按路径跨域合并是故意的，否则两个布局恰好相同的站会被并成一条。折叠后的数字只能读作**"媒体地址条数"，不是"视频条数"**，只适合当二元门槛。
   - 三个来源取并集：`<video>/<audio>/<source>` 元素的 `src`/`currentSrc`/`srcObject`、`performance.getEntriesByType('resource')` 的资源时间线、以及 `PerformanceObserver({type:'resource', buffered:true})` 的实时投递。**脚本不替换任何页面函数**：早先的 `fetch` / `XMLHttpRequest.open` / `MediaSource` Proxy 方案在 V8 看着没事，而 WKWebView 的 JavaScriptCore 里 `String(proxy)` 直接答 `function ProxyObject() { [native code] }`（引擎内部类名，比"名字缺失"是更强的指纹）。清单请求本身就会产生 resource 条目、MSE 由 `srcObject` 的鸭子类型识别、站内导航由轮询 `location.href` 发现，所以观察就够了：macOS WKWebView 实测一支本地 http 页面的 blob + 两个 `.m3u8` + `init.mp4` + 一个 404 的 `.mp4` 全部进入候选，`.ts` 与 `.jpg` 没有。
   - 用 `window.nsh.postMessage(JSON)` 把上面那个候选列表报给 Rust。**载荷是页面可控数据，只能用于"要不要弹卡"这一个判定**，不得参与任何下载、权限或文件路径决策。
   **阈值（我的决定，待 §15-S7 校准）：折叠后 `distinctStreams >= 3` 才自动弹；1–2 条只在用户手点「媒体」按钮时才弹；0 条永不弹。** 1–2 条最常见的来源是博客里嵌的一支视频或一段广告素材，自动弹就是骚扰。fixture 实测（`node scripts/probe-parity.mjs` 真跑注入脚本）：HLS watch 页 4、MSE 单视频页折叠后 2、博客单 mp4 1——误差方向刻意偏向"少弹"。**卡片主标题不带数量**：数字会因清晰度分路虚高，写"检测到 12 个视频资源"等于对页面上只有一支视频的事实说谎；数量只放副行，措辞用"媒体地址"。
3. host 不在**硬 deny 列表**（随包维护、公开、几十条量级，不含专业版站点信息）：搜索引擎、代码托管/包管理、邮件、网盘、银行与支付、政务、医疗、主流新闻社、购物、应用商店。宁可少弹，不可误伤。
4. 该站点本次安装内**没弹过**：`promoSeen` 存 **eTLD+1（registrable domain）**，不是裸 host——否则一个平台会用掉好几个日预算名额（`a.cdn.x.com` 与 `x.com` 只算一次）。用 `psl` crate（Apache/MIT，内嵌 public suffix 数据）解析，不自己猜两级 TLD，**且必须走 `pageprobe::root_host_of(url)` 这一个入口**：它先剥 scheme/userinfo/端口再折叠，直接把整条 URL 喂给 `registrable` 会把 `example.com:8080` 之类的字符串写进 settings，占掉一个新名额。**IP 字面量没有可注册域，整串地址作键（端口不计入）**——NAS、摄像头、本地 dev server 直接按 IP 发媒体是真实场景，`127.0.0.1` 与 `192.168.1.10` 各算一个站点，`promo::an_ip_host_is_keyed_by_its_whole_address` 钉着这条。**被第 5 条日预算挡住时不写 `promoSeen`**（第二天还能弹一次），只有真正展示了才算弹过。
5. **当日总弹出 < 5**（本地计数，按本地日期）。
6. **没有总开关（业主 2026-12-13 改，覆盖此前的"设置里放一个显示专业版提示开关"）**：引流是本版本存在的理由，推荐卡固定显示；用户能做的只有推荐卡上的"不再提示"= 只关本站（写 `promoSeen`）。设置页因此不再有"推荐"这一节。
7. **角标（业主已定，替代"把阈值降到 2"）**：折叠后 `streams == 2` 是"一支真视频页"的典型值，但自动弹卡仍要求 `>= 3`——单支视频页**不弹浮窗**，改为在工具栏「媒体」按钮上亮一个小红点；用户点按钮才走手动路径（`streams >= 1` 即出卡）。**角标不算展示**：不写 `promoSeen`、不占日预算、不受任何开关约束。目的：普通 watch 页有可见入口但不打扰，同时避免"博客嵌一个 dash.js 播放器也自动弹"。

### 8.2 卡片内容（草图）

```
┌──────────────────────────────── ✕ ─┐
│ 🎬  检测到该站点提供视频资源          │
│     本页 4 个媒体地址                 │
│                                    │
│ 这个站点的视频，用 MedioLoader      │
│ 专业版可免费下载。                  │
│ 专业版支持 1000+ 网站的 m3u8 /      │
│ mp4 嗅探与批量下载。                │
│                                    │
│ [ 免费下载专业版 ]                  │
│ ☑ 不再提示这个站点                  │
└────────────────────────────────────┘
```

文案走 `t!`。B 型（非白名单站点）：`promo.detected` = "本页检测到 %{count} 个媒体地址"（**只在副行出现，主标题不用它**；`truncated` 时渲染成"多个"而不是 500）；`promo.line` = "这个站点的视频，用 %{pro} 专业版可免费下载"；`promo.sub` = "专业版支持 %{sites}+ 网站的 m3u8 / mp4 嗅探与批量下载"；`promo.cta` = "免费下载专业版"。A 型（白名单站点的列表页）：`promo.batch.line` = "想一次下载整个主页或合集？"；`promo.batch.sub` = "%{pro} 专业版支持频道、播放列表与合集的批量下载"，CTA 复用 `promo.cta`。两种共用 `promo.dontshow` = "不再提示这个站点"。

**允许逐站承诺（owner 已定）**：专业版的 m3u8 下载本身是通用的，"这个站点的视频可以用专业版下载"这个说法成立。但**仍然不写具体站点名、不列 URL、不提价格、不放站点清单文件**——站点清单是专业版资产，按 §1 反目标不进本仓库。`%{sites}` 的数字（1000）写成单一常量，随时能改。

### 8.3 跳转

主按钮 → `nsh_core` 的打开外链能力（`open_url` / 系统默认浏览器）访问 `https://www.medioloader-pro.com/?utm_source=oss-lite&utm_medium=promo&utm_campaign=inapp-card&utm_version=<appVersion>`。**绝不在内置 webview 里打开官网。**

### 8.4 怎么衡量效果而不上送数据

官网链接带 UTM 参数，转化率在**官网侧**的访问分析里看。开源版本地只记"某 host 弹过"这种纯本地事实，绝不写任何上送代码——这条要在 README 的 Privacy 段落明写，它是开源版最值钱的信任资产。

### 8.5 另两处引流（同一 URL 常量，不同 utm_medium）

新标签页底部说明条、设置 → 关于 的版本号下方一行。都是纯链接，不弹窗、不红点。新标签页那一条按链接画（比周围说明大 1 号、带下划线），因为它是本页唯一的引流出口。

---

## 9. 组件更新（无后端，手动按钮 + 后台只提示）

### 9.1 内置与落位

- **macOS 不打 universal，`arm64` 与 `x86_64` 分别出包**（owner 已定），所以每个包里每样只需要一份二进制：运行时直接取本架构那份（`std::env::consts::ARCH` 校验即可），拷进 `dataDir/bin/` 时统一改名 `yt-dlp[.exe]` / `<引擎>[.exe]` / `ffmpeg[.exe]`（非 Windows `chmod 0755`）。包内 `bin/` 命名：
  - yt-dlp：`yt-dlp-macos-arm64`、`yt-dlp-macos-x86_64`（上游是同一份 universal2 的 `yt-dlp_macos`，两个包都拷它）｜`yt-dlp-win-x86_64.exe`｜`yt-dlp-linux-x86_64`、`yt-dlp-linux-aarch64`。**绝不能用无后缀的 `yt-dlp` 资产——那是 zipimport 版，要用户自己装 Python。**
  - 脚本引擎（**已定 qjs**，owner：先用着看看）：`qjs-darwin-arm64` / `qjs-darwin-x86_64` / `qjs-linux-x86_64` / `qjs-linux-aarch64` / `qjs-windows-x86_64.exe`，**每个 1–2MB**，落到 `dataDir/bin` 后文件名必须是 `qjs` / `qjs.exe`（yt-dlp 按这个名字找）。调用形式 `--js-runtimes quickjs:<dataDir>/bin/qjs`。若真实失败率显示 qjs 解不动（§15-S9），换 deno 只需改这一处 + `fetch-components.sh` 的资产映射。
  - ffmpeg：`ffmpeg-darwin-arm64`（43.5MB）/ `ffmpeg-darwin-x64`（78MB）/ `ffmpeg-win32-x64.exe` / `ffmpeg-linux-x64` / `ffmpeg-linux-arm64`
- 内置版本与 sha256 写进编译期常量表 `COMPONENTS`，由 `scripts/fetch-components.sh` 生成（§13.2 第 2 步），不手改。
- 首次启动把选中的那份拷进 `dataDir/bin/`，之后**只用 dataDir 版本**。查找顺序：`dataDir/bin` → 包内 `bin` → 都没有就在浮窗里报错并给"重新安装组件"按钮。

### 9.2 版本检查与下载

| 组件 | UI 名称 | 检查更新的源（都是公开 GitHub，无后端） |
|---|---|---|
| yt-dlp | 媒体解析库 | 默认通道 `yt-dlp/yt-dlp-nightly-builds`；可切 stable 通道 `yt-dlp/yt-dlp`。两者必须分开查：GitHub 的 `releases/latest` 跳过 prerelease，所以它只会解析到 stable |
| 脚本引擎 | 脚本引擎 | `quickjs-ng/quickjs` releases/latest（semver tag，如 `v0.18.0`；资产名 `qjs-darwin-arm64`、`qjs-linux-x86_64`、`qjs-windows-x86_64.exe`） |
| ffmpeg | 合并工具 | `eugeneware/ffmpeg-static`（tag 形如 `b6.1.1`，能比较新旧；资产含 `ffmpeg-darwin-arm64/x64`、`ffmpeg-linux-x64/arm64`、`ffmpeg-win32-x64`，并带 `.LICENSE`）。UI 名称从"转码工具"改成**合并工具**——本版不转码 |

内置体积（实测上游资产，单架构）：yt-dlp 36MB + ffmpeg 43.5–78MB + qjs 1.2MB ≈ **120MB 级**（若换 deno 会到 200MB 级）。

不用 `yt-dlp/FFmpeg-Builds`：实测它的 `releases/latest` 只有 Windows 与 Linux 资产，**没有 macOS 构建**（上游 README 原话"目前暂无 MacOS 构建"），而且它的 `latest` 是滚动的 auto-build，标题只有日期、没有可比较的 semver，做不了"当前版本 → 最新版本"。代价是接受 ffmpeg 6.1.1 这个偏旧的版本线（与专业版同源）。

- 界面在 设置 → 组件，每行：当前版本 → 最新版本 + `检查更新` / `下载更新` + 进度条 + `上次检查时间`。
- 下载校验 SHA-256（yt-dlp release 带 `SHA2-256SUMS`）；下载到 `*.part` → 校验 → 原子改名，Windows 上正在运行时替换失败则重试 5×1.5s，仍失败提示"重启后生效"。
- 下载完跑一次冒烟测试：`yt-dlp --version`、`deno --version`、`ffmpeg -version`，失败就回滚到旧文件并提示。
- 后台策略：**只在启动后 +10s 与每 24h 检查一次，只置一个角标/一行提示，绝不自动下载。** 理由：开源版偷偷下二进制是可预见的口碑事故。手动按钮是产品语义的一部分（你要求的"增加下载更新按钮"）。
- **检查更新不吃 GitHub REST API 配额**（本仓库这一轮实测：同一出口 IP 连打 4 次 `api.github.com` 就 403 rate limit）。做法：`HEAD https://github.com/<repo>/releases/latest` 跟 302 的 `Location` 拿 tag → `GET https://github.com/<repo>/releases/expanded_assets/<tag>` 拿资产名 → 校验值直接取上游的 `SHA2-256SUMS` / `*.sha256sum`。所有请求带 `User-Agent: <product>/<version>`。失败一律静默降级（不弹窗），把「检查更新」按钮留着。
- 失败要能就地救：§7.4 的"解析库过旧"错误里放一个 `更新` 按钮，点了就在浮窗内下载并显示进度，不要叫用户去找设置页——§1 的判据是首启 30 秒内下到一个视频。
- **内置与默认通道都是 nightly**：yt-dlp 官方 README 原话是 nightly 为"recommended channel for regular users"，且 stable "常被站点侧变更打破"。设置 → 组件 给一个通道下拉（nightly / stable），默认 nightly。

---

## 10. 应用自更新

- `nsh.json`：`"updater": { "github": "<owner>/<repo>" }`，`version` 必须 semver 且递增，`build` 每次 +1。
- 检查时机：启动 +10s（在组件检查之后）、之后每 24h、设置 → 关于 里一个"检查更新"按钮。
- 状态角标三态：有新版（向下箭头）/ 下载中（转圈）/ 已下载待重启（旋转箭头）。有任务在下载时**不提示重启**（专业版同策略）。
- 交互（**全 Rust 应用的真实 API，不是 TSX 那套名**）：`nsh_core::runtime::prompt_for_update(...)`，或自己串 `Config::check` → `Download`（进度回调）→ `Installation::install` → `nsh_core::element::desktop::restart()`，HTTP transport 自备。`canInstall` 为假（装在只读位置等）时退化为打开该 release 页面让用户自己下。§15-S4 先把真实形态探清，别照 TSX 的 `checkForUpdate/downloadUpdate/installAndRestart` 名字规划。
- 发布物：`nsh package` 产 `<Name>-<ver>-macos-<arch>.tar.gz` / `-linux-<arch>.tar.gz` / `-windows-x86_64.zip`，再用 `nsh update-manifest --base-url https://github.com/<owner>/<repo>/releases/download/<tag> --notes CHANGES.md --notes zh-CN=CHANGES.zh-CN.md` 生成 `latest.json` 上传为同一 release 的资产。draft / prerelease 不会被端上取到。
- 可选：`nsh keygen keys/update` 出 Ed25519 签名（`publicKey` 写进 nsh.json），防"GitHub 账号被盗即投毒"。建议 v1 就做，成本是 CI 里一个 secret。

---

## 11. 多语言与主题

- 语言：**en 为默认与回退，zh-CN 第二**。`locales/<tag>.yml` 各一门语言（`_version: 1`，分文件便于社区加语言）：en、zh-CN、zh-Hans、fr、pt、es、ja、ko、ar、hi、vi、id。加一门语言 = 加一个文件 + `nsh.json` 的 `locales` 里列上它（决定 Intl 格式化数据）。
- 选择：设置 → 外观 的语言一行（跟随系统 + 11 门语言，标签用各自母语写法）。`set_locale(None)` 回到跟随系统；`t!` 是响应式的，切语言不重启。
- 文案纪律：所有面向用户的字符串走 `t!`，**主进程/后台线程里产生的错误文本也要走 `t!`**（专业版在这点上翻了车：主进程里硬编码中文）。缺 key 时框架会显示 `<locale>.<key>`，所以 `nsh check` 阶段就能发现漏翻。
- 主题：`set_color_scheme` 提供三档（跟随系统 / 浅色 / 深色），**默认浅色**；颜色一律 `AdaptiveColor::rgb(light, dark)` 或 theme token，不允许写死色值。工具栏 ⚙ 左侧的图标按钮一键切换（浅→深、深→浅、跟随系统→钉成深色），设置页仍可显式选三档。引擎没有"读当前系统方案"的出口（`set_color_scheme` 只写不读），所以按钮的图标只表示**按下之后会切到哪一档**，不声称反映当前像素。
- 时间/大小/速度格式化：`Intl` + `locale()`，跟随当前语言。

---

## 12. 账号导入与释放空间

### 12.1 从浏览器导入（主路径：一个下拉 + 一个按钮）

- 下拉：**Chrome / Edge / Brave / Chromium / Safari**。**不考虑 Firefox**（业主 2026-12-13 定，覆盖此前"默认 Firefox"的选择），默认 **Chrome**。代价写清楚：Chrome 系在 Windows 127+ 有 app-bound 加密，能不能读要逐平台验；读不到时按下一条的失败路径走"手动导入 cookies.txt"，那条兜底因此不是可选项而是必需品。
- 执行：`yt-dlp --ignore-config --cookies-from-browser <选择> --cookies <dataDir>/cookies.txt --simulate --skip-download https://www.youtube.com/`——让 yt-dlp 负责读浏览器与写文件，我们不自己解析各家的 cookie 库与密钥（那是个会随浏览器版本腐烂的坑）。
- 成功：显示"已导入 N 条 cookie"（N = 文件行数）与时间。"当前账号：<能解出来就显示>" 作为增强，做不出来就不显示，不硬求。
- 失败：一句话原因 + 一条"改用手动导入 cookies.txt"的链接 + 提示"目标浏览器需要完全退出才能读到"。

### 12.2 导入 cookies.txt 文件（兜底，任何平台都能救活）

- 一个文件对话框（`pick_paths(OpenDialog::files())`）→ 解析 Netscape 格式、校验字段数、拒绝非 `youtube` / `google` 域的行 → 写进 `dataDir/cookies.txt`（权限 0600）。零额外依赖。

面板底部一行说明：**"本版本不能在应用内登录 Google。要下载需要登录的视频，请从浏览器导入；想在应用内登录浏览，请使用专业版。"** 外加一个"在系统浏览器打开 YouTube 登录"按钮（`open_url`，`utm_medium=account-hint`）。之后所有 yt-dlp 调用在 cookie 文件存在时都带 `--cookies`；面板上一个「清除登录状态」= 删该文件。cookie 文件不进日志、不进崩溃报告、不打日志内容。

### 12.3 释放空间（已定：不清 cookie / localStorage）

设置里一项 **「释放空间」**，旁边实时显示当前占用（`cache/` + `logs/` + 遗留 `*.part` 之和）。点一下做三件事：删 `cache/` 全部、删下载目录里遗留的 `*.part`（**正在下载的任务的那些不动**）、清 `logs/` 里超过 7 天或总量超过 5 MB 的旧文件 → 直接报"已释放 X MB"，**不重启、不提示重启、不碰站点数据**。文案明写边界："不会清除你的登录状态与网页数据。"

「清空最近访问」是**另一个独立按钮**（那是隐私动作，不是空间动作，不能藏在"释放空间"里顺手删）。

---

## 13. CI 与发布

### 13.1 矩阵（我的选择，见 §3.2 约束）

| 产物 | runner | 命令 |
|---|---|---|
| `MedioLoaderLite-<v>-macos-arm64.dmg` | macos-latest（arm64） | `nsh package --target macos --arch arm64`（+ 自更新用 tar.gz） |
| `MedioLoaderLite-<v>-macos-x86_64.dmg` | 同上，多跑一次 | `nsh package --target macos --arch x86_64`（+ tar.gz）；若 arm64 runner 上交叉打 x86_64 被 nsh/Cargo 卡住，退到 Intel runner（§15-S8） |
| `MedioLoaderLite-<v>-windows-x86_64-setup.exe` + .zip | windows-latest | `nsh package --target windows` |
| `MedioLoaderLite-<v>-linux-x86_64.tar.gz`（best-effort，只发 tar.gz，不保证能用） | ubuntu-24.04 | `nsh package --target linux`（需装 GTK 4.14 / WebKitGTK 6.0 开发包） |

### 13.2 流水线（`workflow: release.yml`，`on: push tags v*` + `workflow_dispatch`）

1. 装 nsh CLI（版本按 `nsh.json` 的 `"nsh"` 范围，缓存到 Actions cache）。
2. `scripts/fetch-components.sh`：拉本 runner 需要的 yt-dlp / deno / ffmpeg 到 `build/bin/`，写 `<file>.version` 与 `<file>.sha256`，并生成 `THIRD_PARTY_LICENSES.md` 与 `COMPONENTS` 常量文件（版本一致就跳过；这些都是生成物，不手改）。
3. `nsh package --target <os>`：macOS **跑两次**，`--arch arm64` 与 `--arch x86_64`（不打 universal，各带自己那份 deno/ffmpeg）；Linux 要在 `nsh-platform-linux` 依赖上开 `webview` feature，否则没有 web view；Windows 需 VS Build Tools。
4. **拷入组件，然后重新签名**：把本架构那份 `build/bin/*` 放进产物目录（macOS 进 `<App>.app/Contents/Resources/bin/`，Windows/Linux 进 `<Name>/bin/`）。nsh 没有 extraResources，这步只能自己做；且 nsh 在 package 时就签好了，**之后再往 bundle 里塞文件会破坏签名密封**，所以拷完必须重签（macOS 无证书时 `codesign --force --deep -s -`，有证书用 Developer ID + `notarytool` 公证 + staple）。
5. 归档：macOS 每个架构各出 `nsh package` 写的 tar.gz（自更新用）与一个 `.dmg`（nsh 不产 dmg，CI 里 `hdiutil create` 约 15 行）；Linux 用 tar.gz；Windows 用 nsh 产的目录 zip，Inno 的 `-setup.exe` 要带上 `bin/` 就得后处理 nsh 生成的 `.iss`（§15-S3 决定做不做）。若做了公证，tar.gz 必须用**公证后的 app 重新打包**（nsh 文档明写它写的是公证前的 app）。
6. `nsh update-manifest` → `latest.json`（+ `.sig`），产物名严格用 `<Name>-<ver>-<os>-<arch>`。
7. `gh release upload` 全部资产。

### 13.3 未签名的现实

v1 不打算买证书：macOS 会有 Gatekeeper 拦截（README + 首次启动页写"右键 → 打开"），Windows 会有 SmartScreen（README 写"更多信息 → 仍要运行"）。这两条必须写在 README 与下载页显眼处，否则用户会以为是病毒。有预算后再补 Developer ID + 公证 + Windows 代码签名。

### 13.4 Linux 的态度

源码 + best-effort tar.gz + 一段"需要 GTK 4.14 / WebKitGTK 6.0，否则没有页面"的说明；Flatpak（能自带依赖）放二期。不做 deb/rpm 承诺。

---

## 14. 首次运行与空状态

1. 首启：一个"使用须知"对话框（本工具仅供下载你有权保存的内容；遵守平台条款与当地法律；本程序无后端、不上传任何数据）+ `我同意`。同意版本号存 settings，改了重弹。**不做强制用户协议墙，一屏读完即可。**
2. 主窗口直接打开新标签页（不是欢迎向导）。
3. 空状态文案都要有：没有标签 / 未检测到媒体（YouTube 页解析失败）/ 下载列表为空 / 组件缺失 / WebView2 缺失（专门一句 + "安装 WebView2 Runtime"外链）。
4. 解析库缺失或坏掉时，工具栏「媒体」按钮变灰并在 tooltip 里给原因 + 一个"修复组件"按钮（= §9 的重新解包）。

---

## 15. 开工前的验证（一次性 spike，不进主线、不写测试）

按危险程度排序，S1/S2 失败会改变设计，不是改代码。

| # | 验什么 | 不通怎么办 |
|---|---|---|
| S1 | 从 nsh Rust 应用 `spawn` 子进程（yt-dlp）并**流式读 stdout**、能 kill、能在 `background/blocking` 与主线程之间安全传信号 | 换成自己的 tokio 线程池 + channel；确认不与 nsh 事件循环冲突 |
| S2 | **Windows 上浮层与 WebView2 子窗口的遮挡顺序**。nsh 文档明写 Windows 上"NSH content drawn over it (a dialog, a sheet) stays **under** it" → §5.2 那种"盖在页面右上角的浮窗"在 Windows 可能被压在页面下 | 退化为挤压式面板（内容区右侧一列，不覆盖页面），macOS/Linux 保持浮窗；或独立 always-on-top 子窗口跟随 |
| S3 | `nsh package` 之后把 bin 拷进 macOS `.app/Contents/Resources/bin` 并让运行时找到（`current_exe` 相对路径），以及 Windows 的 Inno `.iss` 是 nsh 生成的——后处理 `.iss` 还是只发 zip | 决定 Windows 发 zip + "解压即用"，或写一个 `.iss` 补丁步骤 |
| S4 | `nsh-updater` 在全 Rust 应用里的真实用法（自备 HTTP transport、`Installation::install` 在 macOS/Windows 的可行性、装在 Program Files 时 `canInstall=false` 的 UX） | 自写 GitHub Releases 检查 + 下载 + 替换（工作量 +1 天） |
| S5 | 一个窗口里挂多个 `web_view`（≥6 标签）的内存与切换；"丢弃"策略（不渲染即卸载元素）在 nsh 里的正确写法；标签切换后页面是否保活 | 用"只保留活动 + 最近 2 个"的上限策略 |
| S6 | CI 里 Linux 装齐 GTK 4.14 / WebKitGTK 6.0 的可复现性（apt 源版本够不够） | Linux 降级为"只发 Flatpak 或干脆不发二进制" |
| S7 | 拿 15–20 个真实站点（TikTok / B 站 / 快手 / 带嵌播器的博客与新闻页 / GitHub / MDN / 搜索引擎 / 直播站各几例）跑一遍注入脚本，打出每站**目录折叠后**的媒体地址条数 | 校准 §8.1.2 的阈值；若 3 这条线明显不对，就按站点类别调，或直接改成"只在手点「媒体」时弹"。fixture 只证明形状正确，**真站点的虚高程度必须在这里量**（务必含带 iframe 的页与懒挂 MSE 的页两类） |
| S8 | 在 arm64 runner 上交叉打 `--arch x86_64` 的 macOS 包是否顺利（nsh 的 runner 构建 + 上游 x86_64 资产取用） | 不通就加一个 Intel job（或 `macos-13`）单独跑那份 |
| S9 | 在**住宅网络**下实测 7 个白名单站点各 3–5 条真实 URL 的解析与下载成功率，并记录 qjs 解签的成功情况（本机是云 IP，测出的失败率不能代表普通用户） | 成功率太低的站移出 §7.1；qjs 解不动就按 §9.1 换 deno（改一处常量 + 资产映射） |
| S10 | **Shorts 在 WKWebView 里播不出来**（2026-12-13 本机实测：`youtube.com/shorts/<id>` 报"视频无法播放"，同一 URL 在 Safari 里同样报错，而普通 watch 页在本应用内正常播放）。结论：这是 WebKit 在本机（Intel / macOS 14）解不了 shorts 只发的 AV1/VP9+Opus 自适应流，**不是本应用的 webview 配置、也不是 cookie/consent**（页面框架、侧栏、点赞数、下一条缩略图都正常，`curl` 取 watch 页 `playabilityStatus` 为 `OK`，无 bot 拦截） | 不修：下载路径（yt-dlp）不受影响，工具栏在 shorts 页照常出「下载」。若以后要能播，只能引导用户用系统浏览器打开，或换 Chromium 内核（不在本版本范围） |

---

## 16. 留给实现的自由度

具体组件拆分与命名、样式 token 数值、`settings.json`/`tasks.json` 的字段微调、日志级别、单测与 e2e 测试选型（nsh headless `nsh test` / `cargo test` 都能测真 UI）、错误文案的措辞、deny 列表的具体条目、以及任何不影响 §1–§15 行为的决定。

## 17. 需要 owner 填的空

1. 开源仓库：**`nextwhale/medioloader-opensource`**（与现有远端同 org；你回的"可以"我按这个填）。它进 `nsh.json` 的 `updater.github`、release 链接、README badge——全走一个常量，改名成本为 0。
2. 专业版官网域名**尚未定**：现在用占位 `https://www.medioloader-pro.com/`（单一常量 `PRO_SITE_URL`，§8.3 / §12 / 新标签页都从它取带 utm 的 URL）。定了只改这一处。
3. 产品名：**`MedioLoader Lite`**，`id: com.medioloader.lite`（owner 已定，与专业版区分）。
4. 推荐卡**可以逐站承诺**（owner 已定，理由：专业版的 m3u8 下载是通用的）→ §8.2 已改成"这个站点的视频，用专业版可免费下载"+ 1000+ 的通用能力句，仍然不带站点清单文件、不写站点名。
5. "清除浏览数据"（owner 已定）：**不清 cookie / localStorage**，改成 设置 → **释放空间**，只删本应用 `cache/` 与残留 `.part`，点完直接报"已释放 X MB"，不要求重启（§3.4、§12.3）。
6. 注：**自更新在首次公开 release 之前无法端到端验证**。发布流水线必须先跑一个 throwaway tag 走通 §13.2 第 4–7 步，再发正式版本。
7. ~~脚本引擎选 qjs 还是 deno~~ → **已定：内置 qjs**（owner："先用着看看"）。落点：§9.1 资产映射、§7.2 与 §7.3 的 `--js-runtimes quickjs:<dataDir>/bin/qjs`、§15-S9 复查。
8. **白名单从 1 站扩到 7 站**（YouTube + TikTok + X + Instagram + Twitch + Vimeo + Reddit）：增长诉求我照做了，代价说清楚——专业版"支持 N 站"的卖点被切掉一块。我把边界钉在**只做单条下载，不做批量 / 列表 / 频道 / 直播**（§7.1、§8.1 的 A 型卡），批量与长尾站点仍属专业版。我补的 2 个是 Vimeo 与 Reddit（yt-dlp 原生支持、单条多数不需登录、下载诉求强）；没选 Facebook（几乎必须 cookie，抽取器不稳）、Dailymotion（诉求弱）、SoundCloud（与"仅音频"重叠）。换哪个都行，是 `sites.rs` 里一行。
9. ~~取消转码的可见后果~~ → **已定**：不做自动救，改为如实提示，文案由 owner 给（§7.3 的 `player.unsupported`，macOS 原话"QuickTime 不支持 %{format} 格式！请在 Finder 中通过其它播放器（如 VLC 等）播放，或下载专业版转码。"），并把"专业版能转码"作为第二个引流点（`utm_medium=format-hint`）。
