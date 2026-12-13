# 页面媒体信号计数与 `PROMO_MIN_STREAMS` 记录（S7 的一半，Task 12 Step 3）

> 对应：plan Task 12、spec §8.1.2、§15-S7。阈值常量在 `src/cfg.rs`（`PROMO_MIN_STREAMS = 3`），
> 消费方是 Task 13 的 `promo::decide`。回炉后的版本（R12 评审 6 条 + 3 条 P3）：折叠、主帧守卫、
> 零替换探针、载荷字节闸、懒挂 MSE 二次上报、`root_host_of` 单点 eTLD+1。

## 口径

`distinctStreams` = **当前页面视图**（一次站内换页就重新计）内、折叠后的媒体流条数：

- 去重键 = **registrable domain + path**（`psl::domain_str` 取 eTLD+1；query、hash、端口剥掉，host 小写、path 保大小写）。
  与 §8.1.4 的 `promoSeen` 同一个键：`pageprobe::root_host_of(url)` 已导出，Task 13 的 `promo::root_host` 直接委托它。
  同一处切分的**未折叠版**也导出了：`pageprobe::host_of(url) -> Option<String>`（小写、去端口/query/hash、保留子域）。
  deny 表里的**主机行**（`apps.apple.com` 只关 App Store，`tv.apple.com` 仍可弹）只能靠它命中，
  而 `root_host_of == host_of(url).map(registrable)` 由构造保证两者不会漂移。
- **IP 字面量例外**：PSL 的 `*` 兜底规则会把 `127.0.0.1` 读成"后缀 `1`、注册域 `0.1`"，
  `192.168.1.10` 与 `10.20.1.10` 因此会变成同一个"站点"。NAS/摄像头/本地 dev server 直接按 IP 发媒体是真实场景，
  所以 IP 主机整串用作键（`[::1]` 同理）。`is_ip_literal` 只认 `[` 前缀与全数字点分两种形态——
  写"含冒号即 IP"会把 `example.com:8080` 误判成 IPv6。
- 只认 11 个容器/清单扩展名：`.m3u8 .mpd .mp4 .webm .mkv .mov .flv .m4a .mp3 .aac .opus`。
  `.ts` / `.m4s` / `.ogg-seg` 一类分片永不计——一条 HLS 会发 40+ 个分片请求。两侧规则对齐：
  Rust 要求点前必须有文件名（`dot > 0`），JS 正则写成 `/\/[^/]+\.(?:…)$/i`，所以 `/.mp4` 在两边都不是流。
- **清单目录折叠**（回炉新增，`fold_manifests`，落在 `distinct_keys` 内部，`on_message` 与 `dedup_count` 共用同一条规则）：
  1. 每个清单（`.m3u8` / `.mpd`）是一支 title；
  2. 非清单条目并入"目录是其路径前缀、且同 registrable domain"的清单；
  3. 嵌在另一清单目录下的清单并入那条（hls.js 的 level playlist 靠这条压掉）；
  4. 同目录的兄弟清单各自独立（护住 `three_m3u8_paths_are_three_streams`）；
  5. `blob:` 永不并入任何清单。
  不折叠的实测后果：一支 DASH 视频 = blob + `.mpd` + 两个 `init.mp4` = **4 条**，直接越过 `>= 3`，
  也就是"博客嵌一个 dash.js 播放器就自动弹卡"。
- 上限：一页最多 500 条不同候选（`pageprobe::MAX_CANDIDATES`，JS 侧 `MAX_KEYS` 同一个数）。
  选 500 的理由：判据是 `>= 3`，500 条容器级 URL 早已越过任何疑问；一条键几十字节，一页报告几十 KB；
  而"标签页开一整天 SPA 导航"的真实请求量（每条视频几百个分片）是无界的，必须有上限。
- **载荷（v2，R14 之后）**：`{v:2, href, candidates, hasBlob, truncated}`。`href` 是报告那一刻的
  `location.href` **原值**——不折大小写、不剥 query/hash，因为 Task 14 的 `Tabs::set_probe` 拿它和
  tab 自己的 url 字符串比，两边归一化规则不同就等于把所有诚实报告丢掉。`pageprobe` 只原样转交，
  **不做匹配判断**（匹配是 shell 的事，它才知道 tab.url）。
- **`truncated` 的语义**：它只说"**候选清单被截断**"（撞到 500 上限），不是"streams 是下界"——
  折叠之后 500 条候选可以折成 2 条 title。至于"载荷太大根本不读"：`on_message` 现在返回
  `Option<ProbeReport>`，**拒收/脏报文一律 `None`**，shell 只在 `Some` 时写状态，所以
  "页面上任何脚本调一次 `window.nsh.postMessage("hi")`"再也不能把该页的角标机会熄灭。
- 字节闸：`on_message` 先按 `json.len() > MAX_MESSAGE_BYTES`（500 × (4096 + 32) = 2,064,000）早退；
  合法最坏情况实测 2,048,912 B（500 条 × 4,092 B），余量 15,088 B，`the_gate_leaves_room_for_an_honest_report`
  现场量这一对。原来那句"这一侧不会解析过上界"是错的——`serde_json::from_str` 在拿到 `Wire`
  之前就已经把整个数组分配了（R12 实测 200k 条 = 6.8 MB = 125 ms 主线程）。
- **一次快照 = 一个页面视图（R14）**：`pushState` 不换文档，所以 `performance` 里旧页面的条目、
  `<video>` 上旧的 `blob:` src 会一直留着。发现 `location.href` 变化时（轮询或被 `post` 现场发现），
  探针把当前候选集**降级为 `before`**、清空 `keys`/`hasBlob`/`truncated`；之后只有**页面重新请求**
  的 URL（`PerformanceObserver` 的实时投递 = `live`）能重新进入，仅靠元素扫描或旧时间线条目
  "又看见一次"的不算。`before` 与 `keys` 都受 `MAX_KEYS` 封顶，不随会话增长。
  代价写在这里：导航检测有最多 1s 的滞后，**检测之前**发出的请求会被归到"谁都不是"（保守少算），
  换来的是"旧页面的数字绝不会被贴到新地址上"。

## 三个来源（以及为什么探针不替换任何页面函数）

来源是：媒体元素的 `src`/`currentSrc`、`performance.getEntriesByType('resource')` 时间线、
`PerformanceObserver({type:'resource', buffered:true})` 的实时投递。MSE 由 `srcObject.addSourceBuffer`
的鸭子类型识别（不是 `MediaSource` 构造 hook）；站内导航由每秒读一次 `location.href` 发现。

放弃 `fetch` / `XMLHttpRequest.open` / `MediaSource` / `createObjectURL` / `history.pushState` 的 Proxy 替换，
是因为 R12 在本机 JavaScriptCore（= WKWebView 引擎）实测：`String(proxy)` 答
`function ProxyObject() { [native code] }`——引擎内部类名泄漏，比 V8 下"名字缺失"是更强的指纹；
而原 harness 只断言 `/\[native code\]/`，对发布引擎恒过（等于没测）。伪装成原生函数在页面内做不到
（对象身份、属性形状、干净 realm 一比就穿），所以改成**根本不替换**：探针可以不被看见，
最好的办法是无处可看。观察够用已被真引擎证实（见下）。

关掉探针是调用方的决定：两个注入槽传空串即可（Task 14/15）。脚本里没有 in-page 开关——
`window` 上多一个 flag 正是这套设计要避免的标记，而且不该让页面能静音那个"决定要不要给它弹卡"的探针。

## 实测

### 1. `node scripts/probe-parity.mjs`（真跑 `assets/probe.js`，DOM/网络/定时器全 stub，零联网）

| fixture | 候选 | 折叠后 streams |
|---|---|---|
| `probe-hls.html`（流媒体站 watch 页） | 4：blob、master（两个 token）、广告 `.mp4`、下一集预载 | **4** |
| `probe-blog.html`（博客一支视频） | 1：`clip.mp4`（元素 + Range 请求各一次） | **1** |
| `probe-mse.html`（DASH/MSE 单视频） | 4：blob、`.mpd`、video/audio 两个 `init.mp4` | **2** |
| `probe-flood.html`（目录页预载 600 个清单） | 停在 500，`truncated: true`，并且补发一份快照把截断送到 Rust | 500 候选 |
| `probe-lazy.html`（load 之后才挂 MediaSource） | 挂载前 1 候选 `hasBlob:false`，挂载后再发一份 `hasBlob:true`，候选不增加（**合成事件**，见"仍未覆盖"） | 1 |
| SPA 换页（同文档） | 第一页 2 候选、`href` = 该页地址 → `pushState` 到新地址且**不发任何新请求** → 新快照 0 候选、`href` 已更新、`hasBlob:false`、不含上一页任何 URL；新页面自己再请求后 2 候选，上一页仍不复活 | — |

**站内导航靠什么发现**（Task 14/15 会照着接线，所以写在这里）：`NAV_POLL_MS = 1000`，每秒读一次
`location.href` 与上次比较；变了就**重置候选集**（见"一次快照 = 一个页面视图"）并 `schedule()`；
`post()` 自己也会先同步一次地址，所以"导航与下一次轮询之间到达的报文"不会被贴上旧地址。
轮询在报告数到 `MAX_REPORTS` 时随 `clearInterval` 一起停掉，`visibilitychange`（回到可见）再补一次
`schedule()`。代价是每秒一次字符串比较，收益是**不 hook `history.pushState`**——那是最后一个会
暴露身份的替换点。判别测试：`spa: and none of the previous page's urls`（不清集合 → 红）、
`spa: a post between navigation and the next tick carries the new address`（`post` 不同步 → 红）。
**如果 Task 14/15 的原生导航回调在 URL 变化时直接触发判定**，这个轮询可以降频到 5s 或删掉——
那时 URL 由 Rust 侧自己知道，探针只需要"再报一次"。

探针自证：`String(window.fetch)` / `XMLHttpRequest.prototype.open` / `MediaSource` /
`URL.createObjectURL` / `history.pushState` 在注入前后逐字节相同，`window` 命名字段无新增；
唯一残留是**一个不可枚举 symbol**（harness 断言 symbols 恰好 +1）。iframe 场景零上报。

关于那个 symbol：还能更隐蔽（R12 提的"每 tab 一个随机后缀、两次注入共用同一个键"是可行的，
集合仍是同一份），但它不是免费午餐——键必须由**调用方**持有，`INJECT_BEFORE`/`INJECT_AFTER`
就得从 `include_str!` 的 `pub const` 变成带占位符的模板，而"每 tab 一份随机值"的生命周期在
`ui/shell.rs`（Task 14）。挪到 `document` 上更只是换宿主、不减计数。所以本任务保留常量键，
把残留量实测钉死（names 不变、symbols +1）；将来 Task 14 若真要随机，正确接法是
shell 每 tab 生成键 → 注入时替换模板里的键，探针本身不需要改判定。

### 2. 真引擎：macOS WKWebView（JavaScriptCore）

验证脚本 `scripts/probe-engine-check.jxa.js`（**已入库**：`osascript -l JavaScript` 起 `WKWebView`，
用 `WKUserScript(source, injectionTime: .atDocumentStart, forMainFrameOnly:)` 注入真 `assets/probe.js`，
桥用 `document.title` 回传，避免为验证引入 delegate）。页面由本机 `python3 -m http.server 8731`
提供，全程不打外网。脚本头部写了用法：三个参数是 `assets/probe.js`、页面 URL、
`mainFrameOnly`（`true` = macOS/Linux 的注入范围，`false` = Windows 那种连子帧）。

原始回传（`scripts/probe-engine-check.jxa.js assets/probe.js http://127.0.0.1:8741/page.html true`，
页面 = MSE blob + `master.m3u8` + `720.m3u8` + `init.mp4` + XHR 的 `seg-1.ts` + 404 的 `absent.mp4` + `cover.jpg`）：

```json
{"v":2,"href":"http://127.0.0.1:8741/page.html","candidates":[
  "http://127.0.0.1:8741/master.m3u8",
  "http://127.0.0.1:8741/720.m3u8",
  "http://127.0.0.1:8741/init.mp4",
  "http://127.0.0.1:8741/absent.mp4",
  "blob:http://127.0.0.1:8741/92683fb9-4981-4890-92de-234014e7f4aa"],
 "hasBlob":true,"truncated":false}

{"kind":"identity",
 "fetch":"function fetch() {\n [native code]\n}",
 "fetchOwn":["length","name"],"fetchWritable":true,
 "open":"function open() {\n [native code]\n}",
 "mediaSource":"function MediaSource() {\n [native code]\n}",
 "createObjectURL":"function createObjectURL() {\n [native code]\n}",
 "pushState":"function pushState() {\n [native code]\n}",
 "proxyToString":"function ProxyObject() {\n [native code]\n}",
 "ownProps":936,"symbols":1,"isTop":true,"ownReports":2,"childReports":-1,"childLast":null}
```

读法（页面内容：MSE blob、`master.m3u8`、`720.m3u8`、`init.mp4`、XHR 的 `seg-1.ts`、404 的 `absent.mp4`、`cover.jpg`）：

- **观察够用**：清单与 init 全部进了候选，`.ts` 与 `.jpg` 没有，连返回 404 的那次 `fetch` 都留下了资源条目
  ——也就是"不 hook `fetch`/`XMLHttpRequest` 会瞎"这个担心在发布引擎上不成立。
- 这份候选过 Rust 的折叠是 **2**：根目录清单按规则 2 吸收同域其余文件，`blob:` 独立一条。
- 指纹面：`fetch` 的字符串、own 属性、`window.fetch` 的可写性都是原生本相，`getOwnPropertyNames(window)`
  与注入前同数，`getOwnPropertySymbols(window)` 只多那一个；而同一页面里现造一个 `Proxy`，
  JSC 直接答 **`function ProxyObject() { [native code] }`** ——R12 的结论在真引擎复现，
  这是这一版改成零替换的直接依据。
- 主帧守卫（第三个参数传 `false` = Windows 那种连子帧注入；宿主页 `child.html` 内嵌 `page.html`）：
  **有守卫** → `childReports: 0`、`childLast: null`，子帧脚本跑了但一声不响；
  **去掉守卫** → `childReports: 2`、`childLast: {"v":1,"candidates":…}`（那次跑在 v2 之前，载荷还没有
  `href`；行为与字段无关）—— 两份子帧快照进的是同一个 handler，正会把主帧计数替换掉。
  这就是第 1 条评审意见在真引擎上的复现。
- Windows / Linux：**未验证**。本机没有 WebView2 与 WebKitGTK 运行环境，
  `AddScriptToExecuteOnDocumentCreated` 的子帧行为目前只有源码依据（`nsh-platform-windows-0.9.0/src/native/web.rs:1999-2000`）
  和上面那条 JXA 复现（用 `forMainFrameOnly:false` 模拟同种注入范围）。

## 验收表（折叠的九个形状）

`src/pageprobe.rs` 的 `the_fold_matches_the_acceptance_table` + 三条 fixture 测试 + `twenty_representations_are_still_one_title`：

| 形状 | 输入 | streams |
|---|---|---|
| `dash-single` | manifest `/streams/9/manifest.mpd` + video/audio 两个 `init.mp4` + blob | **2** |
| `hls-watch`（fixture） | 两支不同目录的 m3u8 + 广告 mp4 + blob | **4** |
| `blog`（fixture） | 一支 mp4 | **1** |
| `flat-dash` | 清单与 init 同目录 + blob | **2** |
| `hls-levels` | master + 3 个嵌在子目录的 level playlist + blob | **2** |
| `20-reprs` | manifest + 20 个 `r{i}/init.mp4` + blob | **2** |
| `siblings` | 同目录三条 `.m3u8` | **3** |
| `cross-cdn` | 清单在 a.example.net、两个 init 在 b.other.net + blob | **4**（有意保留的高估残差） |
| `dash-noblob` | 同 dash-single，无 blob | **1** |
| `root-anchor` | 根目录清单 + 同域另一支 mp4 | **1**（规则 2 的激进角落，见下） |
| `root-anchor-blob` | 根目录清单 + blob | **2** |

`siblings=3` 与 `hls-watch=4` 是防"过折叠"的两只眼睛：把整个域名算一条会让 `siblings` 掉到 1，
顺手吃掉计划里那行 3 条 m3u8 = 3。`hls-levels=2` 是防"每个清单都算一条"这种最自然写法：
那样单支 hls.js 视频 = master + 3 level + blob = 5，折叠等于白做。
`root-anchor` 是规则 2 的直接后果（根目录清单的目录是 `/`，是该域所有路径的前缀），
写进表里而不是藏在实现里；真站点若证明这条不对，收紧的是"清单必须在非根目录"，不是规则 2 到 4。

## 对 `PROMO_MIN_STREAMS = 3` 的看法

**先说被这次改动推翻的那句**：上一版写"真视频站 watch 页在 4 上下，离 3 有 1 条余量"——
那个 4 其实是**一支 DASH 视频的分数**（blob + manifest + 两个 init），不是余量。折叠之后：
一支 MSE 视频 = 2，一支 mp4 = 1，两支以上才 3+。所以 3 这条线现在真的在数"几支视频"，
而不是在数"几个文件"。

- 保留 3 仍然成立，但理由换了：折叠后 3 ≈ "至少三支独立清单/文件"，
  单支自适应视频（2）与博客单文件（1）都在闸门下面 ✓，多支目录页（4）在上面 ✓。
- 阈值本身（3 还是 2）是产品决定，业主与 Main 在定；本轮不动 `cfg::PROMO_MIN_STREAMS`。
- 折叠后仍需知道的两个偏差方向：
  - **高估**：跨 CDN（清单与 init 不同 registrable，见 `cross-cdn`）；同一目录里放多支真实视频；
    `$Number$.mp4` 这种用 `.mp4` 命名的分片打包器（同目录会被折叠吸收，分子目录就吸收不到）。
  - **低估**：无扩展名的流式端点（`/play/12345`、`videoplayback`）一律不计——
    这是"只靠扩展名白名单、不维护站点表"的代价（§8.1.2 接受），此类站退化成"不自动弹"，
    用户仍可手点「媒体」（Task 13 的 `decide_manual`：streams ≥ 1 即弹）。
  - 结论同 §8.1.2：**数字只能当二元门槛**，卡片主标题不带数量。

## 这些主张是怎么被钉住的（变异证据）

Rust（`cargo test --offline pageprobe::`，每条改坏 → 变红 → 还原）：

| 改坏 | 变红 |
|---|---|
| 折叠去掉"同目录兄弟清单"例外 | `the_fold_matches_the_acceptance_table`（siblings 3→1） |
| 清单永不并入父清单（最自然写法） | 同上（hls-levels 2→4） |
| 折叠跨域（去掉 `anchor == host`） | 同上（cross-cdn 4→2） |
| 去掉 `MAX_MESSAGE_BYTES` 字节闸 | `an_oversized_payload_is_refused_and_says_so`（80k 条被解析成 `streams: 1`） |
| 去掉控制字符拒绝 | `a_candidate_with_a_control_character_is_not_a_stream` |
| `root_host_of` 不先剥 scheme/端口 | `root_host_of_wants_a_url_and_returns_a_site` |
| `host_of` 不折小写（`to_ascii_lowercase` → `to_string`） | `host_of_is_the_unfolded_half_of_root_host_of`：`left: Some("Apps.Apple.com")`，`right: Some("apps.apple.com")` |
| `is_ip_literal` 放宽成"含冒号即 IP" | `a_host_with_a_port_is_not_an_ip_literal` |
| 不剥 query | `one_signed_m3u8_requested_five_times_is_one_stream`、`samples_are_at_most_five_paths_in_first_seen_order`、MSE fixture |
| 白名单加 `ts` | `an_mpd_and_its_ts_segments_are_one_stream`、`the_extension_whitelist_is_exactly_the_specs_list` |
| 裸 host 代替 registrable | `cdn_subdomains_sharing_a_path_are_one_stream`、`the_key_uses_the_public_suffix_not_the_last_two_labels` |
| 两处上界同时去掉 | `a_page_cannot_blow_the_candidate_cap`（只去一处仍绿：字节闸管内存、slice 管工作量、break 管计数，各有分工） |
| IP 不当特例 | `registrable("127.0.0.1")` 答成 `"0.1"`，两条测试变红 |

JS（`node scripts/probe-parity.mjs`，同样逐条改坏）：

| 改坏 | 变红 |
|---|---|
| 去掉 `if (W.top !== W) return;` | `iframe: no report from a subframe`（4 posts） |
| `MAX_KEYS` 抬到 10000 | `flood: stops at MAX_KEYS`、`and says it truncated`、`truncation reaches Rust` |
| `buffered: true` → `false` | `observer: buffered replay covers a request made before the probe existed` |
| 去掉 `PerformanceObserver` 分支 | `spa: the first view is measured and named`、`observer: buffered replay …`、`buffer: …` |
| `resourcetimingbufferfull` 监听名写错 | `buffer: a full timeline is swept when it fills`（1→1 posts, 0 candidates） |
| 去掉 `loadedmetadata` 监听 | `lazy: the attach posted a later snapshot`、`and that snapshot says MSE` |
| `collect` 不再读 `srcObject` | `lazy: and that snapshot says MSE`（`hasBlob` 恒 false） |
| 去掉报告上限（`MAX_REPORTS` 两处） | `spa: the report ceiling holds under 260 waves`（271 posts） |
| 导航轮询读死值 | `spa: an address change with no new media re-reports` |
| 正则放宽成 `/\.(?:…)$/` | 三条 fixture 的候选集合断言 |
| 重新用 Proxy 包 `fetch` | `identity: no page function was replaced`、`the fetch object is the page's own` |
| 导航时不再重置候选集（只更新地址） | `spa: and none of the previous page's urls`（旧 URL 复活）、`the MSE flag did not survive the navigation`、`the new view is measured on its own`（累积成 4 条） |
| 重新放行 `before` 里的旧 URL | 同上三条 |
| `post` 不同步地址 | `spa: a post between navigation and the next tick carries the new address` |
| 载荷不带 `href` | 三条 fixture 的 `the payload names the page it was measured on` |

这四条跑在**影子副本**上（`PROBE_JS=/tmp/mut/probe.js node scripts/probe-parity.mjs`，harness 认这个
环境变量），不在共享工作树里植入变异——plan 里已把这条纪律写成硬约束。
Rust 侧对应的一条：脏报文/异版本/超长载荷现在返回 `None`，由 `empty_null_and_broken_json_report_zero`、
`a_payload_from_another_schema_is_no_media`、`an_oversized_payload_is_refused_and_says_so` 三条钉住；
改回"脏输入 = 零报告"时它们同时红，promo 接缝测试也会失去"只在 `Some` 时写"的前提。

**R12 的 N4 与修法**：原实现里 `markMediaSource` 自己调了一次 `schedule()`，harness 删掉它仍全绿——
因为 1s 的 `location.href` 轮询与 `loadedmetadata` 监听都能补出第二份快照，测到的是"最终会再报"，
不是"挂载这个事件本身能触发上报"。现在**只剩一条触发链**：`loadedmetadata`（捕获阶段）→ `schedule()` →
防抖结束时的 `collect()` 读 `srcObject` 置 `hasBlob` → `post()`；`markMediaSource` 只置位、不再调度。
lazy 场景**不调 `tick()`**，所以轮询不可能替它兜底；上表的单点变异（删监听 / 删 `srcObject` 读取）
各自单独变红。

## 仍未覆盖

- §15-S7 的完整形态：15–20 个真实站点（TikTok / B 站 / 快手 / 带嵌播器的博客与新闻页 / GitHub / MDN /
  搜索引擎 / 直播站）各跑一遍。本轮做的是本机 WKWebView + 本地 http 页面；真站点要联网，
  `scripts/probe-engine-check.jxa.js` 换 URL 就能复用（同一台机器、同一注入范围参数）。
- 折叠口径的四个待真站点验证项：跨 CDN（`cross-cdn` 会虚高）、根目录清单吸收整域（`root-anchor`）、
  `.mp4` 命名分片、以及 `$Number$` 打包器的目录习惯。
- **`probe-lazy.html` 用的是合成事件**：fixture 里是 `video.dispatchEvent(new Event('loadedmetadata'))`，
  它钉住的是"**我们的监听会响应这个事件**"，不是"真播放器会在同一时机派发这个事件"。
  后者（各播放器到底在 `srcObject` 挂载后多久发 `loadedmetadata`、有没有只走 `canplay` 的）归 §15-S7
  的真站点那一轮：若某站从不发这个事件，`hasBlob` 会停在 false，但候选清单里那条 `blob:` 通常仍在
  （因为多数播放器还是会给 `video.src` 赋 `blob:` URL），所以退化路径是"少一个布尔位"，不是"看不见媒体"。
- Windows / Linux 的真引擎验证：**未做**。本机没有 WebView2 运行时与 WebKitGTK 开发环境，
  Windows 的"连子帧一起注入"目前只有源码依据（`nsh-platform-windows-0.9.0/src/native/web.rs:1999-2000`）
  加本机以 `forMainFrameOnly:false` 做的同种注入范围复现。
- `window.nsh.postMessage` 的**帧身份**：如果将来 nsh 能在回调里带上 frameId，主帧守卫可以从"页面自证"
  变成"Rust 侧按帧存计数"，那时 iframe 里的播放器才有办法既看见又不冒充宿主。
