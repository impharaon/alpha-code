---
id: ADR-047
title: Code Puppy 引擎整体切到 OpenCode 2 —— 单一代次;树按上游重建、历史照常合并;主权层改挂 OpenCode 2 插件钩子;取代 ADR-036
summary: "换代提案本身不授权切换，按已批准的换代规格执行。"
kind: adr
status: proposed
date: 2026-11-08
related: [ADR-005, ADR-015, ADR-029, ADR-033, ADR-034, ADR-037, ADR-041, ADR-043, ADR-044, ADR-046]
issue: https://github.com/impharaon/alpha-code/issues/1662
active_clauses: {}
retired_clauses: {"frontend-adapter":"ADR-056","shared-root":"ADR-053"}
review_note: "换代提案本身不授权切换，按已批准的换代规格执行。"
---

> **效力见 [决策表](DECISIONS.md)** · proposed。下文仅供追溯，不作为当前开发约束。 接替依据为 ADR-056、ADR-053。

> **2026-12-04 局部取代说明**：[ADR-056](ADR-056-frontend-sovereignty-and-module-graph.md) 局部替代本文中「权威划分」第 1 层界面段与「决策 1」冻结前端/pin/`engine-adapter` 唯一通路及禁止原生 `@opencode/client` 的条款；本文件其余引擎换代条款、能力清点表与既有 `status: proposed` 基线保持不变。


> 历史草案正文（状态与现行条款以顶部 2026-12-04 对齐说明为准）。依据与全部实测见方案基线
> [`docs/design/2026-11-08-1662-opencode2-generation-switch-baseline.md`](../design/2026-11-08-1662-opencode2-generation-switch-baseline.md)
> 与能力清点表
> [`docs/design/2026-11-08-1662-opencode2-capability-inventory.md`](../design/2026-11-08-1662-opencode2-capability-inventory.md)。
> 本 ADR 是 [[ADR-037]] 决策 2 第 3 条要求的「独立决策」;形状(独立票、独立 PR、能力清点、端到端判据、禁止半代次)仍归 ADR-037。

## 背景

上游 2026-10-09 在 `055d95bb` 切出 1.x 维护线,`dev` 从此是 OpenCode 2;`origin/alpha` 正停在这个公共点(1.18.35)。
OpenCode 2 删除了 Code Puppy 今天运行的整个 v1 引擎包(`packages/opencode`),HTTP 接口全部换成 `/api/*`,插件 API 换成按 domain
提供钩子与变换的一套。每日同步自 2026-10-11 起连续失败(`#1408`),根因即此。owner 2026-11-08:「我希望可以升级到 opencode 2 最新版本。」

[[ADR-036]] 把会话发送留在 v1,并给「迁到 v2」定了三条准入判据。在 OpenCode 2(`33f94fce96`)上三条都成立:
① MCP 运行时在 `packages/core/src/mcp/`(依赖 `@modelcontextprotocol/*` 2.3.1);② 钩子挂载点有 `tool.hook["execute.before"/"execute.after"]`
与 `session.hook.context`(含 `system`);③ 配置的 content 通道支持 `{file:}` 替换。且 2.x 里已没有 v1 可留,ADR-036 的前提不复存在。

## 权威划分

换代改的是引擎,不改谁说了算。三层,每一项只有一个权威(仓内约束 K2):

### 第 1 层 —— Code Puppy 权威:换代后仍是 Code Puppy 的,只允许换接法,不允许交回上游

**界面。** 全部用户可见界面只用 Code Puppy 的:`frontend/` 的 pin(`e11dbd02`)+ SOT 补丁(落点 `packages/codepuppy-{app,ui}`,决策 1)、
`packages/codepuppy-session-ui`、`packages/ui-mac/src/renderer/**`。OpenCode 2 的前端与桌面界面(上游 `packages/{app,ui,session-ui,desktop,gui-plugins}`)
留在树里、逐字等于上游,Code Puppy 不 import、不打包。品牌与文案同属此项。

**产品决定,与 Code Puppy 已从上游拿回的权威。** 下表按「它握住的决定」归组;每组列出今天握住它的接管路径(`scripts/north-star-guard.sh --print-takeover`
的 49 条,逐条见[清点表 §9](../design/2026-11-08-1662-opencode2-capability-inventory.md))、ADR 与 ext / 主进程里的落点。
接管路径归到哪一组是按路径名与清点表各行读出来的,逐条核对由各 lane 的权威保持表给证据(本表最后一列)。

| 权威(Code Puppy 决定什么) | 今天握住它的地方 | 2.x 上换成什么接法(只换接法) | 证据落点 |
| --- | --- | --- | --- |
| 工具能不能执行、要不要审批(执行闸,未知身份默认拒) | ADR-033、ADR-038;接管 `packages/opencode/src/{permission/index,session/tools,tool/registry}.ts`、`packages/core/src/tool/{application-tools,registry}.ts`、`packages/core/src/{permission.ts,permission/}`、`packages/protocol/src/groups/permission.ts`、`packages/server/src/handlers/permission.ts`、`packages/schema/src/{permission,agent}.ts` 与对应测试;清点表 K2、K3、K8 | `tool.hook["execute.before"]` 唯一咽喉(决策 4) | 本 ADR「精确接管面」(L4) |
| 模型看得到哪些工具(目录闸,含 Code Mode 目录) | 接管 `packages/opencode/src/tool/code-mode.ts`、`tool/registry.ts`;清点表 K1、K7 | `session.hook.context` 工具表 + `tool.transform` + Code Mode snapshot(决策 4) | 「精确接管面」(L4) |
| 运行权限档位与档位载体名单(约束 K1) | `packages/ui-mac/src/main/codepuppy-builtin-policy.ts`、`codepuppy-config-injection.ts`;工具策略族(清点表 K4) | 注入配置的 `permissions` + ext 读 `tool-policy-default`(接口 I9) | 「精确接管面」(L4);L5 注入测试 |
| 工具身份与显示快照(谁的工具、显示成什么) | ADR-041;接管 `packages/opencode/src/session/tool-display.ts`(alpha 文件)、`packages/schema/src/v1/session.ts`;清点表 K5、K6 | `state.metadata.codepuppyDisplay`(I7b);UI 同时认新旧工具名 | 「精确接管面」(L4);L6 时间线测试 |
| 审批记录与准入(两条 alpha 迁移、`permission_decision`/`permission_request`) | 接管 `packages/core/src/database/{migration.gen,schema.gen}.ts`、`packages/core/schema.json`、`database-migration.test.ts`;清点表 D2、D3 | DB 安全带把两条退役 id 单列(决策 5) | L2 已落(R18、R19、N2) |
| 注入给模型的内容(系统提示品牌改写 ADR-015、上下文注入登记簿、委派判定) | 接管 `packages/opencode/src/session/{llm,llm/request,processor,prompt}.ts`;ext `plugin.ts:116-299`(P2–P5);`packages/ext/src/context-injection-inventory.snapshot.txt` | `session.hook.{prompt,context,"model.request"}`(L1r 切法) | L3 的权威保持表 |
| 模型请求走哪条腿、带哪张凭证(平台网关 / BYOK、输出封顶、平台凭证头) | ext `platform-credential-header.ts`、`platform-output-cap.ts`、`byok-output-cap.ts`(P5、P6);主进程模型投影(清点表 C5–C8) | `session.hook["model.request"]`(输出封顶)、`session.hook["http.request"]`(平台凭证头:路由层的 apiKey 鉴权在 model.request 之后,只有 http.request 拿到即将发出的请求,`#1662` parity B4)+ 注入 `providers` | L3、L5 的权威保持表 |
| 账户、计费、额度、云能力准入(云 MCP、云 websearch、云 Office) | ADR-035;接管 `packages/opencode/src/tool/{websearch,mcp-websearch}.ts`、`packages/core/src/tool/websearch.ts`;ext `cloud-websearch-kill.ts`;清点表 M3、L5r | ext 的 `websearch.transform` / `execute.before`(L5r 切法);注入的 MCP 定义 | L3 的权威保持表 |
| MCP 目录、第一方连接器、Office 命令模板 | 接管 `packages/opencode/src/mcp/index.ts`(ADR-041);alpha 文件 `codepuppy-first-party-mcp.ts` 等;清点表 M1、M2、M6 | `mcp.transform` + 注入定义 | 「精确接管面」(L4);L5 |
| 定制中心与扩展目录、第三方插件同意后才装载、外部技能默认拒 | 接管 `packages/opencode/src/plugin/index.ts`;ext 扇出 `plugin-fanout.ts`、`hub-tools.ts`(P8、P10);清点表 C9、C10 | 注入 `plugins` 的移除指令(决策 4)+ ext 扇出 + `permission.hook.evaluate`(I10) | L3、L5 的权威保持表 |
| 工具策略 API(`/api/permission/tool-policy/*`) | 接管 `packages/opencode/src/server/routes/instance/httpapi/public.ts`;生成类型 `packages/{client/src/generated*,sdk/js/src/**/gen}` 6 条 | 插件 RPC `TOOL_POLICY_RPC`(I5) | 「精确接管面」(L4) |
| OAuth 回环页品牌 | ADR-042;接管 `packages/core/src/oauth/page.ts` 与测试 | 仍在原文件(15 条「还在」之一),L4 重判 | 「精确接管面」(L4) |
| 数据目录与凭证归属(不导入非 Code Puppy 凭证、库前进前备份) | 主进程 `db-safety.ts`、`data-clear-boot.ts`;S2、S7 | 首启前处置 `auth.json`(决策 4)、DB 安全带(决策 5) | L2、L5 |
| 进程围栏、出网围栏、引擎宿主与渠道 | 主进程 `sidecar.ts`、REQ-159 围栏;清点表 H1–H9 | 嵌入式宿主(决策 3) | L5 |
| 哪些上游文件算 alpha 自有、接管怎么登记 | ADR-043、ADR-044;`scripts/north-star-guard.sh` | 守卫以上游父为基准(决策 2) | L2 已落 |

接管路径里 `packages/schema/test/contract-hygiene.test.ts`、`packages/core/test/{oauth-page,permission}.test.ts` 随所守的源文件归组。
**L3、L5 的权威保持表落在哪里,由编排器在其派发书里指定**;本表的「证据落点」一列在那之前只写 lane。

### 第 2 层 —— OpenCode 权威:Code Puppy 消费它的决定,不手写替身

引擎内部:会话运行与执行认领、模型请求组装之外的协议细节(`@opencode/ai`)、工具执行机制、MCP 运行时、存储与迁移执行器、
v1 旧对话转换、插件接口与钩子顺序、事件溯源模型。Code Puppy 经插件钩子、注入配置与 `/api/*` 消费这些决定(裁决书 ARCH-NOTE 3);
界面需要的 v1 形状由 Code Puppy 的引擎适配器从 2.x 的结果投影出来(决策 1),投影不重新判定任何事。

### 第 3 层 —— OpenCode 2 新增能力:默认由 OpenCode 持有,Code Puppy 不建接缝、直接享用

**本次换代不接线**([[ADR-037]] 决策 2:换代 PR 不夹带功能);换代后逐项另立票,由 owner 选。只在新能力碰到第 1 层权威的交界处做最小的事,
而且不是拿权威。标注:**无需动** / **需显示**(要给用户看,由 Code Puppy 界面显示)/ **需登记**(新工具要进 ADR-041 身份账本,否则被执行闸默认拒)/
**需经平台**(花钱或用凭证,必须经 Code Puppy 平台网关与账户)/ **实验开关**(正式渠道默认关,Code Puppy 注入固定为关只为防用户配置绕过;开哪项是 owner 的产品决定)。
坐标读自 `/Users/tide/app/wt/opencode2-ref` 上的 `33f94fce96`(下写 `v2:`)。

| 能力 | 引擎里是什么 | 本次处置 | 标注 | 将来经 Code Puppy 接线的面 |
| --- | --- | --- | --- | --- |
| 图像生成 API 与 `image-generate` 工具 | `v2:packages/protocol/src/groups/generate.ts:59`(`/api/experimental/generate/image`);工具 `v2:packages/core/src/tool/plugin/image-generate.ts:76`,有 image 型模型可用时挂上(`:95`) | 接受进引擎;注入的模型目录不含 image 型模型时工具不出现,出现了也因身份未登记被执行闸拒 | 需经平台、需登记、需显示 | 平台网关计费 → 主进程模型投影(C7)放出 image 型模型 → 账本登记 → 时间线显示生成结果 |
| 决策生成与文本生成 API | `generate.ts:73`(`/api/experimental/generate/decisions`);插件 `v2:packages/plugin/src/effect/plugin.ts:39`(`experimental.generate`) | 接受;Code Puppy 不调用 | 需经平台 | 平台网关 + ext 经插件 API 调用 |
| 会话键控指令(`ctx.session.instructions.entry.*`) | `v2:packages/plugin/src/effect/session.ts:29,219`;事件 `v2:packages/schema/src/session-event.ts:267` | 接受;ext 本次不改用 | 无需动 | 将来 ext 可把上下文注入改走它(少打 prompt cache),属第 1 层「注入给模型的内容」换接法 |
| 按 provider / model 的 prompt cache TTL | `v2:packages/ai/src/cache-policy.ts:40,57`;配置位 `v2:packages/schema/src/model.ts:59` | 接受;注入配置不设值,行为同上游默认 | 无需动 | 要设值 → 主进程模型投影(C7)写,影响缓存写入计费时同时经平台定价 |
| Todo 工具 | `v2:packages/core/src/tool/plugin/todo.ts:45,52` | 正式渠道默认关,注入固定为关(OOR-1) | 实验开关(开则需显示) | L6 方案 §8 U1:开 ⇒ 适配器投影 `todo.updated`,任务清单卡照旧 |
| schedules | `v2:packages/core/src/schedule.ts:226`、`tool/plugin/schedule.ts:57`;路由 `v2:packages/protocol/src/groups/schedule.ts:26` | 同上 | 实验开关(开则需登记、需显示) | Code Puppy 自动化面(今天是 Code Puppy 自己的云端自动化,另一回事) |
| media_blob | `v2:packages/core/src/session/blob.ts:266` | 同上 | 实验开关 | 存储格式,无界面;开前过 DB 安全带的备份判据 |
| artifacts | `v2:packages/core/src/artifact.ts:271`;路由 `v2:packages/protocol/src/groups/artifact.ts:56` | 同上 | 实验开关(开则需登记、需显示) | 会话右栏产物面板 |
| background_compaction | `v2:packages/core/src/config/plugin/compaction.ts:18` | 同上 | 实验开关(开则花 token,经平台计费) | 无界面 |
| 桌面(GUI)插件 | `v2:packages/protocol/src/groups/plugin.ts:24`(`/api/plugin/gui`);入口 `v2:packages/core/src/plugin/module.ts:122,136`;上游承载界面在 `packages/gui-plugins` | 不涉及:Code Puppy 界面不加载 GUI 插件包 | 无需动 | 要用 → Code Puppy 界面自建承载(第 1 层「界面」),插件经 ext 同意后装载 |
| 持久输入队列(session inbox) | `v2:packages/protocol/src/groups/session.ts:540`;事件 `session.inbox.*` | 接受;界面走 v1 数据路径,不显示排队 | 无需动 | 要显示 → 引擎适配器投影 + 输入框 |
| 新内置工具:`list_mcp_resources` / `read_mcp_resource`、会话改名/移动、`skill`、表单式提问 | `v2:packages/core/src/tool/plugin/mcp-resource.ts:11,19,49`、`opencode.ts:17-25`、`skill.ts`、`question.ts` | 接受;身份未登记的被执行闸拒 | 需登记(提问卡需显示,L6 已接) | ADR-041 账本逐个登记(L4) |
| 语音 | `v2:packages/protocol/src/groups/voice.ts:68` | 接受;不调用 | 需经平台 | 平台网关 + 界面 |
| OpenCode Console 用量上限 / 工作区配置层 | `v2:packages/protocol/src/groups/usage.ts:10`;`v2:packages/core/src/config/integration.ts:41` | 不涉及:不连 Console(首启处置 `auth.json`,决策 4) | 无需动 | 无(Code Puppy 计费以平台网关为准) |
| 持久 PTY、会话导出/导入/统计、fs 监视与写入、任务列表、会话环境 | `persistent-pty.ts:55`、`session.ts:146,188,206,796`、`fs.ts:83`、`job.ts:32`(均在 `v2:packages/protocol/src/groups/`) | 接受;界面不调用 | 无需动 | 按需另立票 |
| 配对(`/api/pair`) | `v2:packages/protocol/src/groups/server.ts:56` | 接受;界面不调用 | 无需动(L5 核它不绕过口令) | 无 |
| 插件 RPC | `v2:packages/protocol/src/groups/rpc.ts:14` | 已用作工具策略 API 的接法(I5) | 无需动 | — |
| 引擎记录的会话成本 | `session.usage.recorded`(`v2:packages/schema/src/session-event.ts`) | 接受;只作参考 | 无需动 | 计费以平台网关为准 |

## 决策 1 —— 全部链路一次切到 OpenCode 2,不留任何 v1 链路;界面不换代

会话发送、事件流、审批、配置、模型目录、MCP、工具执行、持久化,全部到达 OpenCode 2 的接口面;同一条用户流程的所有入口处在同一代次
([[ADR-037]] 决策 5)。为 v2 读侧另写一份配置的桥(`codepuppy-config-injection.ts` 的 `OPENCODE_CONFIG_DIR` 剥 key 段)随之删除。

**界面是 Code Puppy 权威,不随引擎换代**(owner 2026-11-09「界面当前的 alpha 才是唯一权威」「前端界面必须使用的是 codepuppy 的不应该使用opencode」):
换代后用户看到的界面与 0.1.26 一致,唯一例外是拿掉「分享对话」(R6)。前端 pin 留在 `e11dbd02`、SOT 补丁取 `origin/alpha`;
冻结界面的落点从 `packages/{app,ui}` 改到 Code Puppy 自有的 `packages/codepuppy-{app,ui}`(包名仍为 `@opencode-ai/{app,ui}`),
另把 0.1.26 用到的 `session-ui`、v1 SDK、五个 core 工具文件冻结在 `packages/codepuppy-{session-ui,sdk-v1,core-util}` ——
原位放回会让 2.x 工作区装不上(L6 方案 §1.3 实测)。上游 2.x 的 `packages/{app,ui,session-ui}` 逐字等于上游,north-star 守卫的 carve-out ② 撤掉,
每日同步不再还原前端;[[ADR-034]] 的月更前提(跟随上游前端)随之停用,pin + 补丁只作为冻结界面的出处与判据。

界面连 2.x 的唯一通路是 renderer 里 Code Puppy 自有的引擎适配器:冻结界面照旧走它在 0.1.26 里实际跑的 v1 数据路径,适配器按一张路由表把
v1 请求与 v1 事件流翻成 2.x `/api/*`(经 `@opencode/client`),表外请求响亮失败。这不是半代次 —— 引擎只有一代,适配器只是界面数据层的一部分。
做法、依赖清单与退出条件见 [L6 实施方案](../design/2026-11-09-1668-l6-ui-stays-alpha.md)。

- 被否决:前端与引擎同一 SHA(本 ADR 草案原文;上游 2.x 界面不进,owner 裁);renderer 改用 `@opencode/client/solid` 重写数据层(组件跟着改);
  让冻结 app 跑它自带的 v2 支路(0.1.26 从没跑过,组件读另一套 store)。

## 决策 2 —— 集成形状:树按上游重建,历史照常合并

一次受审上游集成,落在一个真合并提交上,第二父是选定的上游 dev SHA(ci.md §4 第 3 条)。合并提交的树按规则构造:上游路径取上游原样
(上游删除的就删除),Code Puppy 自有路径取 alpha;此后在同一整合分支上把主权层改挂到 OpenCode 2 的接缝上。lane 不在 GitHub 上开 PR,
由编排器在本机整合,整合分支只推非分支引用 `refs/backup/1662/engine` 做备份(不触发 workflow);落地是**一个**进 `alpha` 的最终 PR,
`gh pr merge --merge` 合入 —— `alpha` 的 first-parent 上只多一个合并提交,撤回时 `revert -m 1` 有对象(裁决书 R16、N5)。

- 合并目标取最新发布标签在 dev 线上的父提交(今天是 v2.2.6 → `33f94fce96`),不取 dev 头,也不取标签本身。
- 上游祖先不得丢:合并提交在本机整合分支上直接提交;整合分支吸收 `alpha` 只用 merge,禁止 squash / rebase;
  `git merge-base --is-ancestor <上游 SHA> HEAD` 在每次推送与最终合并前为真,且有「squash 重放后必须红」的反向用例。
- 含受审上游合并的分支上,north-star 守卫的 `packages/` 辖区以该合并的上游父为基准判(不再以 `origin/alpha` 为基准);lane 推送不靠 `--no-verify`。
- `packages/` 之外逐文件定归属:上游来源的跟上游 SHA 增删,Code Puppy 的跟 alpha。随合并新出现的上游 workflow 先列清单(名称 + 触发器 + 权限);
  推最终 PR 的 head 分支之前逐个判它在 head 推送与 PR 上会不会以写权限触发,有则先处置;合入后立即逐个 `gh workflow disable` 并读回状态。
- 被否决:逐冲突移植(冲突表不是能力清点,且自动合入会静默混入旧改动);重新 fork(断掉 990 个提交的历史与 merge-base);
  先过 1.19.5(它在 1.x 维护线上,对到达 2.x 零推进)。

## 决策 3 —— 引擎宿主:嵌在 Electron `utilityProcess` 里;不用上游的机器级后台服务

在已装进程围栏的 `utilityProcess` 里 import `@opencode/server/process` 并启动(进程围栏、ext 的 `parentPort` 桥、进程内调用形状不变)。
L1a 实测(合成数据,勘破文档 `docs/architecture/2026-11-09-1662-l1-engine-host-spike.md`,提交 `0bfbdfb205`)在 Electron 42 的 Node 24.15 上
满足「能起并完成回复 / 进程内调用与监听共用一张应用图 / 旧对话转换可在 Node 下运行」三条,宿主据此定为嵌入式(裁决书 R13);
「打包上游 bun 编译的 CLI 作为围栏内私有子进程」只在这三条被推翻时才启用。实现必须同时守住:进程内接法取 `start()` + `Transform`,
**`start()` 不传 `lifecycle`**(裁决书 N1:传了会每次启动自动续跑未释放执行认领的会话 —— 平台计费、「全部批准」档下工具照常执行,今天 v1 没有
这条路 —— 且启动失败变成永久挂起;不传即上游 CLI 默认模式、L1a 实测形态),不取 `ServerFetch.make`;`http.setGlobalProxyFromEnv()` 与 `XDG_*`
都在 import 引擎之前定好,否则模型请求绕开出网代理、全局目录按错的根算;传给引擎的渠道是发布渠道,注入配置对五个实验开关显式写值,
继承给引擎的环境去掉 `OPENCODE_FLAGS`(`local`/`dev` 渠道、用户配置的 `experimental.*` / `all_flags`、环境变量 `OPENCODE_FLAGS` 都会打开它们;
裁决书 R13、R17、OOR-1)。**不得**使用上游的 `serve --service` 机器级共享服务:它与用户自装的
OpenCode 共用服务、库与凭证。

嵌入式下上游 CLI 宿主不在路径上,它做的「环境变量 → 选项」映射由 sidecar 自己做:构造 `ServerOptions`(含 `config.directory`、`database.path`,
服务端据 `config.directory` 自己建全局目录层);其中库路径的推导与 Code Puppy 的 DB 安全带共用一个函数,不再造一份上游宿主的决定(裁决书 N4)。

## 决策 4 —— 主权层的挂载与接管

- 按 [[ADR-029]] 阶梯自下而上找挂载点:先 L0(`@codepuppy/ext` 作为 OpenCode 2 插件、配置注入、`policies`),再 L1,最后 L3。
- 旧接管清单不继承。仍存在的 15 条路径逐条重判;随文件消失的 34 条删除。新清单在本 ADR 的「精确接管面」一节逐条写范围、守卫、回滚与归属,
  由实现 lane(基线 L4)在本 ADR 转 accepted 之前填齐。
- **权限咽喉的唯一形状:** 到达工具执行的唯一通路是 `Tool.execute` 的 `execute.before`(`packages/core/src/tool.ts`);Code Puppy 的执行闸挂在
  那里、对未知工具身份默认拒,且在它之后的任何钩子都不能改写已核准的输入或结论(OpenCode 2 的钩子按注册顺序串行执行并共享同一事件对象)。
  目录闸挂在 `session.hook.context` 的工具表与 `tool.transform` 上,并盖住 Code Mode 的目录(MCP 工具默认进 Code Mode):往 Code Mode 的
  snapshot 规则集注入 deny,或对 Code Puppy 管的 MCP server 注入 `codemode: false`,实现二选一。
- 工具改名(`bash`→`shell`、`task`→`subagent`、`apply_patch`→`patch`):策略与 agent 规则一次换成新名;身份账本([[ADR-041]])与 UI
  同时认新旧两个名字 —— 旧对话转换不改历史里的工具名,只追加一条给模型的提示。未知名字的规则加载时响亮报出。
- 外部生态默认拒绝不变:`.claude` 与 `~/.agents`、项目 `.agents` 两类技能只由内置插件 `opencode.config.compatibility` 装载,**唯一机制**是在注入配置的
  `plugins` 里写移除指令 `-opencode.config.compatibility`(L0;逃生开关置位时不注入;不另设 `config.claude = false`,裁决书 N3);
  第三方插件只经 ext 扇出、在同意之后装载。
- 引擎可用的凭证只来自 Code Puppy 的注入;不导入数据目录里不属于 Code Puppy 的凭证文件 —— 做法是首次以 OpenCode 2 启动前处置
  数据目录里的 `auth.json`(导入迁移不看配置,配置拦不住)。

### 精确接管面

#1662 L4 落定(2026-11-09;编排器裁决 #1666 评论 6737732975)。旧清单 49 条不继承:34 条随文件消失删除;仍存在的 15 条逐条重判。
下表是换代后的全部接管:v1 已接管过的文件,在 2.x 上接管它的对应文件,是同一个权威换个接法。它们承载的决定逐条登记在下方「权威保持表」里,没有一条被静默放弃。

| 路径 | 为什么挂不了钩子 | 守卫 | 回滚 | 归属 |
| --- | --- | --- | --- | --- |
| `packages/core/src/oauth/page.ts`、`packages/core/test/oauth-page.test.ts`(ADR-042) | OAuth 回环成功/失败页由引擎直出,插件 Context 没有改写它的挂点;ADR-007 的 Vite 品牌变换到不了引擎页 | `scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 逐文件两条;`packages/core/test/oauth-page.test.ts` 的两条品牌用例对上游原版页会红 | 用 `33f94fce96` 的两个文件覆盖并从清单删掉两条(改动面只有产品名与字标) | L4(#1666);同步时按 `takeover upgrade review required` 人工移植 |
| `packages/core/src/permission.ts`(ADR-038、I-05、I-13 L1/L2;v1 接管的是 `packages/opencode/src/permission/index.ts`) | 2.x `Permission.assert` 对回复无限期等待;插件只能改判定,改不了等多久;插件侧看门狗回 reject 会级联整个会话(ADR-038 否决过)。2.x 的 `always` 写项目级保存、连带重判全部会话的待审,而「本次会话内允许」要 0.1.26 的会话内放行(只限本会话、只在内存、赢不过已配置的 deny、连带不出会话、不放行 Code Puppy 策略请求);等待与回复语义在内核里,插件改不了(设计 upgrade-fewer-takeovers §4 契约 A)。I-13(SPEC-engine-config-fence BR-02):已存批准与会话行规则每次判定时从引擎库现读、在内核里并入,被围栏的进程能直接改库,插件钩子改不了内核并入什么 | `UPSTREAM_EXCLUDES` 一条;改动只在两个标注块:`codepuppy(ADR-038)` 与 `codepuppy(#1128 §4.4, I-05)`(含行尾 `codepuppy(I-05)`);`packages/ext/src/policy/ask-deadline.test.ts`(去掉有界等待 ⇒ 前两条红,改成级联 ⇒ 第二条红);`session-grant.test.ts`、`session-grant-restart.test.ts`、`register-policy.test.ts` E6「an always reply to a read leaves the pending /review policy ask pending…」(上游原文件 ⇒ 另一会话 / 子会话被放行、重启后仍放行、策略请求被连带放行,各自红)。**已知为红、不接管**(编排器 2026-11-12 裁决甲):断言「always 写项目级保存」的上游测试 —— `packages/core/test/permission.test.ts` 的 `stores and removes saved resources for a project` 与 7 条 `<夹具>: always allow covers repeat execution and narrows prefix scope`、`packages/core/test/tool-shell.test.ts` 的 `declarations reuse approvals while substitutions retain reject/once/always behavior`、`packages/server/test/permission-saved.test.ts` 的 `edits saved permissions through PATCH`;复现 `cd packages/core && bun test test/permission.test.ts test/tool-shell.test.ts`、`cd packages/server && bun test test/permission-saved.test.ts`;`packages/ext/src/policy/session-grant-upstream-reds.test.ts` 要求恰好这 10 条红、其余全绿;I-13 追加两个标注块:`codepuppy(I-13 L1)`(判定不并入项目级已存批准,行尾标注改为 `codepuppy(I-05, I-13 L1)`)与 `codepuppy(I-13 L2)`(会话行只取 deny);判据 `packages/core/test/codepuppy-engine-db-records.test.ts` 的 L1、L2 两条与真引擎 `packages/ui-mac/src/main/engine-db-records.engine.test.ts`(撤掉任一块 ⇒ 对应那条红),以及 `session-grant.test.ts` 改名后的两条(I-13 L2)。**I-13 已知为红、不接管**(同裁决甲的处置,编排器 2026-11-20):先植入已存批准再期望放行的 64 条上游用例(`permission.test.ts` 44 条、`tool-shell.test.ts` 20 条),一并钉在 `session-grant-upstream-reds.test.ts`,名单因此是 10 + 64 条;#366 追加一个标注块 `codepuppy(#366)`:宿主给了引擎我们的插件而它没在该文件夹生效时(加载不了、装不上、登记被整组撤掉,或正在换代;排在它后面的插件换代时档位规则不在,也算),`evaluateInput` 一律回拒绝并写明原因(`tool-policy-*` 各行的判定都由那个插件登记,缺了它引擎只剩助手自己的规则;权威为原生升级规格 AC-01「按原权限执行或拒绝」),判据 `packages/ext/src/plugin-host.test.ts`「权威 · Code Puppy 的登记被整组撤掉…」「权威 · Code Puppy 自己没装上…」「权威 · Code Puppy 的模块在这个文件夹加载不了…」「权威 · 换代途中…」(去掉这一块 ⇒「没装上」「换代途中」两条里不经工具的那一问照样放行,各自红)与 `packages/ext/src/policy/register-policy.test.ts`「while a plugin behind this extension is exchanged…」(只在那个插件自己换代时才拒绝 ⇒ 没定过的连接器不问就运行,红);工具在引擎运行它的那一处也问同一句话、给同样的原因(`packages/core/src/tool.ts` 的标注块 `codepuppy(#366)`:执行前钩子之前与工具运行之前;自己从不问引擎的工具只有那个插件替它问),判据同一文件「权威 · 别的扩展的工具自己从不问…」(去掉 ⇒ 没人问过的工具照样运行,红) | 用 `33f94fce96` 的文件覆盖并删掉清单一条;回到无期限等待与项目级 `always`。**不得只回退本文件而保留新适配器**(那样「本次会话内允许」变成项目级永久批准);I-05 部分整切片一个提交回退;I-13 部分整切片一个提交回退(回到判定并入已存批准与会话行 allow / ask) | L4(#1666);I-05、I-13 |
| `packages/core/src/mcp/{client,connection,index}.ts`(#1563、#1565、#1572、ADR-041;v1 接管的是 `packages/opencode/src/mcp/index.ts`) | MCP 运行时没有插件挂点:启动、重连、并发、连接前的随包声明、失败归因都在 core 内部 | `UPSTREAM_EXCLUDES` 三条;规则本体在 Code Puppy 自有的 `codepuppy-startup.ts`、`codepuppy-first-party-mcp.ts`,三个上游文件只在 `codepuppy(...)` 标注处调用;`packages/core/test/codepuppy-mcp-runtime.test.ts`(去掉重连 / 许可 / 声明 / 重名拒绝 / 具名归因,各自那条转红);I-20:`client.ts` 的 `codepuppy(#1562, I-20)` 块里治理云连接器每个请求的凭据改读进程内凭据表(`readCodePuppyCredential`),判据 `cloud-credential-hot.engine.test.ts` | 用 `33f94fce96` 的三个文件覆盖并删掉清单三条;回到上游的无重连、无并发上限、连上才列工具、后写覆盖 | L4(#1666) |
| `packages/core/src/mcp/oauth.ts`,与 `packages/core/src/mcp/index.ts` 里把宿主的回答交给它的一行、退出后把服务有没有确认交给宿主的几行(换账户、过期的登录页与退出的确认;编排器 2026-12-28、2026-12-29 裁定在这两个已接管的文件里加(alpha-work#366),没有 owner 原话。同一文件里更早的 `codepuppy(#1994)`、`codepuppy(#2000)`、`codepuppy(I-01)` 标注见登记册 `mcp-oauth-client-and-revocation`) | 登录用哪个客户端登记、回环监听与凭据替换都在引擎的登录过程内部,宿主只能开始、交地址、取消,插件没有挂点。① 服务认得旧客户端时可能不问就让同一个账户进去,换账户必须换一个登记,而用哪个登记由引擎从已存的登录里取;宿主先退出再登录可以绕过,代价是中途取消就丢了账户。② 回环端口固定时,用户取消过的那次登录留着的页面会回到下一次登录的监听上,上游把它当作这一次的失败。③ 退出时服务拒绝收回或没有回答,只有引擎知道,宿主不问就说不出服务没有确认 | `UPSTREAM_EXCLUDES` 原有两条;改动只在 `codepuppy(alpha-work#366)` 标注处:`authorize` 的 `anew`(不沿用已存登录的客户端;已存的登录留到新的完成为止,替换仍是原来的 `codepuppy(I-01)` 收尾)、回调里「`state` 属于另一次登录 ⇒ 只答复那个页面」(只对 Code Puppy 宿主)、`index.ts` 的 `codepuppy.anew`;`codepuppy(I-01)` 标注处:`revoke` 返回服务有没有确认,`index.ts` 的退出先删本机登录再请服务收回,记下的结果由 `isTakenBack` 交给宿主;`packages/core/test/codepuppy-mcp-oauth.test.ts`(去掉 `anew` ⇒ 换账户那条红;去掉回调里那一段 ⇒ 取消过的页面那两条红)、`codepuppy-mcp-runtime.test.ts`「the server shows needs_auth, and the next login asks for the wider scope」(去掉 `index.ts` 那一行 ⇒ 红)、「disconnect revokes OAuth tokens, removes the local credential and passes on what the service said」(把服务的拒绝当作确认 ⇒ 红) | 删掉这几处标注;回到换账户沿用旧登记、过期的登录页让正在等的登录失败、退出后没有人知道服务有没有确认 | alpha-work#366;同步时人工移植 |
| `packages/core/src/session/to-session-error.ts`、`packages/core/test/session-runner-retry.test.ts`(#1572 settle;v1 接管的是 `packages/opencode/src/session/processor.ts`) | 模型请求的失败在 `toSessionError` 里结算成公开的 `Session.StructuredError`;`session.hook.retry` 的 `error` 是只读的,插件改不了分类 | `UPSTREAM_EXCLUDES` 两条;改动只在 Transport 分支的 `codepuppy(#1572)` 标注块,调 Code Puppy 自有的分类器并把层作为登记码前缀写进 `message`(`packages/schema/src/codepuppy-net-failure.ts`);上游测试只改 `toSessionError` 那条断言的两处期望;`packages/core/test/codepuppy-net-failure-settle.test.ts`(去掉分类调用或前缀 ⇒ 前三条红) | 用 `33f94fce96` 的两个文件覆盖并删掉清单两条;回到上游的无分层文本 | L4(#1666) |
| `packages/core/src/tool/mcp.ts`(ADR-041 决策 2;#1563 AC6;#1666 裁决 6756103246 第 4 项、Unit E) | MCP 工具注册进工具注册表时用上游的后写覆盖(`tool.ts` 的 `editor.add`),插件挂点到不了 McpTool 自己的那次注册;MCP 服务器 `opencode` 的工具会撞上 `opencode` 命名空间下的内置工具 | `UPSTREAM_EXCLUDES` 一条;改动只在注册循环的 `codepuppy(ADR-041)` 标注块(有效名已被更早的注册占用 ⇒ 不注册并记错)与调用前的 `codepuppy(#1563 AC6)` 标注块(提供时的定义与当前列出的不同 ⇒ 具名失败);`packages/core/test/codepuppy-mcp-tool-collision.test.ts`(去掉检查 ⇒ 内置先注册那条红)、`codepuppy-mcp-tool-generation.test.ts`(去掉比较 ⇒ 定义变了那条红) | 用 `33f94fce96` 的文件覆盖并删掉清单一条;回到后写覆盖 | L4(#1666) |
| `packages/core/src/config/plugin/command.ts`(#1560、#1129 E6;v1 接管的是 `packages/opencode/src/session/prompt.ts` 的命令模型优先级与直接子任务闸) | 命令自己调 `ctx.session.switchModel`、自己给子任务子会话定模型、子任务不经工具调用直接建子会话,都发生在命令执行体内部,没有插件挂点 | `UPSTREAM_EXCLUDES` 一条;改动只在两处 `codepuppy(#1560)` 标注、建子会话前的 `codepuppy(#1129 E6)` 标注(走 subagent 工具的权限路径)与换助手前的 `codepuppy(#1573 E4)` 标注(同一条权限路径,由会话自己的 agent 判);`packages/core/test/codepuppy-command-model-priority.test.ts`(撤掉接管 ⇒ 已选定两条与子任务那条红)、`packages/ext/src/policy/register-policy.test.ts` 的 E6 子任务命令三条(去掉这次 assert ⇒ 停用那条红)、`packages/ui-mac/src/main/composer-tier-matrix.engine.test.ts` 的 R6c 两条(去掉 E4 那次 assert ⇒ 只读档被命令换成 build,红);`codepuppy(ADR-049)` 扩展项目 md 解析与插值闸,判据 `codepuppy-project-gate.test.ts`、`project-config-commands.engine.test.ts` | 用 `33f94fce96` 的文件覆盖并删掉清单一条;回到命令与 agent 推荐模型盖过用户选择 | L4(#1666) |
| `packages/core/src/session/diff.ts`(界面与当前正式版一致:审阅面板显示引擎合成消息开启的回合的改动;owner 2026-11-12 经编排器转达:「同意，多接管两个上游文件，需要再唯一权威中记录多接管的内容。」) | 审阅 diff 的锚点与回合起点在 `SessionDiff.turn` 内部判定,只认 `user`,插件改不了;后台子任务在空闲后以 `synthetic` 消息开启的回合因此取不到 diff(L6 实测 400 / `[]`) | `UPSTREAM_EXCLUDES` 一条;改动只在三处 `codepuppy(UI parity)` 标注(`synthetic` 可作锚点、算作开启回合);`packages/core/test/codepuppy-session-diff-synthetic.test.ts`(上游原文件 ⇒ 400) | 用 `33f94fce96` 的文件覆盖并删掉清单一条;回到只认 `user` | L4(#1666) |
| `packages/core/src/tool/plugin/file-diff.ts`(大文件的改动不把引擎停住;编排器 2026-12-25 裁定接管(alpha-work#366 WATCHER),没有 owner 原话) | `edit`、`write`、`patch` 与 Code Mode 写文件时,在审批之前于工具内部直接调库函数逐行比较新旧两份文本,插件挂点都在它之前或之后。上游没给上限,耗时约为不同行数的平方,引擎唯一的线程在比完之前什么都不做:别的对话、「停止」与给桌面的心跳都等着(打包引擎实测:`write` 1 MB 全行改写 54 秒,`edit` 的 `replaceAll` 1 MB 62 秒,5 MB 150 秒仍未结束) | `UPSTREAM_EXCLUDES` 一条;改动只在 `codepuppy(alpha-work#366)` 标注处:给库函数传上限(去掉与加上的行合计 3000,是行数不是时间,同一处改动永远得到同一份补丁),越限时调 Code Puppy 自有的 `codepuppy-whole-change.ts`,给出整份改动(每个旧行去掉、每个新行加上,内容一行不少,不拒绝任何人);`packages/core/test/codepuppy-file-diff-limit.test.ts`(上游原文件 ⇒ 1 MB 与 20 MB 两条 30 秒内不结束,越限一行那条仍逐行比较) | 用上游 v2.6.7(`adc7011828`)的文件覆盖并删掉清单一条;回到没有上限的比较 | alpha-work#366;同步时人工移植,上游自己给这次比较加上限后即可撤 |
| `packages/core/src/filesystem/location-watcher.ts`(界面与当前正式版一致:文件面板收到整个项目的文件变化事件;owner 2026-11-12 经编排器转达:「同意，多接管两个上游文件，需要再唯一权威中记录多接管的内容。」) | 2.x 的 LocationWatcher 只监视 VCS 分支文件,整个项目的目录监视没有插件挂点;0.1.26 在主进程打开 `OPENCODE_EXPERIMENTAL_FILEWATCHER` 时监视整个项目 | `UPSTREAM_EXCLUDES` 一条;改动只在 `codepuppy(UI parity)` 标注块(开关与忽略表在 Code Puppy 自有的 `codepuppy-project-watch.ts`;开关关时行为与上游相同,上游 `watcher.test.ts` 不设开关);`packages/core/test/codepuppy-project-watch.test.ts`(上游原文件 ⇒ 项目文件无事件) | 用 `33f94fce96` 的文件覆盖并删掉清单一条;回到只监视分支文件 | L4(#1666) |
| `packages/core/bunfig.toml`(I-08:每个测试都与用户真实数据目录隔离;owner 2026-11-12 经编排器转达:「工具服务提示选 A，核心包测试配置同意接管」) | bun 只读包目录自己的 `bunfig.toml`,上游 `global-roots` 在模块第一次求值时就把路径算死;只有写在 core 的 bunfig 里的预载才能让 core 的每个测试(含整包混跑)在任何模块求值之前就隔离,逐文件 import 做不到 | `UPSTREAM_EXCLUDES` 一条;改动只是预载列表前插共享预载 `scripts/test-isolation/preload.ts`(上游自己的 `test/preload.ts` 照旧跟在后面;上游入口 `bun run test` 下沿用它的临时目录);`packages/core/test/codepuppy-test-isolation.test.ts`(去掉那一项 ⇒ 两条都红) | 用 `33f94fce96` 的文件覆盖并删掉清单一条;core 的 `codepuppy-*` 测试回到不隔离 | I-08(#1662 跟进) |
| `packages/core/src/database/v1-migration.bun.ts`(构建期改写,等同接管;ADR-041 旧对话的工具卡来源快照;裁决书 R14 与编排器裁决 #1666 评论 6737732975 第 6 条选 (a)) | v1 → 2.x 会话转换在引擎启动时由上游转换器一次做完,解码用上游的 v1 schema、不认 v1 工具 part 顶层的 `display`;插件 Context 碰不到转换器,转换跑完就不再重跑 | 树上的上游文件逐字不动(不进 `UPSTREAM_EXCLUDES`);改写在 sidecar 引擎包构建时由 `packages/ui-mac/engine/v1-migration-transform.ts` 做,每处原文必须恰好出现一次、否则构建失败;`packages/ui-mac/src/main/engine-v1-history-display.test.ts`(真引擎 + 夹具库:套改写 ⇒ 快照在 `state.metadata.codepuppyDisplay`,上游原样 ⇒ 全丢;上游原文变了 ⇒ 抛错) | 从 `v1-migration-transform.ts` 去掉快照那段改写(保留决策 5 的 Node 薄适配);转换出来的旧对话工具卡回到「来源未知」 | L5(#1667) |
| `packages/core/src/config/discovery.ts`、`packages/core/src/config.ts`、`packages/core/src/plugin/internal.ts`（S14 / ADR-053） | 仅合法 Code Puppy bootstrap 宿主：发现阶段阻止 G/standalone 根、子目录及 canonical 别名重入；integrated 文档与 wellknown 订阅/十分钟刷新不启动；Console 在 generation 构造前排除。插件挂点在发现/内置候选之后，不能拦这些读方；无宿主文档保持原行为，guarded policy 不动 | `UPSTREAM_EXCLUDES` 精确文件；core discovery/config/plugin 的 hosted 双臂、util bootstrap false 字面量；authority registry `engine-data-config-sovereignty` / `upstream-model-sources-not-loaded`。升级探针分别去掉 hosted 隔离/Console 过滤后必须红，普通宿主保留原行为 | 按 DESIGN-data-sovereignty-migration-i45 §9 整体数据语义回退：不反灌、不覆盖旧库、不删新根/marker；不能把代码 revert 当数据回灌 | ui-mac runtime/config；最小 L3；同步时人工移植这三处宿主条件 |
| `packages/core/src/config.ts`(ADR-049、I-13 L3、I-20) | 插件没有逐文档配置编辑器,整体 project 开关会丢内容;I-13 L3:wellknown 来源、缓存清单与缓存文档在引擎库里,装载在 `load()` 内部,插件挂不上;I-20(SPEC-stored-credentials-fence BR-02 / BR-03):显式文件与内联内容的 `{file:}` 代入在 `load()` 内部、`ConfigVariable.substitute` 之前,插件到不了 —— 引擎进程的凭据只能来自主进程交来的进程内表,而且只在封闭位置代入 | 仅 `codepuppy(ADR-049)` 的 load 链,`codepuppy-project-gate.test.ts` 与升级判据;I-13 L3 的 `codepuppy(I-13 L3)` 标注块(load 链不再调 `loadWellknown`,只为它服务的 `loadWellknownEntry` / `loadWellknown` 一并删掉),判据 `codepuppy-engine-db-records.test.ts` 的 L3 条与真引擎 `engine-db-records.engine.test.ts`。**I-13 已知为红、不接管**(该文件不在门里):`packages/core/test/config/config.test.ts` 的 `layers integration documents below remote and user config and reloads when they change`、`keeps only the policies of documents from integrations managed policy denies`、`tolerates unavailable authenticated wellknown config and reloads it later`、`keeps the last resolved wellknown config across failures and restarts until its source is removed`、`logs redacted source-aware diagnostics for every config source`;I-20 的 `codepuppy(I-20)` 标注块(两份文档装载前各拉一次表、只在清单位置代入;`loadFile` 多一个只有显式槽传入的文档种类参数),判据 `codepuppy-stored-credentials.test.ts` 与真引擎 `stored-credentials.engine.test.ts` | 见 ADR-049 与冻结设计 §9;I-13 L3 随 I-13 整切片一个提交回退;I-20 随 SPEC-stored-credentials-fence 片 ② 一个提交回退(届时 ext 与 ui-mac 的读者一并回退) | #1713、I-13、I-20 |
| `packages/core/src/config/plugin/skill.ts`(ADR-049) | 没有按技能来源选择文件头解析的挂点 | 仅 `codepuppy(ADR-049)` 的来源分类与读取点,核心 / 真引擎 / 升级判据 | 同上 | #1713 |
| `packages/core/src/config/plugin/agent.ts`(ADR-049) | 文件头执行和目录隐含 primary 都早于 agent transform | 仅 `codepuppy(ADR-049)` 的校验前后调用,核心 / 真引擎 / 升级判据 | 同上 | #1713 |
| `packages/core/src/session/context.ts`(I-13 L2,DESIGN-engine-config-fence D16;owner 2026-11-20 经编排器转达:「两件都同意」) | 会话上下文在 `select` 内部把会话行并到 agent 规则之后,用这份规则决定本次请求里有哪些工具(含 Code Mode 目录)、技能与连接器说明,不经过 `Permission.configured`;插件钩子在这次合并之后才拿到工具表,改不了合并什么。插件工具自己不调引擎判定,整工具拒绝只靠这一处 | `UPSTREAM_EXCLUDES` 一条;改动只在 `:136` 一行,行尾标注 `codepuppy(I-13 L2)`(会话行只取 deny);`packages/ext/src/policy/session-row-rules.test.ts` 的会话上下文三条(上游原文件 ⇒ E4 第二臂红:agent 拒掉的插件工具在会话行 allow 之后出现在请求与 Code Mode 目录里并执行;会话行 deny 那条照绿) | 用上游原文件(`887748b52c` 的版本)覆盖并删掉清单一条;回到会话行的 allow / ask 也参与本次请求的工具表;随 I-13 整切片一个提交回退 | I-13(SPEC-engine-config-fence 片 ①) |
| `packages/core/src/plugin/plan.ts`、`packages/core/test/plugin/plan.test.ts`(I-13 D13,SPEC-engine-config-fence BR-07;owner 2026-11-20 在编排器给的三个选项里选 A = 计划文件改存到引擎数据目录,原话:「我建议 A：改存到引擎数据目录」) | 计划目录在计划插件内部算出(上游写死 `~/.opencode/plan`),同一个值写进存档的计划提醒、计划助手的编辑放行与拒绝文案;插件能另加一条放行,改不了告诉模型往哪写的那句提醒。`~/.opencode` 整个受保护、谁都不建之后,不改这个值,计划助手就写不出计划文件 | `UPSTREAM_EXCLUDES` 两条;改动只在 `plan.ts:31` 一个值,行尾标注 `codepuppy(I-13 D13)`(`path.join(global.data, "plan")`);上游测试 `plan.test.ts` 随源成对接管,只改 `:27` 的期望目录。判据:该测试的提醒、编辑放行、拒绝文案三条,与真引擎 `packages/ui-mac/src/main/engine-config-fence.engine.test.ts` 的 fresh 臂(「全部批准」档选计划,计划文件落在引擎数据目录、写文件卡片显示该路径)—— 换回上游原文件 ⇒ 都红 | 两个文件用上游原文件(`33f94fce96` 的版本)覆盖并删掉清单两条;必须与受保护集的 CF-9 和删 W16 在同一个提交里回退(DESIGN-engine-config-fence D12 ④),否则计划助手的目录不可写 | I-13(SPEC-engine-config-fence 片 ④) |

清单为空时(将来某次重判把这一组也退回 L0),每日同步照常走:同步读守卫自报的 `UPSTREAM_EXCLUDES_COUNT`,条数为 0 即无可核对、继续;
读不出条数才中止(与「守卫没跑出结果」分开,`sync-upstream-takeover-isolation.test.ts` 的 F10 三条)。

#### 权威保持表

今天由 Code Puppy 决定的每一项,换代后仍由 Code Puppy 决定(编排器 2026-11-09 转 owner 原话:「不可以因为 opencode 更新把经 codepuppy 拿回的唯一权威再封掉。」)。
机器可读的唯一真源是 [`docs/architecture/codepuppy-authority-registry.json`](../architecture/codepuppy-authority-registry.json),
判官 `packages/ext/src/policy/authority-registry.test.ts`:49 条旧接管每条都要映射到一项决定;已握住的项必须有机制文件与会在拿掉机制时变红的测试;
未握住的项(blocked)让判官红,直到编排器裁决;删掉任何一项而没有带 owner 原话与日期的 `retired` 记录同样红。下表是登记册的摘要,以登记册为准。

已握住 58 项(`cloud-connector-credential-per-request` 于 2026-12-03 随桌面云 MCP 退役转 `retired`,owner 原话见登记册,ADR-055):

| 登记 id | 决定 | 2.x 上的握法(阶梯) | 证明它的测试 |
| --- | --- | --- | --- |
| `project-opencode-config-trust` | 未允许项目只读取内容,可执行设置随项目同一个允许决定放行 | `packages/core/src/config/codepuppy-project-gate.ts`(ADR-049;四个引擎读取点) | 核心、升级、项目配置 / 插件 / 视图真引擎与 IPC / renderer 判据 |
| `tool-policy-execution-gate` | Every tool call passes Code Puppy's tool policy before it runs; a deny is a named refusal decided before any other hook or side effect (#725 B, #1129). | `packages/ext/src/policy/gate.ts`(L0 (execute.before via registerPolicy)) | `register-policy.test.ts`「B1 MCP deny ⇒ named refusal and the call never reaches the tool」; `register-policy.test.ts`「deny is decided first: the extension's own execute.before never sees a denied call」 等 |
| `tool-policy-unknown-identity` | A call whose tool identity cannot be established is refused (baseline S1: unknown identity defaults to deny). | `packages/ext/src/policy/gate.ts`(L0) | `register-policy.test.ts`「unknown tool identity is refused by default」 |
| `tool-policy-approved-input-pinned` | Hooks running after Code Puppy's approval cannot rewrite the approved tool or input (baseline S1, ruling R8 option 2). | `packages/ext/src/policy/gate.ts`(L0 (seal tail + pin)) | `register-policy.test.ts`「reverse arm ②: a plugin after seal() that rewrites the input cannot run the call」; `register-policy.test.ts`「reverse arm ② control: the same late plugin leaving input alone lets the call run」 等 |
| `tool-policy-catalog-gate` | The model never sees a tool the policy denies, neither as a direct tool nor in the Code Mode catalog (#725 A, ruling F6). | `packages/ext/src/policy/catalog.ts`(L0 (agent rules after configured ones + session.hook.context)) | `register-policy.test.ts`「A4 + F6: one MCP tool denied ⇒ gone from the Code Mode catalog too; its sibling stays」; `register-policy.test.ts`「F6 reverse arm: without Code Puppy's catalog rules the denied MCP tool is back in Code Mode」 等 |
| `tool-policy-three-state-ask` | A document-axis ask waits for the user through OpenCode's permission engine with Code Puppy's identity envelope; nothing runs before approval; once/always keep their meaning; no other plugin's evaluate hook can turn Code Puppy's ask into allow. | `packages/ext/src/policy/catalog.ts`(L0 (tail ask rule; gate.ts holdAsk from the early evaluate hook)) | `register-policy.test.ts`「document-axis ask ⇒ one identity request with the I7a envelope; reject keeps the count at 0」; `register-policy.test.ts`「approved once ⇒ the call runs exactly once」 等 |
| `tool-policy-session-grants` | An always approval is bound to the service binding and the policy revision; any policy write asks again (#1128, #1574). | `packages/ext/src/policy/gate.ts`(L0) | `register-policy.test.ts`「an always approval discharges the next ask for the same binding and revision; a policy write re-asks」 |
| `tool-policy-deny-ceiling` | Deny is a ceiling: a ruleset deny on the exact identity folds into the cap, and no user enable or saved approval opens it (#1128 / #724 §4). | `packages/ext/src/policy/gate.ts`(L0) | `register-policy.test.ts`「ruleset-axis identity deny (agent rule on the canonical) hides the tool the same way」; `resolver.test.ts`「R8/R9/R10/R11 fail-closed 族:非法 identity / quarantine / managed unreadable / 冲突记录 ⇒ disabled」 |
| `tool-policy-managed-cap` | Organisation (managed / MDM) denies are an unbreakable cap — a project agent rule cannot out-rank them. | `packages/ext/src/policy/managed.ts`(L0 (reads OpenCode 2 managed documents itself)) | `resolver.test.ts`「M1 a managed deny is a cap even when the merged agent ruleset ends with a project allow (why the reader exists)」; `resolver.test.ts`「M4 a corrupt managed file, or a JSONC one this reader cannot parse, makes the whole layer unreadable ⇒ disabled」 |
| `tool-policy-document` | The user policy document: three states, exact tool > service > class, binding guard, whole-document quarantine on any bad record (#1128 / #724 §2–§5). | `packages/ext/src/policy/resolver.ts`(L0) | `resolver.test.ts`「R6 binding guard:service/tool enabled 只在 digest 逐字相等时生效,变了/缺了回 ask(§5)」; `resolver.test.ts`「T3 坏文档整份 quarantine:损坏 JSON / 未知版本 / 部分非法记录 / 分区不符 / selector 重复」 |
| `tool-policy-partitions` | Policy is partitioned per signed-in account and per folder (outside git) / per project (inside git) (#1575, #1644). | `packages/ext/src/policy/index.ts`(L0) | `resolver.test.ts`「AC2 subdirectories of one git project share its grant; different git projects stay isolated」; `resolver.test.ts`「VI1 the account partition follows CODEPUPPY_POLICY_ACCOUNT: account B never reads account A's enable」 |
| `tool-policy-tier-default` | The composer tier's tool-policy-default decides whether class-default asks apply (I9, #1638). | `packages/ext/src/policy/catalog.ts`(L0) | `register-policy.test.ts`「I9: tool-policy-default allow waives the class-default ask; ask keeps it」 |
| `composer-tier-matrix` | The three composer tiers give each tool class the outcome REQ-236 §2.2 sets (R2 asks outside the workspace with v1's allowances; a user's own external_directory rule out-ranks it); a delegation (prompt carrying an agent, non-subtask command running as another agent, subtask command) gets the direct subagent call's decision, decided by the session's own agent (#1573). | `packages/ui-mac/src/main/codepuppy-config-injection.ts`(main:注入的三档 agent)+ ext 的 agent 变换(`packages/ext/src/external-directory-rule.ts`:R2 的 external_directory 先问插在引擎底座之后、配置规则之前,用户自己的规则照 v1 胜出)+ 重接管的 `packages/core/src/config/plugin/command.ts` 的 `codepuppy(#1573 E4)` 标注 | `composer-tier-matrix.engine.test.ts`「三档 × R1–R12、三条委派入口与审批请求的整条路径(composer-tier-matrix.engine.cases.ts,26 条)」;R7、R9 不在本文件,见登记册 note |
| `tool-policy-settings-api` | Settings reads and writes the tool policy through Code Puppy's API (v1 routes /api/permission/tool-policy/*; OpenCode 2 plugin RPC codepuppy.tool-policy, I5). | `packages/ext/src/policy/rpc.ts`(L0 (plugin RPC)) | `tool-policy-rpc.test.ts`「inventory returns a document that decodes as ToolPolicyInventoryV1」; `inventory.test.ts`「I2 the badge tells the truth: a tool the inventory shows disabled is refused by the production executor」 等 |
| `tool-renames` | Renamed builtins (bash→shell, task→subagent, apply_patch→patch): saved records under the old name keep applying and are reported; classification knows both names (K5 / S4). | `packages/ext/src/policy/resolver.ts`(L0) | `register-policy.test.ts`「a saved deny under the v1 name refuses the renamed tool, and the record is reported」; `register-policy.test.ts`「a deny under the new name refuses the call」 |
| `risk-classification` | Every approval request carries Code Puppy's rule-based risk classification, overriding what a tool reports (#1285 / REQ-158). | `packages/ext/src/policy/risk.ts`(L0 (permission.hook.evaluate)) | `risk.test.ts`「a forged metadata.codepuppyRisk is overwritten: shell `rm -rf /` claims low, the pending request says high/destructive」; `risk.test.ts`「the premise check is not empty: a synthetic engine that creates a request without evaluating fails it」 等 |
| `adr041-identity-derivation` | Each tool's identity (source, origin, name) is decided by Code Puppy from registration facts, never from aliases or titles. | `packages/ext/src/policy/identity.ts`(L0 (early registry + MCP config + bundled manifest)) | `identity.test.ts`「an MCP tool: config key as origin, remote tool name, de-secreted binding, remote location and transport」; `identity.test.ts`「a tool in the early registry is a builtin with the constant application binding and local location」 等 |
| `adr041-authority-minting` | Only Code Puppy mints codepuppy-cloud / codepuppy-bundled authority, and only from the verified definition or the bundled manifest (ADR-041 §5, #1578). | `packages/ext/src/policy/identity.ts`(L0) | `identity.test.ts`「the exact verified cloud definition mints codepuppy-cloud with a sha256 evidence digest」; `identity.test.ts`「a look-alike (same URL, other key; or same key, other URL) is not asserted」 等 |
| `adr041-display-snapshot` | Each tool call carries Code Puppy's immutable display snapshot (identity, technicalId, authority, location) — OpenCode 2 state.metadata.codepuppyDisplay (I7b). | `packages/ext/src/policy/display.ts`(L0 (tool.transform progress + execute.after + deny metadata)) | `register-policy.test.ts`「running (progress) and completed (result metadata) carry the snapshot」; `register-policy.test.ts`「a refused call's error carries the snapshot」 等 |
| `adr041-location` | Where a tool runs (local, or the remote MCP host) is decided by Code Puppy from the de-secreted effective definition (#1576, #1617). | `packages/ext/src/policy/identity.ts`(L0) | `identity.test.ts`「a local MCP tool: local location, command transport, binding over command + cwd」; `register-policy.test.ts`「document-axis ask ⇒ one identity request with the I7a envelope; reject keeps the count at 0」 |
| `contract-authority-names` | Authority and class values are codepuppy-* only, and the schema is their single definition (#1568 AC3). | `packages/schema/src/tool-identity.ts`(Code Puppy-owned file (ADR-043)) | `codepuppy-authority-names.test.ts`「OpenCode 2's generated client types carry no copy of ToolAuthority (the schema is the only one)」 |
| `mcp-workspace-argv` | A {workspace} token in an MCP command is replaced with the current folder when the server starts (#1011 / REQ-134). | `packages/ext/src/policy/index.ts`(L0 (mcp.transform)) | `register-policy.test.ts`「{workspace} in a local MCP command becomes the Location directory (#1011); without the policy it stays literal」 |
| `mcp-branched-schema` | MCP tools whose input schema branches at the root stay usable by the model (#793). | `packages/core/src/tool/runtime.ts`(upstream-native (OpenCode 2 passes JSON schemas through), pinned) | `upstream-pins.test.ts`「a root-branched schema reaches the model unchanged and forbids none of its branch fields」; `upstream-pins.test.ts`「the check is not empty: the v1-style closed root names every branch field it forbade」 |
| `mcp-tool-list-tolerance` | One malformed MCP tool does not drop the server's other tools (codepuppy-tool-discovery.ts tolerant listing). | `packages/core/src/mcp/client.ts`(upstream-native, pinned by upstream's own test) | `mcp.test.ts`「skips unusable tools and keeps the rest of the server's tools」 |
| `adr042-oauth-brand` | OAuth loopback success/error pages show the Code Puppy product identity (#1047). | `packages/core/src/oauth/page.ts`(L3 (re-taken: no plugin seam reaches engine-served callback HTML)) | `oauth-page.test.ts`「#1047: success page uses the Code Puppy product identity, not OpenCode」; `oauth-page.test.ts`「#1047: error page uses the Code Puppy product identity」 |
| `adr043-owned-file-predicate` | Code Puppy-owned files living under upstream paths are recognised by name or marker, and a copied marker does not exempt an upstream file (ADR-043). | `scripts/north-star-guard.sh`(guard predicate (L2)) | `north-star-guard.test.ts`「名字不合约定、靠文件里的 marker 自报家门 ⇒ 绿(migration / tool-identity.ts 那一类)」; `north-star-guard.test.ts`「把 marker 抄进一个真上游文件 ⇒ 仍然红(自报家门不是可伪造的通行证)」 |
| `adr033-receipt-premises` | The OpenCode 2 engine facts Code Puppy's receipt derivation relies on stay true: a pending request's payload cannot change under its id, one reply emits a replied event for every request it resolves (always and reject both cascade within the replying session only — always through the permission-session-grant block), and a second reply is NotFound (ruling item 1 measurements). | `packages/core/src/permission.ts`(upstream-native, pinned) | `permission-reply-premises.test.ts`「(i) a pending request's payload never changes under its id: a second admission with the same id is refused」; `permission-reply-premises.test.ts`「(ii) one always reply emits a replied event for every request it resolves: the covered requests of its own session only」 等 |
| `adr038-ask-deadline` | An unanswered approval request fails by name after a deadline (300 s default, CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS override, invalid values fall back to the default) and never auto-allows; only that request ends (#668). | `packages/core/src/permission.ts`(L3 (re-taken: the wait on the reply is inside the kernel; a plugin watchdog's reject cascades)) | `ask-deadline.test.ts`「an unanswered request fails by name at the deadline, its card is retracted, and nothing is allowed」; `ask-deadline.test.ts`「only that request ends: another pending request of the same session is still waiting (no cascade)」 等 |
| `permission-session-grant` | "Allow for this session" behaves as in the current release 0.1.26: an always reply grants (action, each save item) to that session only, in memory; a configured deny still wins; another session and a child session created later still ask; nothing is written to the session row or the project's saved approvals, and the grant is gone when the engine stops; the reply's cascade releases only pending requests of the same session and never a Code Puppy policy ask (I-05 contract A). | `packages/core/src/permission.ts`(L3 (re-taken: the codepuppy(#1128 §4.4, I-05) block)) | `session-grant.test.ts`「the always cascade leaves another session's pending request pending even when it now evaluates to allow」; `session-grant-restart.test.ts`「an always grant is gone after the embedded engine restarts; a session rule in the same database survives the restart (control)」; `register-policy.test.ts`「an always reply to a read leaves the pending /review policy ask pending: no replied event and no child session」 等 |
| `mcp-independent-startup` | One MCP server failing or hanging never blocks the others; a starting server is visible as starting (#1563 AC1). | `packages/core/src/mcp/index.ts`(upstream-native on OpenCode 2 (asynchronous initial connections), pinned) | `codepuppy-mcp-runtime.test.ts`「ok is connected and listed while hang is still pending」 |
| `mcp-named-start-failures` | A server that cannot start fails with a named cause (workspace_missing / dependency_missing / spawn_failed / handshake_timeout …) (#1563 AC2). | `packages/core/src/mcp/codepuppy-startup.ts`(L3 (re-taken client.ts names the cause; re-taken index.ts prefixes `Mcp.Status.Failed.error` through `withFailureCode`, read back by `parseFailureCode`, packages/schema/src/codepuppy-net-failure.ts)) | `codepuppy-mcp-runtime.test.ts`「a missing working directory, a missing command, a refused remote」; `codepuppy-mcp-runtime.test.ts`「the failed status the desktop reads carries the named cause」 |
| `mcp-reconnect-backoff` | A failed server reconnects in the background after 30 s, doubling to 10 min (#1563 AC3). | `packages/core/src/mcp/codepuppy-startup.ts`(L3 (re-taken packages/core/src/mcp/index.ts schedules it on failed/closed)) | `codepuppy-mcp-runtime.test.ts`「a 5xx answer (501) reconnects after 30 s, then after 60 s more」; `codepuppy-mcp-runtime.test.ts`「an auth answer stays failed」 |
| `mcp-start-concurrency` | At most four MCP servers start (spawn + handshake + tools/list) at once (#1563 AC5). | `packages/core/src/mcp/codepuppy-startup.ts`(L3 (re-taken packages/core/src/mcp/connection.ts takes the shared permit)) | `codepuppy-mcp-runtime.test.ts`「six slow servers never overlap more than four deep」 |
| `mcp-declared-tools-before-connect` | A bundled Office server still starting is offered from its bundled declaration; a contradicting server drops the declaration (#1565). | `packages/core/src/mcp/codepuppy-first-party-mcp.ts`(L3 (re-taken packages/core/src/mcp/index.ts tools() / callTool)) | `codepuppy-mcp-runtime.test.ts`「offered before it runs; the third party is not; the listing replaces it once connected」; `codepuppy-mcp-runtime.test.ts`「a contradicting connection fails the planned call and drops the declaration」 |
| `mcp-generation-changed-call` | A call planned against an MCP tool's definition fails loudly when a later server generation changed that tool; an unchanged definition runs on the new connection (#1563 AC6). | `packages/core/src/tool/mcp.ts`(L3 (re-taken: the call compares its offered definition with the current listing, sameTool)) | `codepuppy-mcp-tool-generation.test.ts`「the next server generation changed the tool's schema: the call fails by name and never reaches the server」; `codepuppy-mcp-tool-generation.test.ts`「the next server generation lists the same definition: the call runs on it」 |
| `review-diff-engine-started-turn` | The review panel shows the changes of a turn the engine started with its own synthetic message (a background subagent's completion after idle), as the current release does. | `packages/core/src/session/diff.ts`(L3 (re-taken: synthetic anchors and turn openings; owner approval 2026-11-12 relayed by the orchestrator)) | `codepuppy-session-diff-synthetic.test.ts`「user, assistant, idle, synthetic, assistant (b.txt), idle, then a later user turn」 |
| `project-file-change-events` | Files created, edited or deleted anywhere in the project, including outside the app, reach the file panel as file change events, as the current release does (0.1.26 project-wide watch). | `packages/core/src/filesystem/codepuppy-project-watch.ts`(L3 (re-taken location-watcher.ts adds one recursive project watch behind main's switch; owner approval 2026-11-12 relayed by the orchestrator)) | `codepuppy-project-watch.test.ts`「a file and a file in a subfolder: created, modified and deleted each publish their kind; .git and node_modules publish nothing」; `codepuppy-project-watch.test.ts`「with main's switch off, a project file publishes nothing」 |
| `test-isolation-default` | Every test is isolated from the user's real data directory: HOME, every XDG_*, OPENCODE_DB and TMPDIR point into a fresh temp root before any test module loads, so no test reads or writes the user's real engine data, config, state or logs (I-08). | `scripts/test-isolation/preload.ts`(L3 (re-taken packages/core/bunfig.toml: one preload entry before upstream's own; owner approval 2026-11-12 relayed by the orchestrator)) | `codepuppy-test-isolation.test.ts`「the preload is in place: isolation keys and every engine Global path resolve inside the fresh temp root」; `codepuppy-test-isolation.test.ts`「known-bad: without the preload, with the real HOME / XDG_*, the engine roots land under the real home (paths only); an isolatedEnv() child stays inside」 |
| `mcp-net-failure-runtime` | MCP connection failures are classified with Code Puppy's layered network classifier (#1572 N1, #1547). | `packages/core/src/mcp/codepuppy-startup.ts`(L3 (re-taken packages/core/src/mcp/client.ts calls classifyNetFailure at the source)) | `codepuppy-mcp-runtime.test.ts`「a missing working directory, a missing command, a refused remote」; `codepuppy-mcp-runtime.test.ts`「the failed status the desktop reads carries the named cause」 等 |
| `mcp-failure-no-remote-text` | An MCP failure's logs and public failed status carry Code Puppy's named cause with the HTTP status or process exit, never the remote server's response body or the local server's stderr (#1645). | `packages/core/src/mcp/client.ts`(L3 (re-taken: safeDescription for logs and the failed status)) | `codepuppy-mcp-runtime.test.ts`「a remote refusal: the body is in no log line and not in the status, which reads auth and HTTP 401」; `codepuppy-mcp-runtime.test.ts`「a local server that writes a secret to stderr and exits: it is in no log line and not in the status」 |
| `l1r-net-failure-settle` | Network failures of a model request settle with Code Puppy's named classification (#1572 settle). | `packages/core/src/session/to-session-error.ts`(L3 (re-taken Transport branch calls classifyNetFailure and leads the message with the layer through `withFailureCode`, read back by `parseFailureCode`)) | `codepuppy-net-failure-settle.test.ts`「a refused request settles as provider.transport with tcp ahead of upstream's text」; `codepuppy-net-failure-settle.test.ts`「a transport failure the classifier does not attribute keeps upstream's text, with no code」 等 |
| `tool-net-failure-metadata` | A tool call that fails at the network layer carries Code Puppy's classification (layer and code) in its metadata (#1572 AC4). | `packages/ext/src/policy/display.ts`(L0 (the policy's execute.after puts codepuppyNetFailure on the failed call's error metadata)) | `register-policy.test.ts`「webfetch to a refused port: the failure carries tcp / ECONNREFUSED and nothing of the URL」; `register-policy.test.ts`「a failure that is not the network's carries no layer」 |
| `l1r-command-model-priority` | A model the user explicitly picked out-ranks a command's or its agent's recommended model (#1560). | `packages/core/src/config/plugin/command.ts`(L3 (re-taken: switchModel only when the session has no model; a subtask child runs on the parent's model first)) | `codepuppy-command-model-priority.test.ts`「a picked session: the command's own model does not switch it; the command still runs」; `codepuppy-command-model-priority.test.ts`「a subtask command: the child session runs on the parent's picked model」 等 |
| `l1r-subtask-attachment-policy` | Subtask attachments follow Code Puppy's attachment policy (codepuppy-subtask-attachment-policy). | `packages/ext/src/policy/gate.ts`(L0 (E6: execute.before ahead of subagent.ts's own check; subtask commands take the subagent permission path in the re-taken config/plugin/command.ts) + upstream-native, pinned (E7: prompt.ts ingests attachments with no tool or permission call)) | `register-policy.test.ts`「a Code Puppy ask comes first; rejecting it never reaches upstream's subagent check or a child session」; `register-policy.test.ts`「a prompt's file attachment is materialized with read denied twice over, and no tool or permission call happens」 等 |
| `l2r-auth-fail-closed` | A model route whose deployment declared no credential refuses before the socket opens instead of sending an unauthenticated request (#652, owner ruling 2026-07-28 per the v1 source comment). | `packages/ai/src/route/auth-options.ts`(upstream-native on OpenCode 2: every provider entry resolves its credential with Auth.optional / Auth.config, which fail before the socket opens; pinned) | `codepuppy-auth-fail-closed.test.ts`「the provider entries are enumerated (an empty list would make the pin vacuous)」; `codepuppy-auth-fail-closed.test.ts`「every provider entry built with no credential sends nothing without one」 |
| `adr033-decision-receipt` | Code Puppy owns the approval reply contract: a sha256 fingerprint of the displayed request, a DecisionReceipt for every reply listing the requests it resolved, idempotent replay, and a 409 on a stale reply (#433 / REQ-090 AC3/AC8). | `packages/ui-mac/src/engine-adapter/contract/receipts.ts`(L6 adapter: derivation per the reply measurements, no kernel re-take) | `permission-reply.test.ts`「v1 通道(审批卡的实际路径):once 经 replyPermissionV1 落到引擎,冻结 feed 收卡;v2 入口回 `{data: 收据}`,收据各字段齐」; `permission-reply.test.ts`「反向臂:没有适配器合成收据(2.x 回复只回 204)⇒ permission-surface 的取法当场报缺收据」 等 |
| `adr041-collision-rejection` | Alias / identity collisions are rejected, never last-wins (ADR-041 decision 2). | `packages/ext/src/plugin-fanout.ts`(L0 fan-out refusal + L3 core MCP re-takes + Browser pin) | `plugin-host.test.ts`「权威 · 工具身份(ADR-041 冲突):经 ext 扇出的项目插件用同名工具顶 codepuppy_echo ⇒ 被拒,新名照常注册;反向臂:同一插件由引擎直接装 ⇒ 顶掉」; `plugin-host.test.ts`「权威 · 工具身份(ADR-041 改 / 删):经 ext 扇出的项目插件改写、删除 codepuppy_echo ⇒ 都被拒,自己的工具照样能改;反向臂:同一插件由引擎直接装 ⇒ 改写与删除都生效」 等 |
| `adr041-history-display-conversion` | Display snapshots persisted on v1 tool parts stay attached to those calls after the move to OpenCode 2 (ADR-041 §4: never overwritten, never inferred). | `packages/ui-mac/engine/v1-migration-transform.ts`(build-time rewrite of v1-migration.bun.ts, takeover-equivalent) | `engine-v1-history-display.test.ts`「真引擎 + 夹具库:套了改写 ⇒ 快照在 state.metadata.codepuppyDisplay(engine-v1-history-display.cases.ts,1 条)」; `engine-v1-history-display.test.ts`「反向臂:上游转换器原样 ⇒ 同一份夹具的快照全丢(同一文件,CODEPUPPY_TEST_V1_DISPLAY_TRANSFORM=off)」 等 |
| `adr035-websearch` | Web search fails honestly (E7) and the cloud leg is the extension's own native cloud_web_search; the kill-switch gate covers every executable copy (ADR-035 / ADR-046 / ADR-055). | `packages/ext/src/web-search-kill-switch.ts`(`#1897` 起;L0 (execute.before + websearch.transform);E7 诚实失败由 ext 自己的 exa 供应商 `packages/ext/src/exa-websearch.ts` 经 websearch.transform 以同一个 id 顶替上游、execute.after 换回具名消息,`#1662` parity 第 1、2 项) | `plugin-host.test.ts`「权威 · 联网搜索准入(L5r):kill-switch 下 2.x 内置 websearch 与第三方 web search MCP 在 execute.before 被拒;反向臂:不装 ext ⇒ 放行」; `plugin-host.test.ts`「联网搜索:不在 kill-switch(代付 / 登出)⇒ 内置 websearch 照常放行(ADR-046 D1)」 等;`websearch-honest.engine.test.ts`「Exa 结局诚实…(websearch-honest.engine.cases.ts,7 条)」 |
| `l1r-platform-credential-header` | The platform credential header is added only to platform-provider requests (P6 / S5); since SPEC-stored-credentials-fence it is read on every request from the in-process credential table main hands over and re-pushes after a renewal. | `packages/ext/src/platform-credential-header.ts`(L0) | `plugin-host.test.ts`「P6 / S5:平台凭据头只对平台节点、每次现读;别的节点不带;反向臂:不装 ext ⇒ 不带」 |
| `stored-credentials-in-memory` | 引擎与 ext 的凭据只来自主进程交来的进程内表(T1 随 start、续期推送、每次装载前拉取);`{file:}` 只在封闭位置按接收方绑定代入;拉取失败不用旧表、接 credential-change 重启(SPEC-stored-credentials-fence BR-02、BR-03、BR-05)。 | `packages/util/src/codepuppy-credentials.ts`(L3:接管文件 `config.ts` 的 `codepuppy(I-20)` 块、`mcp/client.ts` 的 `codepuppy(#1562, I-20)` 块;main ↔ sidecar 消息在 `sidecar-credentials.ts`) | `codepuppy-stored-credentials.test.ts` 两条;`stored-credentials.engine.test.ts` |
| `l1r-output-caps` | Platform and BYOK requests carry the catalog's real output limit (P5, #1896): raised toward min(limit, context window − estimated input) only when the engine did not already narrow it; custom nodes, title and generate keep upstream's value. | `packages/ext/src/output-budget.ts`(L0) | `plugin-host.test.ts`「P5 / `#1896` O1:…」两条; `image-input-capability.engine.cases.ts`「大窗口平台行短提示 ⇒ 384000;…」 |
| `l1r-naming-resume` | Session naming resumes per Code Puppy's rules (codepuppy-naming-resume). | `packages/ui-mac/src/main/naming-migration-db.ts`(main: rename before the engine converts v1) | `naming-before-v1-conversion.test.ts`「#1569 会话库改名先于 v1 → 2.x 转换:生产顺序 ⇒ 新名;转换先跑 ⇒ 旧名留在 2.x(naming-before-v1-conversion.cases.ts,2 条)」 |
| `l1r-telemetry-credential` | Telemetry never carries the credential (codepuppy-telemetry-credential). | `packages/ui-mac/src/main/sidecar-env.ts`(main: sidecar env allow-list has no OTEL_*) | `sidecar-env-otel.test.ts`「原样:sidecar 环境白名单挡住整套 OTLP 变量(sidecar-env-otel.cases.ts,1 条)」; `sidecar-env-otel.test.ts`「反向臂:把 OTEL_ 加进前缀白名单 ⇒ 同一条断言变红」 |
| `l1r-review-turn-supply` | Review turns are supplied per Code Puppy's rules (codepuppy-review-turn-supply). | `packages/ui-mac/src/engine-adapter/opencode2/v1-shapes.ts`(L6 adapter: per-turn diff at turn boundaries) | `turn-diffs.test.ts`「事件流 → 冻结归约器 → turnDiffsOf:读到 2.x 这个回合的改动(b.txt 新增一行)」; `turn-diffs.test.ts`「反向臂:不在回合边界取 2.x 的逐回合 diff ⇒ 面板读到空(审阅面板显示「没有改动」)」 等 |
| `hub-install-ask` | Installing from the Customization Center always asks (and is denied to automated agents) (I10). | `packages/ext/src/hub-tools.ts`(L0 (permission.assert + permission.hook.evaluate)) | `plugin-host.test.ts`「权威 · 定制中心安装(I10):codepuppy_hub_install 的权限评估恒 ask,自动化 agent 恒 deny,压过先注册的 allow;反向臂:不装 ext ⇒ allow 留着」; `hub-tools.test.ts`「hubInstallEvaluate:codepuppy_hub_install 恒 ask(压过 allow),codepuppy-automation* 恒 deny,别的动作不碰」 等 |
| `sidecar-stop-drains` | Stopping the engine drains connections before exit (codepuppy-sidecar-stop; OOR-2: /global/dispose is 404 on 2.x). | `packages/ui-mac/src/main/sidecar-stop.ts`(main → sidecar: close the start() scope once) | `sidecar-stop.test.ts`「引擎被关一次(2.x 的收尾),进程自己退出(一次 kill 都没有)」; `sidecar-stop.test.ts`「#1647 AC2 a hung engine close stays inside the five-second stop budget」 |
| `project-agent-permissions` | A consented project's agent permission rules (`.codepuppy/codepuppy.jsonc` agent.<name>.permission) apply as in 0.1.26, so a read-only project agent cannot edit files; an unconsented project's rules are stripped and never reach the engine (REQ-236 P1). | L0 (agent.transform: applyAgents translates the v1 permission as upstream's v1 config migration does and pushes the rules after the agent's existing ones; mergeProjectConfig in packages/ext/src/project-config.ts strips permission/model/disable/mode without consent) | `plugin-host.test.ts`, `plugin-host.test.ts`, `engine-transforms.test.ts` |

未握住 0 项(#1662 整合 unit 1 起;原 11 项的机制与证明见登记册)。

## 决策 5 —— 数据

- 第一次以 OpenCode 2 启动前由 DB 安全带做前进迁移备份;构建期迁移清单改由 OpenCode 2 的 `migration.gen.ts` 派生,Code Puppy 两条退役迁移的 id
  单列一个字段,只用来排除出「未知 id」、不计入「待前进」(裁决书 N2)—— 不排除,安全带把老用户的库判为「库比应用新」,每次启动都阻断且前进前不备份;
  若并进待前进,新装的 2.x 库每次启动都整库备份。DB 安全带在干净关闭的 WAL 库上只读打开失败、静默跳过的既有缺陷在本票内修(裁决书 R18)。
  owner 真库的只读副本上已实测:排除两个退役 id 后给出「待前进」21 条、备份成功(裁决书 R19)。
- v1 旧对话在新代次可见、可继续。OpenCode 2 的转换只在 bun 条件下运行、Node 条件下是空实现;嵌入式宿主下由构建期变换接上
  (上游源码逐字不动):`#v1-migration` 改指上游的 bun 实现,两处 bun 专有调用做 Node 薄适配,其中 `Bun.CryptoHasher` 那处必做
  (裁决书 R14;L1a 合成库实测全部转换;owner 真库的只读副本上会话 119 → 119、597 条用户 + 助手消息全部保留,裁决书 R19)。上游原版 Node 构建下旧对话静默全不可见而状态报 `completed`,所以这一步不可省。转换会删 `event` 表的行,并对每个
  被转换的会话先删它在 `session_message` 里已有的行再写入转换结果;旧格式的 `message`/`part` 不删。
- 新增的 Code Puppy 自有表名以 `_` 开头(OpenCode 2 约定嵌入方自有表用该前缀)。

## 缺项(ADR-037 决策 3:缺项必须点名并由 owner 拍板)

| 缺项 | 用户可观测后果 | 状态 |
| --- | --- | --- |
| 「分享对话」:OpenCode 2 没有分享接口,上游 1.x 维护线也已停掉分享 | 侧栏「分享」菜单项无法工作(该功能在 0.1.26 里今天已不可用:`https://opncd.ai`、`/api/share` 均返回 `410`) | owner 已裁决(2026-11-09,原话「路一」,见裁决书 R6):随换代拿掉该菜单项;以后要分享另立需求自建 |
| v1 旧对话转换(仅当决策 5 的补法与改宿主都不通时成立) | 升级后侧栏看不到旧对话(数据仍在库中) | 不触发(裁决书 R14,L1a 合成库实测补法可行);L1b 真库副本若推翻,按基线 §7 O1 重新递 owner |

## 后果

- ➕ 每日同步重新跟随上游主线;上游修复与新能力可经正常同步获得。
- ➕ ADR-036 登记的两项已知缺口随之闭合:审批停靠区只有一条事件通道;v2 的持久输入队列语义回来。
- ➕ 北极星偏离 `packages/plugin/package.json` 的 `./alpha-cloud-authority` 导出可移除(OpenCode 2 的 `@opencode/plugin` 有通配导出)。
- ➖ 主权层(ext、ui-mac 主进程接线、renderer 数据层、前端补丁)整体重写一次;量级见基线 §4.3。
- ➖ 撤回一个带上游祖先的合并,要同时暂停每日同步,重新落地要 revert 那次 revert(基线 §6)。
- ⚠️ Code Puppy 的库与数据目录仍与用户自装的 OpenCode 同路径;本 ADR 只保证不导入不属于 Code Puppy 的凭证;本票不搬目录(编排器已定,裁决书 R5),目录搬迁是一次独立的数据迁移,另行裁决。（2026-11-30 局部取代：独立数据/会话/配置根及迁移边界已由 [ADR-053](ADR-053-data-sovereignty-independent-roots.md) 取代。）
- 🔁 [[ADR-036]] 被本 ADR 取代(accepted 时把 ADR-036 的状态改为 superseded)。


### #1776 S-12 增量：显式 MCP 传输（accepted，2026-11-26）

依据 [DESIGN-local-plugin-install v3.1 §4.13/§10](https://github.com/impharaon/alpha-work/blob/3a0352e4e3306c0410e2bb680a07f6312d8bcf57/docs/specs/local-plugin-install/design.md) 与 #1776 r3 的实施续派，只登记该已冻结增量，不改变本 ADR 其余裁决。L0 transform 不能扩 schema 或替换私有 SDK transport；L1 现有文档转换不覆盖 schema 源码/解码/直接运行，L2 需另建这些入口的 apply/restore 管线，故沿 ADR-029 采用精确 L3。

新接管只有 `packages/schema/src/mcp.ts` 的 `RemoteConfig.transport?: "http" | "sse"`；既有 `packages/core/src/mcp/client.ts` 只扩 SDK 选择、union 类型与 HTTP 专用收尾判别。不接管整个 schema 目录，不新增依赖/client/协议 fallback。维护归属为 MCP/runtime 车道，登记 id=`plugin-mcp-transport`；north-star 的 schema 单文件清单与现有打印/同步 parity 共用同一权威。

缺席/显式 http 维持原 HTTP 行为，显式 sse 原 URL 经同一 authProvider/headers/受控 Fetch 打开 SSE，SSE 不做 HTTP codemode 探测或 sessionId/DELETE 收尾。判据在 schema mcp、ext engine-transforms、ui-mac install/truth 与 core codepuppy-mcp-runtime 既有测试；真实 SDK 流及代理证据随本片 plan 收据，不以配置复制代替。同步上游必须对该单文件与既有 client 做 takeover upgrade review。
### #1776 S-01 调用 renderer 窄增量

依据 DESIGN-local-plugin-install v3 §6/§10、r5 的 IMPLEMENT 派发及 orchestrator ruling 2026-11-27（Claude Opus 5.5）：只在已接管 `core/src/config/plugin/command.ts` 增加来源语法与 source/value 边界，原生和整包指令复用同一 shell/process 原语。自有 `@opencode/plugin/codepuppy-package-runtime` 是 Location 生命周期内的反向调用端口；PreparedInstruction.arguments 原样携带参数名顺序，未声明为 []，仍由 core 解析。源码识别在绑定值之前，绑定值/调用参数不成为新 shell 节点。唯一主权登记为 `plugin-invocation-semantics`，原 command-model-priority/项目信任决定保持；没有增加其他上游文件接管。

S-01 r19（orchestrator ruling 2026-11-27 / Claude Opus 5.5）：PreparedInstruction 增可选 environment，携真实 Invocation Session 的 ENV_FILE export delta；既有 command.ts 合成 env 时以原绑定槽为优先，仍先编译 source 再插入值，不增 renderer、进程原语或上游接管文件。ext 在实际首个展开前 await 同一 SessionStart promise，native 附加 skills 先登记全部作用域，再展开；同一个 AppProcess source 保持变量归属、unset 与会话隔离。核心 inline-env 例、真实 command/attached-skill 首次/更新例为具名 proof；登记仍归 plugin-invocation-semantics，设计 §10 镜像由编排器持有。

S-01 r22（orchestrator ruling 2026-11-27 / Claude Opus 5.5，B7）：promise command.execute 与 Hooks/ModelHooks callback 增调用级 InvocationContext.signal，唯一 Effect→Promise adapter 注入其真实执行 signal；ext 原样传给 ENV_FILE source，并与 runner 归属取消合并，既有 ToolContext.signal 继续复用。不增加 timeout、wire DTO、执行器或旁路释放。精确新增接管为 `packages/plugin/src/promise/adapter.ts`、`promise/command.ts`、`promise/registration.ts` 三文件的 callback signature/forwarding；L0 在旧回调拿不到该 signal，pre-admission source 不能靠 session execution 事件收尾，L1/L2 仍改同一 adapter 并增源码/产物同步，故沿已批准 r22 选择此窄 L3。原 host 的 SessionStart-written ENV_FILE command/attachment/expansion-hook 三例握住真实子 PID 与调用中断；registry id 仍为 plugin-invocation-semantics，north-star 仅同步这三个授权路径，算法不变。其余裁决不变，design §10 镜像由编排器持有。

### #1776 S-04 / S-06 配置与压缩窄边界

S-04 依据 DESIGN-local-plugin-install v3.1 §6/§10 与 orchestrator ruling 2026-11-27（r14）：既有 config.ts / config/plugin/skill.ts 的读取、watcher 与 rescan 在原生发布链调用同一个 beforeConfigChange；raw revision 仍经当前项目 trust/parser，拒绝不改用户文件，托管策略不可阻止。登记 `plugin-hook-config-change` 与原 `project-opencode-config-trust`，无额外接管文件或 DTO。

S-06 依据同一冻结设计的 §10：精确新 L3 仅 `packages/core/src/session/compaction.ts`，在实际 compact 采用（含 held summary）前 await PreCompact，在 publish 成功持久化后 await PostCompact；后台预计算不触发。现有模型钩子不覆盖采用预计算结果，不能在 ext 事后还原这个决定点；L1/L2 仍改同一生命周期并另添源码/产物同步入口，故沿设计选择直接 L3。注册 `plugin-hook-compaction`，native summary/预算/重试算法不改，opaque native window 无可读 summary 时不造字段。north-star 精确单文件清单随该登记同步；没有扩大到 runner/step.ts。原模块 finite integration 与真实 host 用例覆盖手动/自动/溢出、持久化后通知及预计算采用，移除回调即红。

S-05 的 r16 orchestrator ruling 2026-11-27 接受 `core/src/instruction-discovery.ts` 中 File/schema/codec 的可选来源字段增量（packageId/sourcePath/scope），原调用者无需改变。L0 transform 的额外字段会被原 constructor/codec 丢弃，另建来源表会复制权威；L1/L2 仍须补同一值边界并维护源码/产物同步，故登记此精确 L3 与原模块 proof `core/test/instruction-discovery.test.ts`，对应 `plugin-hook-instructions`。元数据只保留 producer 的事实，不从渲染后系统文字反推。

同一 S-05 的冻结三个源/admission 边界 `config/plugin/instruction.ts`、`session/instruction-state.ts`、`session/instructions.ts` 在真实读取及持久发布后调用现有 Location runtime。原模块 `test/instruction-state.test.ts`、`test/session-instructions.test.ts` 是该精确增量的配套 proof；与既有 discovery proof 一起登记。新 helper 仅转发已入上下文的来源，不另存加载账本；直接 AGENTS 不冒充 Claude 事件，当前 native parser 没提供的 include/glob/compact 原因不编造。

S-12 配套登记（#1776 r15）：`packages/schema/test/mcp.test.ts` 的 transport round-trip 反例和 `packages/client/src/promise/generated/types.ts` 两处由 schema 生成的可选 transport 字段随同原 S-12 权威登记。基线 1db6a3bbf5 不含这两处，提交 513e35a7c6 / 27595818cb 属本车道；r15 修正登记遗漏，不更改生成物、断言、协议值或守卫算法。它们是已批准 RemoteConfig 的配套 artifact/proof，不增加 runtime 接管点。

S-07 依据 design v3.1 §6 与 r17 orchestrator ruling：既有 MCP index/client 接管的窄增量持有匹配 HTTP/SSE 的 Session 连接，复用 McpConnection 的创建、认证、fetch、重连与 stop；stdio 保持 Location 连接，从真实在途调用冻结归属至 Result，跨会话歧义只诊断并保留 native Form。同一 Location 反向回调把 SessionEnd 释放交回该 MCP authority；native archive/delete 与 Location scope 关闭沿同一生命周期收尾。L0 无 inbound elicitation/连接归属口，L1/L2 仍改同一点并增加同步入口；无新增上游 runtime 文件接管，登记 `plugin-hook-elicitation` 与原 MCP test proof。

### #1776 S-10 / S-11 输出样式与插件默认主助手

依据 DESIGN-local-plugin-install v3.4 §4.14/§6/§10 与 #1776 片 8 派发：S-10 的精确新 L3 只有 `packages/core/src/session/model-request.ts` baseTranscript 的 fallback 段，在 engine 私下调用 `SessionSystemPrompt.make` 时加 `metadata.codepuppyRole="default-coding"`；有 `agent.system` 的分支、Agent.Info、schema 与 ConfigAgent 都不动。L0 拿不到这段的来源，按文字猜会误删；L1/L2 要为同一行另建源码/产物变换，故沿 ADR-029 选这一处 L3。ext 自有注入沿 P-34 用 L0：只替换 applyPromptTakeover 实际写入、agent 与整段字节都相同的 prompt。登记 `plugin-output-style`；north-star 只加这个单文件。S-11 为 L0（`AgentEditor.default` 与既有新会话选择），登记 `plugin-default-settings`，没有新增接管。判据是 ext 原 host 文件的两条具名旅程，撤掉标记或默认设置即红。
