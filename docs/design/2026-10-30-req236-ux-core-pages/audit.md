---
type: design
slug: req236-ux-core-pages
date: 2026-10-30
status: draft
relates:
  - impharaon/alpha-work#118 T18(首页、对话、搜索、产物四页)与父 AC3
  - docs/design/2026-10-30-req236-ux-core-pages/frame.html(本稿的现状 / 改后对照,浅深两套)
  - docs/design/current/conversation-timeline/design.html · current/session-workspace/design.html · current/artifact-workbench/design.html(继承的活稿)
  - docs/design/2026-10-30-req236-results-rail/frame.html · 2026-10-30-req236-image-card/frame.html(同期已批,本稿不重画)
---

# 首页 · 对话 · 搜索 · 产物:逐页审查与改稿

## 给 owner 的总结

这四页大多数时候能用,真正挡住任务的有两处,都在对话页:一是打开一段对话时,内容没读到之前是一片空白,
读失败了也一直空白,没有字也没有按钮;二是回复失败时卡片直接贴模型服务的原话,本机记录里真实出现过
「预授权拒绝: member-only model 需 active 会员」,用户看不出是「这个模型要会员、可以换一个」。

- **首页**:每次启动其实都落在「新对话」页,而「全局配置未生效」的提醒只挂在很少到达的另一张首页上,
  配置写坏了启动后看不到。其余是几处工程话(「草稿目录未就绪」「模型状态链尚未就绪」)。
- **对话**:除上面两处,顶栏会把没生成标题的对话显示成英文时间戳(侧栏却写「新对话」),
  助手停下来等你批准时顶栏还写「正在生成…」;用户消息下面写「发往 Build」「发往 Alpha-readonly」这类内部代号;
  往上翻着看历史时发出新消息,视图不动,看不到刚发的那条。工具名字、来源标签、生图过程都已有别的票在改。
- **搜索**:第一次出稿。今天按原始标题搜:侧栏写「新对话」的,在这里是英文时间戳,搜「新对话」反而搜不到;
  同名对话(本机有 6 个都叫「Greeting」)分不清;输入后按回车没反应;列表还没读到时也说「没有匹配」。
- **产物**:结构问题(混进别的对话的图、技术信息挡在前面、下载失败难恢复)已由已批的「结果优先」稿解决,
  这里只剩六句警告和出错文字是工程话。

修法全在现有组件里改文字、状态和一两处交互,不加页面、不加功能、不加设置项。拆成四张票(见文末),
其中对话页那张要等联网失败分层与命名迁移两张在途票先合。

## 怎么看的

对着 worktree 的 `origin/alpha`(`0717f7d59`)逐页读代码,按「打开这一页 → 看到什么 → 想做 X 点哪里 → 失败时看到什么」走一遍。
只读取证:owner 机器上的启动时间线日志(`~/Library/Application Support/ai.opencode.desktop/logs/*/startup-timeline.log`)
与引擎库的**副本**(只取标题分布、错误名与状态码、发往的模式名的计数,不读对话正文)。没有启动任何应用。
截图证据:owner 提供的 `img11`(生图会话的工作过程展开)、`img12`(工作过程摘要行)、`img4`(侧栏更新提示)。

实测数据(下文引用时记作「本机库」或「启动日志」):

| 项 | 结果 |
| --- | --- |
| 本机库根会话 | 27 个;标题为 `New session - <ISO 时间>` 的 5 个(其中 4 个有消息,且恰好都是首轮回复失败的那 4 个);标题为 `Greeting` 的 6 个 |
| 用户消息发往的模式 | 70 条:`build` 65、`alpha-ask` 3、`alpha-readonly` 2 |
| 回合错误 | 5 条:4 条 `APIError`「Cannot connect to API: Request was cancelled.」(无状态码);1 条 `APIError` 402「预授权拒绝: member-only model 需 active 会员」 |
| 冷启动首页 → 新对话页 | 15 次启动(10-26 至 10-30)全部 `navigated`,首页存在 54–119 ms |

## 逐页审查表

等级:**挡任务** = 用户在这一步做不下去;**误导** = 界面说的与事实不符或让人得出错误结论;**打磨** = 工程话或小别扭,
且在同一组件内改文字或布局就能做完。归属:「本稿 Tn」= 文末票表第 n 张;「已归 #n」= 别的票已拥有;「不改」附理由。

### 首页(含新对话页与共用输入框)

| # | 位置 | 维度 | 现状(用户看到什么) | 等级 | 改法 | 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| H1 | `alpha-ui/AlphaHome.tsx:128-135` 只在 `/`;`alpha-new-session.tsx:113-121` 没有;启动落点 `sidebar/alpha-sidebar.tsx:801-808` | 可达性 | 全局配置写坏(整份被引擎忽略)时,提醒只挂在首页 `/`。启动必然落到新对话页(启动日志 15/15),首页只能点侧栏品牌标志才到 —— 用户启动后看不到提醒,只会发现设置「没生效」 | 误导 | 新对话页挂同一个提示条(同组件、同文案、同「打开配置」动作) | 本稿 T3 · 帧 `#home` |
| H2 | `alpha-new-session.tsx:122-124`,`i18n/zh.ts:1035` vs `:27` | 文字 | 页面标题「新会话」,侧栏按钮叫「新对话」,同一件事两个词 | 打磨 | 标题改「新对话」 | 本稿 T3 |
| H3 | `alpha-new-session.tsx:128`,`zh.ts:1036-1037` | 文字 · 布局 | 新对话还没准备好的那一下,出现黄色警告条「草稿目录未就绪 / 等待草稿状态加载」 | 打磨 | 换成与输入框同尺寸的中性占位「正在准备新对话…」 | 本稿 T3 |
| H4 | `alpha-ui/alpha-composer.tsx:324,519,525,557`,`zh.ts:1223,1240,1242,1245` | 文字 | 输入框悬停提示:「装配:引用 · 附加 · 模式(与 @ 同一弹窗)」「推理强度 · 模型状态链尚未就绪」「推理强度(逐模型推理参数档)」「引擎默认档」 | 打磨 | 四句换成人话(帧 `#home` 下表) | 本稿 T3 |
| H5 | `AlphaHome.tsx:148`(冷启动不挂输入框) | 可操作性 | 冷启动时首页先不挂输入框,担心用户面对一张没有输入框的问候页 | — | 已核:启动日志首页只存在 54–119 ms,用户看不到 | 不改(实测无问题) |
| H6 | 侧栏品牌标志 `alpha-sidebar.tsx:1139-1146` → `/`;新对话页 `/new-session` | 必要性 | 首页(问候语)与新对话页(「新会话 — 目录名」)几乎一样,都能直接发消息 | — | 合并是信息架构改动,不在本期修复范围 | 不改 · 记入 OPTIONAL |
| H7 | 输入框附件条 | — | 附件展示与读取能力 | — | — | 已归 #1553 |
| H8 | 输入框状态行、模型清单失败提示 | — | 「正在同步…」无出口、清单失败横幅遮挡导航 | — | — | 已归 #1557 |
| H9 | 模型按钮图标 | — | 固定 α、平台模型统一字母 | — | — | 已归 #1558 / #1556 |
| H10 | 权限档颜色 | — | 三档颜色不一致 | — | — | alpha 已修、待发版(#1550) |
| H11 | 侧栏底部更新提示(`img4`「更新 0.1.17 已就绪」) | — | 0.1.22 上提示装旧版 | — | — | alpha 已修、待发版(`0717f7d59`) |

### 对话(会话主视图、时间线、顶栏)

| # | 位置 | 维度 | 现状 | 等级 | 改法 | 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| C1 | `session-timeline/session-timeline.tsx:60-75`(`sync(id).catch(() => {})`;就绪 = 消息页已存在);`session-timeline-view.tsx:284-292`(空态只在就绪后) | 可操作性 | 打开对话,内容到之前时间线一片空白;读取失败被吞掉,就一直空白 —— 没有字、没有按钮,像是对话被清空了 | 挡任务 | 未就绪超过 0.3 秒显示「正在读取对话…」;读取被拒,**或到读取期限仍未落定**(今天读取会一直挂着,见 Q2),显示「对话读取失败」+「重试」;重试必须发出新请求,不拿回挂着的旧请求 | 本稿 T1 · 帧 `#conv-loading` |
| C2 | `session-workspace/session-workspace-core.ts:46`(标题 = 原始标题,缺席时 = 会话编号);`session-workspace-shell.tsx:216`;侧栏另有映射 `alpha-sidebar.tsx:130-133` | 文字 | 没生成标题的对话(本机库 5/27,正是首轮失败的那些),顶栏写「New session - 2026-09-21T06:29:08.485Z」,侧栏写「新对话」;会话记录未到时顶栏写会话编号 | 误导 | 侧栏的标题显示规则搬到共享模块,顶栏、空对话提示、搜索同用;编号回退改为「对话」 | 本稿 T2 · 帧 `#conv-header` |
| C3 | `session-timeline.tsx:211`(空态标题 = 原始标题) | 文字 | 空对话提示的大标题同样可能是英文时间戳 | 打磨 | 同 C2 | 本稿 T2 |
| C4 | `session-workspace-core.ts:47`(非 idle 一律 running);`session-workspace-shell.tsx:217-226`;`zh.ts:1359-1360`;时间线等待信号 `alpha-session-workspace.tsx:65,129` | 文字 · 必要性 | 助手停下等你批准 / 等你回答 / 自动重试时,顶栏仍写「正在生成…」,而时间线写「等待你的决定」;没在跑时常驻一枚「空闲」 | 误导 | 顶栏状态读同一个等待信号:等你批准 / 等你回答 / 正在重试 / 正在生成;空闲不显示 | 本稿 T1 · 帧 `#conv-header` |
| C5 | `session-workspace-shell.tsx:209` | 文字 | 拿不到项目名时项目头像显示旧品牌符号「α」 | 打磨 | 显示空白圆角块 | 本稿 T1 |
| C6 | `session-timeline.tsx:122-125`(模式名首字母大写);`session-timeline-view.tsx:432-443` | 文字 | 用户消息脚注「发往 Build」(本机库 65/70 条)、「发往 Alpha-ask」「发往 Alpha-readonly」 | 打磨 | 第一方模式映射成输入框里的档名与色点(全部批准 / 请求审批 / 只读 / 计划 / 自动化任务);用户自建助手照写原名 | 本稿 T1 · 帧 `#user-meta` |
| C7 | `session-timeline/timeline-model.ts:882-897`(正文 = 服务原话);`cards/tool-cards.tsx:782-808`;已批帧 `current/conversation-timeline/design.html:169` 用的是人话 | 文字 · 可操作性 | 回复失败卡贴原话:「预授权拒绝: member-only model 需 active 会员」+「APIError」。不知道原因,也不知道能换模型 | 挡任务 | 只按结构化字段(错误名、状态码)认五类:标题说原因、按钮给出路,如 402 =「余额或会员不足」+「充值」「换模型」(五类全表见帧 `#turn-error`);原话进「开发者详情」;认不出的原样不动 | 本稿 T1 · 帧 `#turn-error` |
| C8 | 同 C7 | 文字 | 本机库 4/5 的回合错误是「Cannot connect to API: Request was cancelled.」(无状态码),英文工程话 | 误导 | 这是底层请求被终止后由 SDK 包成的传输失败(见 Q1),属于未归因的传输失败。T1 不认这条字符串、不为它写专门文案;通用失败卡里出现时,措辞最多是「请求没有完成,可以再发送一次」,不承诺「重新发送即可」 | 已归 #1572 |
| C9 | `session-timeline-view.tsx:233-238`(只在贴底时跟随);无「自己发出」的钩子 | 可操作性 | 往上翻着对照历史时发出新消息,输入框清空,视图不动,看不到刚发的那条和助手在动 | 误导 | 新出现的行是自己发的用户消息时回到最新;助手生成时照旧不打扰 | 本稿 T1 · 帧 `#send-follow` |
| C10 | `session-timeline-view.tsx:187-188`(`.catch(() => {})`) | 可操作性 | 往上翻加载更早消息失败,按钮静默复原,不说失败了 | 打磨 | 失败时那一行写「更早的消息加载失败 · 重试」 | 本稿 T1 |
| C11 | `timeline-model.ts:571-577`(摘要用工具技术名);`img12` | 文字 | 工作过程摘要「alpha_cloud_access 1 次 · cloud_dispatch 1 次 · cloud_await 1 次」 | 误导 | 云工具标题要先过来源证明,改名后标题表跟新名 | 已归 #1576(来源)+ #1568(名字) |
| C12 | `cards/tool-card-model.ts:281-284,1319-1321`(插件来源 = origin);`img11` | 文字 | 第一方扩展插件那一步显示安装路径「/Applications/Code Puppy.app/Contents/Resources/alpha-ext/plugin.js」和技术名 | 误导 | — | 已归 #1576 |
| C13 | `zh.ts:1533`;`img11` | 文字 | 自家云工具那一步写「这个工具来自第三方(cloud),我们不显示它收到和返回的内容」 | 误导 | — | 已归 #1576 |
| C14 | 生图过程步骤与结果 | — | 只有技术名工具卡,图要去右栏找 | — | 过程留在工作过程折叠里,主视图只留回答和卡片(已批裁决) | 已归 #1552 |
| C15 | 用户消息里的附件 | — | — | — | — | 已归 #1553 |
| C16 | `zh.ts:1482`(审批超时正文「请在权限规则中配置允许」) | — | — | — | — | 已归 #1575 |
| C17 | 用户气泡蓝色 | — | — | — | — | alpha 已修、待发版(#1550) |
| C18 | 消息上下条导航(台账「待补」) | 可操作性 | 长对话里只能滚动或点「回到最新」 | — | 新功能,不在修复范围 | 不改 · 记入 OPTIONAL |
| C19 | 联网失败的回合错误 | — | — | — | — | 已归 #1572 |

### 搜索(⌘K 会话搜索)

| # | 位置 | 维度 | 现状 | 等级 | 改法 | 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| S1 | `alpha-ui/alpha-session-search.tsx:64,69`(按原始标题比对、显示);侧栏 `alpha-sidebar.tsx:130-133` 与内联过滤 `:507-520` 用显示标题 | 文字 | 侧栏写「新对话」的 5 条在这里是英文时间戳;搜「新对话」什么都搜不到,搜「new」反而能搜到 | 误导 | 比对与显示都用 C2 的共享显示标题 | 本稿 T2 · 帧 `#search` |
| S2 | `alpha-session-search.tsx:123-133`(输入框无按键处理) | 可操作性 | 输入后按回车没反应,方向键没反应,只能用鼠标或逐个 Tab | 误导 | 第一条默认高亮;↑↓ 移动、回车打开,焦点留在输入框;底部一行按键提示 | 本稿 T2 |
| S3 | `alpha-session-search.tsx:152-153`(行 = 标题 + 项目) | 布局 | 同名对话分不清(本机库 6 个「Greeting」) | 打磨 | 行尾加最近更新时间(今天 / 昨天 / 日期,沿用产物面板写法) | 本稿 T2 |
| S4 | `alpha-session-search.tsx:59-60,134-140` | 文字 | 服务没就绪或对话列表还没读到时也显示「没有标题匹配的会话」,像是对话丢了 | 误导 | 这两种情况显示「对话列表读取中…」,读到后结果自动出现 | 本稿 T2 |
| S5 | `zh.ts:1006-1009` | 文字 | 不说明只搜标题;「会话」与侧栏的「对话」两个词 | 打磨 | 「搜索对话」「按标题搜索…」;还没输入「输入标题关键词」;无结果「没有匹配的对话」 | 本稿 T2 |
| S6 | 侧栏「搜索」按钮 `alpha-sidebar.tsx:1160-1168` 与内联过滤框 `:1201-1221` | 必要性 | 两个搜索入口规则不同(内联框还匹配项目名、用显示标题) | 打磨 | 本稿统一标题规则;两个入口都保留 | 本稿 T2;去留记入 OPTIONAL |

### 产物(会话右栏)

| # | 位置 | 维度 | 现状 | 等级 | 改法 | 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| A1 | `session-rail/artifacts/session-rail-artifacts.tsx`(项目级数据) | — | 切到别的对话还看到上一个对话的图 | — | 默认本次对话 + 项目全部切换 | 已归 #1552(已批稿 results-rail) |
| A2 | `artifacts-panel-view.tsx` 运行条与卡片 | — | 任务编号、校验值先映入眼帘 | — | 结果优先、技术详情折叠 | 已归 #1552 |
| A3 | `zh.ts:1372-1373` | — | 未完成的那一次显示「这次没有产生文件」 | — | 显示交付状态 | 已归 #1552 |
| A4 | 单件下载 | — | 下载失败只写「下载失败」、恢复路径不清 | — | 原因 + 重新下载 | 已归 #1552 |
| A5 | `artifacts-panel-view.tsx:532`,`zh.ts:911` | 文字 | 「完整性校验不符(digest/尺寸不一致)—— 内容按原样显示,请谨慎对待。」红色 | 打磨 | 「文件与云端记录不一致」,改警示色 | 本稿 T4 · 帧 `#artifacts-copy` |
| A6 | `artifacts-panel-view.tsx:390,469`,`zh.ts:892` | 文字 | 「平台产物列表不可用(离线或未登录)—— 仅显示本地产物。」 | 打磨 | 「云端不可用 · 仅显示本机文件」 | 本稿 T4 |
| A7 | `artifacts-panel-view.tsx:561`,`zh.ts:912-913` | 文字 | 「文件已在盘上消失。」「尚未落盘 —— 下载后可预览。」 | 打磨 | 「文件已不在本机」「尚未下载」 | 本稿 T4 |
| A8 | `artifact-workbench/renderers/renderer-views.tsx:424,454,500`,`zh.ts:952-954` | 文字 | Office 预览上方的「结构安全」像是安全担保,「已拒绝」像是有人拒了你 | — | 活稿 `current/artifact-workbench/` 词汇表已定:「结构安全」只表示能安全打开,「已拒绝」后面附原因分类句,不是工程话 | 不改(r2 复核:改动不需要) |
| A9 | `artifacts-panel-view.tsx:581`,`zh.ts:914` | 文字 | 「预览已崩溃(已隔离),Source 与元数据仍可用」 | 打磨 | 「预览失败」+「查看源文」;报错原文进技术详情 | 本稿 T4 |
| A10 | `artifacts-panel-view.tsx:541`,`zh.ts:1374` | 文字 | 「打开前复核失败:sha256 mismatch」原话直贴在主句里 | 打磨 | 「文件校验未通过」+「重试」;原话进技术详情 | 本稿 T4 |
| A11 | `renderer-views.tsx:676-681`(Office 到站占位将来时口径) | — | — | — | 已有设计中的台账行(`current/artifact-workbench/components.md`) | 不重复 |

### 核过没问题的

冷启动首页的空窗(H5);⌘K 与侧栏「搜索」都能打开搜索面板、Esc 能关;「回到最新」按钮在离开底部时出现并可用;
空回合行、中断续写、上下文压缩分隔都有字有出路;产物右栏的预览入口只经会话右栏到达(全页工作台已下线,未复活)。

## 修复票表草稿

四页各一张。每张只覆盖父 AC3 中「指定页面的文字与布局能支持任务完成」这一部分,不新增验收标准;
「将来拿什么证明」只写名字。

| 标题 | 覆盖 | 边界(模块 / 关键文件) | out-of-scope | 尺寸 | 难度 | 依赖 | 将来拿什么证明 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **T1** `[REQ-236][CODE] 对话页读取与回复失败时说清原因并给出路,顶栏状态和消息脚注改写成用户的话` | AC3 · T18 | `renderer/alpha-ui/session-timeline/session-timeline.tsx`(读取被拒信号、模式显示名)、`session-timeline-view.tsx`(读取行 / 读取失败行、自己发出时回到最新、更早消息失败提示);**读取期限**优先放在 alpha 自有层(`session-timeline.tsx` 包住 `sync` 的等待),到期判失败,重新读取发出新请求、不复用 `packages/app/src/context/server-session.ts:135` `runInflight` 里挂着的旧 Promise —— 若必须改 `packages/app` 的上游文件,按 north-star 例外规则登记(ADR-029 / ADR-041),在票里逐个列出;`timeline-model.ts:882-897` 与 `cards/tool-cards.tsx:782-808`(五类已知原因的标题与按钮;按钮复用既有入口:充值链接 `sidebar/alpha-sidebar.tsx:284`、登录、`continueTurn`、侧栏新对话、输入框模型选择器)、`session-workspace/session-workspace-shell.tsx:205-226` 与 `alpha-session-workspace.tsx`(顶栏状态读等待信号、去「空闲」与「α」)、`i18n/{zh,en,zht}.ts` | 工具名、来源标签、开发者详情(#1568 / #1576);生图卡(#1552);附件(#1553);联网分层文案与「Cannot connect to API: Request was cancelled.」等未归因的传输失败(#1572);回合错误卡加按钮;消息上下条导航 | M | 常规 —— 状态都是已有事实的投影;难点是错误归类只认错误名与状态码,并与 #1572 在同一函数里共存 | 等 **#1572** 先合(同改 `timeline-model.ts:882-899`、`tool-cards.tsx:788-800`);等 **#1568** 先合(模式名改名,映射表用新名);等 **T2** 先合(同改顶栏);与 #1552 / #1553 同改 `session-timeline-view.tsx`、`timeline-model.ts`,后合者 rebase | `session-timeline.test.ts`(读取被拒 → 失败行与重新读取;未就绪超时 → 读取行;**读取永不落定 ⇒ 到期限出现失败行;重新读取发出新请求**);`timeline-model.test.ts`(402 / 401 / 403 / 登录凭据错误 / 429 / 对话超长 / 回答截断 → 固定文案,其余原样);视图滚动用例(不在底部时新增自己的用户行 → 贴底);顶栏组件用例(等你批准 / 等你回答 / 正在重试 / 空闲不渲染);脚注用例(第一方模式 → 档名,未知名原样);对照本稿 `#conv-header` `#conv-loading` `#turn-error` `#user-meta` `#send-follow`;T23「对话页」格 |
| **T2** `[REQ-236][CODE] 会话搜索按侧栏所见标题匹配、能用方向键和回车打开,对话顶栏不再显示时间戳或编号` | AC3 · T18 | `renderer/alpha-ui/alpha-session-search.tsx`、`session-search.css`;新共享模块承接 `sidebar/alpha-sidebar.tsx:130-133` 的显示标题规则(侧栏改为引用);`session-workspace/session-workspace-core.ts:46`、`session-workspace-shell.tsx:209-216`、`session-timeline/session-timeline.tsx:211`;`i18n` | 文件搜索、命令执行、筛选器、对话内容全文搜索、跨服务器、侧栏内联过滤框去留、匹配高亮 | M | 轻 —— 纯渲染端,数据已在侧栏同一份 store;键盘逻辑在单组件内 | 无在途票碰 `alpha-session-search.tsx`;`alpha-sidebar.tsx` 会被 #1570 机械改名 —— 本票应在 #1570 之前合 | `alpha-session-search.test.ts`(默认标题显示「新对话」且能被「新对话」搜到;↓ + 回车打开第二条;无结果回车不导航;服务未就绪或项目未加载 → 读取中文案);`session-workspace-core` 用例(标题回退不含会话编号);侧栏既有用例不变;对照本稿 `#search` `#conv-header`;T23「搜索」格 |
| **T3** `[REQ-236][CODE] 新对话页显示全局配置失效提示,首页与输入框去掉工程用语` | AC3 · T18 | `renderer/alpha-ui/alpha-new-session.tsx:113-128`、`AlphaHome.tsx:128-135`(提示条共用)、`alpha-composer.tsx:324,519,525,557` 的文案键、`i18n` | 输入框附件、状态行、模型选择器(#1553 / #1557 / #1558);首页与新对话页合并 | S | 轻 —— 挂载既有组件 + 换文案 | `alpha-composer.tsx` 同被 #1553 / #1557 / #1558 改,本票只动四个文案键,在它们之后 rebase;i18n 冲突为机械 | `new-session-workspace.component.test.ts`(配置失效 → 提示条与「打开配置」;目录未就绪 → 中性占位、无警告条);对照本稿 `#home`;T23「首页」格 |
| **T4** `[REQ-236][CODE] 产物右栏的警告与出错文字改成用户能懂的话` | AC3 · T18 | `i18n` 的 `alpha.wb.mismatchBanner` / `cloudListFailed` / `fileMissing` / `notDownloaded` / `previewCrashed` 与 `alpha.session.artifactsVerifyFailed`;`artifacts-panel-view.tsx:532,541,581`(原话移入技术详情、预览失败加「查看源文」、不一致改警示色) | 右栏结构、范围切换、技术详情折叠、下载恢复(#1552) | S | 轻 —— 文案与一处颜色 | 等 **#1552** 先合(同文件重排,原话要进它的技术详情);也可由编排器作为建议并入 #1552 | 产物面板既有渲染用例改期望;对照本稿 `#artifacts-copy`;T23「产物」格 |

## 待 Codex 征询

三问均已答复(2026-10-30),编排器裁决已并入上文;坐标经本 lane 逐条复核,行号未对上的照实标出。

- **Q1 已答**:「Cannot connect to API: Request was cancelled.」是底层请求被终止后由 SDK 包成的 `APIError`:
  undici `lib/web/fetch/response.js` 的非 AbortError 分支产出「Request was cancelled.」(装着的 6.x 在 `:450`、7.x 在 `:488`/`:490`;
  Codex 引的 `:442` 与装着的版本行号未对上)→ `@ai-sdk/provider-utils` `src/handle-fetch-error.ts:51` 加「Cannot connect to API: 」前缀、不带状态码
  → `packages/opencode/src/session/message-v2.ts:692` 归为 `APIError`。正常的用户中止走 `processor.ts:677`(标记中止)→ `message-v2.ts:625,656`
  的 `AbortedError`,不是这一条。令牌续期重启确实会强关在途连接(`packages/ui-mac/src/main/index.ts:228` 以 `token-rotation` 停 sidecar,
  `sidecar-stop.ts:38` 带 `closeActiveConnections: true`)。**裁决**:归 #1572(未归因的传输失败);T1 不认这条字符串(见 C8)。
- **Q2 已答**:对话读取会一直挂着。`packages/core/src/util/retry.ts:33` 直接 `await fn()`、无期限;`server-session.ts:841` 的 `Promise.all` 无期限;
  消息读取 `server-session.ts:537` 不传取消信号;只有请求落定才会 reject。**裁决**:T1 加读取期限,超时即失败行 + 重新读取,
  重新读取发新请求(见 C1 与 T1 边界、证据)。
- **Q3 已答**:第一方扩展插件的来源显示归 #1576 / #1568,由编排器把建议写进那两张票;本稿只标归属(见 C12)。

## 待 owner 裁决

无。下列取舍都有可撤的默认值,本稿已自定:

- 四页里用户看得见的「会话」统一成「对话」(侧栏按钮与已批的结果右栏稿都用「对话」)。撤法:把相关 i18n 键改回原文。
- 对话顶栏空闲时不显示状态。撤法:恢复渲染「空闲」那一个分支。
- 侧栏的「搜索」按钮与内联过滤框都保留,只统一标题规则。要合并见 OPTIONAL。

## 需要 owner 截的图

都不阻塞本稿,用于 T23 实机对照:

1. 侧栏里 9 月 21 日那几条「新对话」之一,打开后截顶栏(验证 C2:应看到英文时间戳标题)。
2. 侧栏里 10 月 11 日那条「Greeting」,截回复失败的那张卡(验证 C7:应看到「预授权拒绝: member-only model 需 active 会员」)。
3. ⌘K 输入字母 e,截结果列表(验证 S1 / S3:时间戳标题与多条同名)。

## 仍是推断、没核过的断言

- 读取对话卡住或失败在实际使用中多常见:代码路径已核实(读取无期限、可一直挂着,坐标见 Q2),但没在日志里取到失败样本。
- ~~`sync` 重试用尽后会 reject~~ → **已核实,结论相反**:请求不落定就永远不 reject(`packages/core/src/util/retry.ts:33`、`packages/app/src/context/server-session.ts:537,841`)。
- 焦点在结果链接上按回车会触发打开:这是浏览器标准行为,未在应用里实测。
- 「Request was cancelled」:**机制已核实**(undici 非 AbortError 分支 → `handle-fetch-error.ts:51` → `message-v2.ts:692`;续期重启强关连接 `ui-mac/src/main/index.ts:228`、`sidecar-stop.ts:38`);**与本机库那 4 条的因果仍是推断**。
- 「发往 Build」等是由 `session-timeline.tsx:122-125` 推出的显示结果,未截图;本机库的模式计数是实测。
- 「配置写坏后用户只会发现设置没生效」是按 `ext-config.ts:1573-1597` 的提示文案(「引擎会忽略整份配置」)推出的后果,未实测。

## OPTIONAL(不进票表)

- 首页 `/` 与新对话页合成一张(H6)。
- 侧栏内联过滤框与 ⌘K 搜索合成一个入口(S6)。
- 长对话的上一条 / 下一条导航(C18,活稿台账已记「待补」)。
- 搜索结果高亮命中的字;空查询时列出最近几条对话。
