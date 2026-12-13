# MedioLoader Lite — 全项目代码审查

审查日期 2026-12-13 · 分支 `dev` · 审查基线 `7898610`
方法:5 个只读评审分片(核心/下载/安全/UI/规格一致性)并行跑,父级逐条复核证据后才写入。
标注:`[已复核]` = 我自己在代码/`cargo tree`/上游实测里验证过;`[评审报告]` = 有 `path:line` 证据但我没二次验证。

共发现 **34 项**。**三轮修掉 25 项**,提交 `b36e10d`(第一轮 11 项)、`03a215b` + `33d9e65`(直播、缩略图、端到端下载测试)、`9a17962`(自更新接线)、`40e7bbd`(GPL 对应源码 + CI)、`5b3c9a1`(TLS/oEmbed/探针)、`2dae0c5`(账号界面,Firefox 出局)。
**非目标(付费/额度/锁屏/去广告/短剧/后端)零泄漏** [已复核]。
当前:`cargo test --offline` 544 lib + 集成全绿、`cargo clippy --all-targets` 0 告警、`cargo fmt --check` 干净、`nsh check` 通过。

---

## 1. 第一轮已修(`b36e10d`)

| # | 严重度 | 位置 | 问题 | 修法 |
|---|---|---|---|---|
| 1 | **P0** | `Cargo.toml:41-48` | Windows / Linux 发布包**根本没有 web view**:两个平台 crate 的 `webview` 不在 `default` 里,而本仓 `default-features = false`。nsh-core 于是对每个 web-view 节点回 `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`(`nsh-platform-linux-0.9.0/src/app.rs:529 web_views: cfg!(feature = "webview")`),产品打开就是空窗口。macOS 无此门,所以本机开发永远看不见 | 补 `webview`(Linux/Windows) |
| 2 | **P0** | `Cargo.toml:41-48` | **自更新在任何发布包里都不可能生效**:`updater` feature 同理没开,`prompt_for_update` / `set_update_presenter` 只会回 "this runtime was built without the NSH platform crate's feature `updater`"。`cargo tree -e features -i nsh-core` 实测**没有** `nsh-core feature "updater"` [已复核] | 三平台补 `updater` |
| 3 | **P1** | `src/components.rs:150-162` | §9.2 刚做的组件更新**下次启动就被抹掉**:`ensure_installed` 用等值比较(`marker == 打包 tag`),下载后写的 `.version` 是更新的 tag → 不等 → 把包内旧二进制盖回去。面板「更新」按一次也回滚一次 | 改成"装着的版本不比包内旧就跳过",走 `update::is_newer` |
| 4 | **P1** | `src/ui/shell.rs:148-157` + `src/download/queue.rs:567-585` | **导入的 cookie 到不了下载**:队列构造时传 `None`,而嗅探路径是传的(`lib.rs:396`)。用户点「导入登录状态」→ 面板能出清晰度 → 下载仍撞同一道墙,并被提示去导入刚导入过的东西。plan Task 14 早写了这条"断链" | 传 `cookies.txt` 的**位置**,每次 spawn 现判文件是否存在 |
| 5 | **P1** | `src/ui/panel.rs:1096-1113` | `begin_first_screen` 是唯一点不动 `open_page` 的页面写入:换标签/换页时只改 header 与 `page_url`,**旧页的 40 行清晰度留着** → 一次点击可拼出"B 页 URL + A 页 format id"的任务 | 补同一套 SPA 重置 |
| 6 | **P1** | `src/ui/panel.rs:1116-1132` | 注释与实现都假设"丢掉 `Spawned` 句柄即取消"。**nsh 0.9 的 `spawn` 是 detached**(`element/task.rs:1172`,`Task::drop` 只取消未 detach 的),真取消只有 `Spawned::cancel()`(`element/ambient.rs:1491`)[已复核]。后果:关面板后 60 秒的元数据读还在跑,答案回来又把面板打开 | `close`/`Drop`/`hold_sniff` 改调 `cancel()`;迟到的 oEmbed 答案加页比对 |
| 7 | **P1** | `src/ui/panel.rs:334-341` | Auto 开着时**点过 ✕ 的页面会被重开**:缓存答案在任意无关信号(切标签、静音、换主题)上同步回填 | 加"该页已展示并关闭"守卫 + 回归测试 |
| 8 | **P2** | `src/ui/panel.rs:1331-1338,1436-1438,1636-1650` | 挤压式(Windows)列高度按**整窗**算,没减标签条+工具栏 84pt;`footer_height` 又少算 pb/gap 与三行提示 → 列 `overflow_hidden` 把刚钉到底部的「下载」裁出屏幕 | 容器预算带 `chrome`;footer 按真实排版算 |
| 9 | **P2** | `src/ui/shell.rs:1411-1417` | 绝对定位的主题/设置组压在标签条行尾的「+」上(右内缩量相同,「+」是行内最后一个 child) | 预留 `SYSTEM_GROUP_WIDTH` |
| 10 | **P2** | `src/pageprobe.rs:433-445` | `host_of` 不剥根 FQDN 尾点,而 `sites::parse`(`sites.rs:280`)与 `DenyList::contains`(`promo.rs:536`)都剥 → `example.com.` 与 `example.com` 是**两个 promo_seen 键、两个日预算名额**,「不再提示」各关各的(违反 §8.1.4) | 统一在 `host_of` 规范 + 两处断言 |
| 11 | **P2** | `src/components/update.rs:677-692` | `sweep` 逐个 `apply` 时用 `rows()` 整体重建 signal,而 `failed` 只活在 signal 里 → 一个组件的成功抹掉另一个的"检查失败" | 重建时保留其它行的 `failed` |

## 1.5 第二轮已修

| # | 严重度 | 位置 | 问题 | 修法 | 提交 |
|---|---|---|---|---|---|
| 12 | **P1** | `src/updater.rs` + `src/ui/settings.rs:244-278` | 自更新**只看得见、点不动**:`download` / `install_and_restart` / `open_release_page` / `UpdateBadge` 全无调用方;而廉价的 manifest 探测把 `PlatformStatus::Published`(= 本架构有发布)直接渲染成"发现新版本,退出时安装"(`settings.rs:256`),每次手点都骗人 | `UpdateStatus` 换成真实状态机(`Checking/UpToDate/NotPublished/Available{version,can_install}/Downloading(f32)/Ready{version}`),`from_platform` 让探测**结构上不可能**产出 `Available`;接上 下载更新 → 进度 → 重启安装/退出时安装,`can_install=false` 时给"打开发布页 + 原因";`armed_prompt()` 让重启后从 `update.json` 恢复的 Ready 是真按钮;`install_blocker` 的位置规则改为**仅 macOS**(否则 Windows/Linux 的正式包全被判"开发版",永远禁掉自更新) | `9a17962` |
| 13 | **P1** | `src/sites.rs:362-373,433-436` + `src/sniff/mod.rs:166-182` | **直播被当可下载单条**:`/live/<id>`、`/i/spaces/<id>` 判 `Single`,全仓 `is_live` 零命中,与 README「No live recording」自相矛盾 | 两处都堵:显式 live/spaces URL 不再 `Single`(走推荐卡);`parse_dump` 按 `is_live`/`live_status=="is_live"` 拒绝 —— 这是唯一能同时挡住 `watch?v=` 直播态的地方,`was_live` 不动(已结束的直播就是能下的 VOD) | `03a215b` |
| 14 | **P1** | `scripts/fetch-components.sh` + `.github/workflows/release.yml` + `scripts/check-artifacts.sh` | **GPL 对应源码没进发布包**,而 `THIRD_PARTY_LICENSES.md:68` 与 README 都声称进了(比没写更糟);FFmpeg 无源码说法、无 §6(b) 承诺;CI 不跑任何检查;`NSH_VERSION` 定义了从没被引用 | 选"复制进包":脚本已抓 `build/vendor/yt-dlp-<tag>.tar.gz` 并验过摘要 → 打进每个 bundle;`check-artifacts.sh` 解包核对包内文件与记录摘要,**不符即拒绝发布**;FFmpeg 改为写明自报版本 + `configuration:` 行 + 逐库 URL,并在随包 NOTICE 给 GPLv3 §6(b) 三年书面承诺;新增 CI `check` 作业(fmt / clippy `-D warnings` / `cargo test` / `nsh check`)作为 build 的前置,加 `scripts/check-nsh-version.sh` 钉版本与 `nsh.json` 区间,加 `sha256sum -c` 复核 | `40e7bbd` |
| 15 | **P2** | `src/ui/panel.rs:900-926` | 缩略图是远端答案里**唯一被取用而非打印**的字段:无 `capabilities` 时 `file:` 与任意 http 主机照收(盲 SSRF / 带用户 IP 的跟踪像素 / 读本机文件) | 新增 `remote_image`,只放行 `https://` 且含路径的串 + 六例 hostile 断言 | `03a215b` |
| 16 | — | `tests/panel_mount.rs:355-404` | DoD 2 的"下载完成、文件存在"从来没有测试拉起过真子进程 | 假 `bin/yt-dlp` 认 `-J` 与 `-o` 两种调用:真 spawn、真写文件、真收进度行,断言文件落在选定目录且行不再停在下载中 | `03a215b` |

---

## 1.8 第三轮已修

| # | 严重度 | 位置 | 问题 | 修法 | 提交 |
|---|---|---|---|---|---|
| 17 | **P1** | `src/account.rs` + `src/ui/panel.rs:2126+` + `src/lib.rs` | 账号导入只有"登录墙后的一个 Firefox 按钮":六个浏览器枚举、`import_file`、`clear`、八个 `account.*` 文案全都没调用方,导入的凭据在应用内无法移除 | 面板一处 `account_body` 画全(被两处复用,不重复):浏览器选择(Chrome/Edge/Brave/Chromium/Safari,**Firefox 按业主决定整族移除**、默认 Chrome)、导入(单飞锁)、`sign_in_hint` + `open_login`(系统浏览器,`utm_medium=account-hint`)、状态行、失败原因、`quit_hint`、手动 `cookies.txt`(`account::import_path`,先量大小再读,失败归闭合枚举)、清除(`account::clear` → `account.cleared/clear_failed`)。README 两份的"在设置里导入"随之改成如实描述 | `2dae0c5` |
| 18 | **P2** | `src/sniff/mod.rs:126-154` | `--no-check-certificates` 与 `--cookies` 同时出现:中间人可冒充白名单站点,一次拿走登录态并编造格式列表(§7.2 的容错与 §12 的 cookie 相互打架) | 业主定为**互斥**:带 cookie 必须验证书,不带的保留容错;spec §7.2 的 argv 块与理由同步改写,两条断言钉住 | `5b3c9a1` |
| 19 | **P2** | `src/sniff/oembed.rs:466-482` | oEmbed 允许重定向到任意 host、响应体无上限、`text()` 再拷一份 | 只接受 2xx + 最终 host 仍是所请求端点(X 的 `publish.twitter.com→publish.x.com` 按实测记为唯一允许的一跳)+ body ≤ 64KiB;顺带修掉"丢句柄即取消"的错误注释(nsh 0.9 `spawn` 是 detached) | `5b3c9a1` |
| 20 | **P2** | `src/pageprobe.rs:251-269` | 500 条候选的线性 `contains` 嵌套:最坏 ~125k 次 KB 级 memcmp,每条消息都跑在应用线程上,而消息条数由页面决定 | 判重改集合,向量仍保首见顺序(`fold_manifests` 依赖它) | `5b3c9a1` |
| 21 | **P3** | `src/lib.rs:573-574,928-950` | 每次嗅探都在引擎线程读 `cookies.txt` 数行数 | 改为启动后一次性后台播种;导入/清除各自直接写标志(值只在这两处变) | `2dae0c5` |

> 探针的"每标签合并"未做:shell 本来就是每个标签保留最新一份上报(`shell.rs:1641-1649`),重复消息替换而非累积,所以剩下的只有单条成本,已由 #20 解决。

## 2. 未修 — 需要产品决定或成块工作量

### P1 · 设置页缺 G6 三项 `[已复核]`
`Settings::search_engine` 只被读一次(`shell.rs:1271`)、`download_subtitles` 只被 `args.rs:214` 读,**都没有任何 UI 写入**;`Settings::migrating`(`settings.rs:214`)从未被赋值,`choose_download_dir`(`ui/settings.rs:983-1001`)只是改字符串 —— spec §6.2 要求"复制旧目录 → 校验 → 删旧",并有进度、禁止二次迁移、目录消失时红字回退。`StorageScan.reclaimable` 算出来了但从不显示,而 §12.3 要求「释放空间」旁实时显示可释放量。

附带:`ProcLauncher` 快照的是构造时的 `Settings`,所以将来加了字幕开关,正在跑的任务也不会变。

### P2 · 队列两处落盘/状态正确性 —— **按业主决定不做**
业主 2026-12-13:"下载任务不用做太好"。以下两项记录在案,不在本轮范围:
1. `queue.rs:883-886` `let _ = run.kill();` 丢弃返回值。子进程已退出时 `kill()` 返回 `false`(注释明写"that exit is a completion, not a pause"),但 `pause` 照样置 `Paused` → 已下完的文件配一行"已暂停",下次「继续」重新占名 `X (1)`、清零进度、**重下一遍**。
2. `queue.rs:1399-1406` 的兜底链把 `report.already` 也算作本任务的文件,而 6 行后的注释说"exit 0 但没有文件绝不能报 Done";加上 `scan_output`(`:1760`)大小写敏感、而占位/预留那半边(`finish.rs:119`、`queue.rs:1557-1561`)是小写比较 —— 大小写不敏感卷上,别人放的 `movie.mp4` 会被认成 `Movie` 任务的成果。

### P2/P3 · 其余(证据在括号内)
| 严重度 | 问题 | 位置 |
|---|---|---|
| P2 | 频道切换与在途检查竞态:检查用发起时的 `previous.channel`,回填时不比对当前频道 → nightly 的 tag 能写进 stable 记录,行显示假更新、下载 404 | `components/update.rs:670-693` |
| P2 | 释放空间 / 扫描目录 / 读许可文件都在**引擎线程**上跑(进入存储页即整窗卡顿,下载目录常是网络盘/iCloud) | `ui/settings.rs:1026,935,1052` |
| P2 | Windows 上暂停/取消在引擎线程等 `taskkill /F /T` 退出 | `proc.rs:345-350` |
| P3 | 校验通过的 `.part` 改名前没 `sync_all`(`store.rs:76-80` 对 JSON 做了并解释了原因);掉电可留下指向空文件的 `bin/yt-dlp` + 声称成功的 marker | `components/update.rs:868-899` |
| P3 | 组件下载期间退出应用会留下 `curl` 继续写最长 900s;队列的 `Drop` 会杀子进程,这里没有等价守卫 | `components/update.rs:776-800` |
| P3 | `digest_for_asset` 取 sums 文件优先但**不交叉校验**;打包脚本要求两者一致才收,运行时却会装脚本会拒的版本 | `components/update.rs:424-470` |
| P3 | 浮窗「更新」在 §9.2 接线后语义仍是"重铺包内那份",不是下载新库(设置页才是真更新) | `lib.rs:577-597` |
| P3 | `set_application_menu` 在 `shell()` 里只求值一次 → 切语言后 File/View/新建标签等菜单项仍是旧文案 | `ui/shell.rs:1364-1398` |
| P3 | 日预算与"已导入"时间戳按 **UTC** 算,spec §8.1.5 写的是本地日期:zh-CN 用户 08:00 换额度,一个本地日内最多可弹 10 次卡 | `ui/shell.rs:1003,1014`、`lib.rs:491` |
| P3 | 死码/名不副实:`panels_overlay()` 与 `PANEL_OVERLAYS` 无生产调用方、`Tabs::revive`/`mark_discarded`/`ShellSlots::empty` 仅测试用、`panel_slot` 的 `media_button` 参数被 `let _ =` 丢掉;`UpdateBadge`/`updater::badge`/`skip_version` 在自更新接线后仍未画进工具栏 | `ui/shell.rs:87,123,318,333,1170`、`ui/panel.rs:1354`、`updater.rs:163,275,629` |
| P3 | README 仍有两处说了当前构建做不到的事:设置里的浏览器登录导入(实际只有面板内 Firefox 一个按钮)、Windows 缺 WebView2 时的提示页 | `README.md:109-135` |
| P3 | 标签页 favicon 未实现(设计上不联网,故无隐私风险,但 §5.1 写了);关窗询问 + 托盘 + `nsh.json` 的 `quitMode` 未做;§14.3 的组件缺失/WebView2 缺失空态只写日志 | `ui/shell.rs:160,180`、`site_icons.rs:12` |

---

## 3. 规格一致性摘要

| spec | 结论 |
|---|---|
| §7 嗅探/下载、§8 推荐卡 | **最扎实**。两阶段面板、`--no-playlist --playlist-items 1` 全覆盖、`SniffError::NotASingleVideo` 挡合集(现在也挡直播)、A/B 卡门链只有一条、日预算与角标语义、owner 原话文案、deny 表三类行语义,都有指名 spec 的测试 |
| §9.1/§9.2 组件 | 已实现并联网实测通过;两处有意偏离(上游资产名 `release_asset`、冒烟测试前移到改名之前)已记在 plan 变更记录 |
| §10 自更新 | 第二轮已接成可用(见 #12);仍缺:工具栏三态角标、`skip_version` 的"不再提示此版本" |
| §11 多语言/主题 | 主题与语言切换达标(本轮加了工具栏深浅色按钮);缺语言地球下拉、`Intl` 格式化(现在手写 `format_bytes`/`seconds_label`) |
| §12 账号/释放空间 | 两边都到位:释放空间不碰 cookie/站点数据(有测试);导入按 §12.1 画全(五浏览器 + 手动 `cookies.txt` + 清除 + 失败三件套),Firefox 按业主决定移除,cookie 也确实进下载(#4)。**残留风险**:Chrome 系在 Windows 127+ 的 app-bound 加密能否读到,未验 |
| §5/§6 UI 与数据 | 浮窗几何、侧栏、原子写、有界状态都对;缺:目录迁移、搜索引擎/字幕开关、favicon、关窗询问 + 托盘 |
| §13 打包 | macOS 分架构、DMG/tar.gz、manifest 签名、**GPL 对应源码与 CI 检查门(第二轮补)** 都对;缺 Windows `.iss`/`setup.exe`(实际决定发 zip,spec 未同步) |
| §14 首启 | 使用须知、新标签页、空态在;缺:组件/WebView2 缺失的可见空态、首启页的 Gatekeeper 说明 |
| §2 非目标 | 干净:无付费/额度/锁屏/去广告/短剧/后端;`Converting` 状态与 `--embed-subs` 都不存在;直播入口已封 |
| 隐私 | 出站 host 只有 GitHub、专业版官网(仅点击时经系统浏览器)、用户访问的站及其 oEmbed 端点、用户选择的搜索引擎;无遥测、无设备 id。`publish.twitter.com` 与 `x.com` 不同注册域,README"只访问你去的站"措辞偏松但不算假 |

## 4. DoD 现状(plan 末尾)

| DoD | 状态 |
|---|---|
| 1 测试/`nsh check`/打包 | 测试与 check 绿;**CI 现在有 `check` 作业**(`40e7bbd`);`nsh package` 仍只在一次性 tag 上验过 macOS |
| 2 干净机:标题<1s → 清晰度<20s → 下载完成、文件存在 | 真机验过"标题+清晰度+底部下载";**落盘与收尾由 `the_picked_format_lands_on_disk_and_the_row_finishes` 覆盖**(假库真 spawn 真写文件);真 `yt-dlp` 的完整下载仍只在人工测试里跑过 |
| 3 非白名单站 ≥3 条才弹卡等 | 逻辑 + 三条 headless 集成测试齐;真实站点数字未测(§15-S7) |
| 4 断网点检查/下载更新 | 组件那半有测试;应用自更新那半已改为**如实措辞**并有 `tests/update_flow.rs` 四条;断网真机仍未跑 |
| 5 除 GitHub 与用户访问外无第三方请求 | 代码审查成立,**无测试** |

## 5. 建议的下一步顺序

1. **设置缺的三项**(搜索引擎、字幕开关、目录迁移)—— 唯一剩下的 P1 功能缺口。
2. 菜单重译、UTC 日期、存储扫描移出引擎线程、`LibOutdated` 的第二个触发条件(库龄 >90 天)未实现(P2/P3)。
3. 死码清理:`panels_overlay`、`UpdateBadge`/`updater::badge`/`skip_version` 仍未画进工具栏(P3)。
4. 发布前:按 plan Task 21 跑一次 throwaway tag,验证 §13.2 第 4–7 步、`armed_prompt` 的跨进程安装,以及 Chrome 系在 Windows 127+ app-bound 加密下到底能不能读(§12.1 移除 Firefox 后这是主路径的唯一风险)。
