---
id: PLAN-desktop-execution-feedback
title: 桌面执行反馈与结果恢复 实施计划
summary: 按 R1、R2、M、T、H 五段及跨段取证，实现 AC-01～AC-14：本机运行的原运行核实与安全收尾、运行结果与计数、首发与停止、读看位置与历史安装、定制中心检索与连接测试。
kind: plan
status: active
spec: SPEC-desktop-execution-feedback
design: DESIGN-desktop-execution-feedback
owners: [owner]
last_reviewed: 2026-12-16
---

# PLAN-desktop-execution-feedback｜桌面执行反馈与结果恢复 实施计划

依据：[SPEC v1](spec.md)（行为基线 `21f5f6d17c`）；技术设计以编排器冻结的候选为准（SHA256 `dfbf38e68f40…`，路径见派发书；入库后为同目录 `design.md`，下文 `设计 §x` 均指它）；样张 [`frames.html`](../../design/2026-12-16-execution-feedback/frames.html) @ `f5d585758b`（`#runs` `#result` `#conversation` `#connections`）与 [页面设计地图增量](../../design/PAGE-MAP.md#2026-12-16-执行反馈增量)。仓库 alpha-code，分支 `codex/qa16-reliability`，基于 `ecaa3ed993`。本计划不复述设计决策，只给文件、顺序、风险与证明。下文 `ui/` 代表 `packages/ui-mac/src/`，`tc/` 代表 `packages/ui-mac/test-component/`。

## 切片边界（所有段共用）

按 R1 → R2 → M → T → H 顺序实施，每段完成并提交后下一段在其上继续；X 段在 H 之后。同一文件被两段触及时只改各自区域，后到的一段在前一段提交上合入。

| 共享面 | 所有段 | 其它段只做什么 |
| --- | --- | --- |
| `ui/shared/automation-types.ts`（`AutomationRunRecord` 加 `runId`、`unconfirmed`、`stage`、`LocalRunAssociation`；`AutomationEvent` 带 runId 的记录更新） | R1 | R2 只读消费 |
| `ui/main/automation-scheduler.ts`、`ui/main/automation-ipc.ts`、preload 的 `automations-*` 通道（stop 改收 `taskId,runId`；按 runId 只读补核） | R1 | R2 只调用 |
| `ui/renderer/services/engine-events.ts` | R1 改通知归属投影（idle 锚 → 原用户输入的 `codepuppyAutomationRunId`，设计 §4.1 系统通知段）；M 改停止与终态归属（设计 §4.3 末段） | 两段区域不重叠，M 在 R1 提交后合入 |
| `ui/renderer/index.tsx` | R2 改预览路由到原会话（设计 §4.2 第 2 条）；M 改草稿交接（设计 §4.3 第 3 条） | M 在 R2 之后 |
| `ui/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts`、`ui/renderer/features/preview/file-request.ts`、`codepuppy-session-workspace.tsx` 的预览取用 | R2 | T 的文件页签只消费既有去重与新 `session` scope，不改解析 |
| `ui/renderer/codepuppy-ui/codepuppy-composer.tsx`、`stores/tabs.tsx`、`services/engine-client.ts` | M | T 的「修改后再试」只用既有聚焦通道；若必须改 composer，记偏离并在 M 之后合入 |
| `ui/renderer/codepuppy-ui/session-timeline/timeline-model.ts` | T（空回合、回合故障、安装 part 投影） | H 不改 |
| `ui/main/ext-ipc.ts`、`plugin-sources.ts`、`package-mcp-activation.ts`、`extension-hub.tsx`、`installed-package-detail.tsx` | H | T 的历史安装卡只读 Hub 当前连接投影 |
| 子进程用例宿主表（`ui/main/engine-cases.test.ts`、`ui/main/subprocess-cases.test.ts`、`ui/renderer/subprocess-cases.test.ts` 的 `pass` 计数） | 新增用例的那一段 | 机械同步，随用例同一提交 |

通用验证（每段收尾一次，不重复）：改动用例迭代 → 每步跑本步改的测试文件全文 → 返回前 `affected-tests --list` 与 `affected-tests run`、`bun run --cwd packages/ui-mac typecheck`、`bin/check --static`。不跑全包、`gate run` 或其它 `bin/check` 模式。

## R1 本机运行的原运行核实、停止与通知（AC-01、AC-02）

- 依据：SPEC v1 AC-01、AC-02（BR-01、BR-02）；设计 §4.1（原运行、受理与启动边界、暂存会话边界、停止/超时/槽位、系统通知）、§4.6 第 1、2 行、§5。
- 核对：`3ce6358cb9` · 编排器 Codex GPT-6 · 通过。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `ui/shared/automation-types.ts` | 运行记录与事件加原运行身份、`unconfirmed` 与观察阶段、关联（设计 §4.1 的类型）；终态枚举不变 |
| `ui/main/codepuppy-automations.ts` | 任务历史原位持久化待确认与关联；按 runId 串行合并，不回退已知终态、不重复追加 |
| `ui/main/automation-scheduler.ts` | 取槽时分配 runId；暂存 POST（`queue` + `resume:false` + 运行元数据）→ 已证暂存后 PATCH 改 `steer`；停止/预算前后分支（PATCH 前直接放槽；PATCH 后 DELETE + 精确读取，已送达则 interrupt 并等静止）；回执丢失或等待断开记 `unconfirmed`，同连接恢复与启动时按原 ID 补核与清理暂存项；目录资格取启用任务 ∪ 仍有运行责任；系统通知只在确认终态的那一次转换发出 |
| `ui/main/engine-session-turn.ts` | 拆出「暂存 / 激活 / 等待 / 读结果」各步供调度器分别调用与归类阶段；一句话解析的临时会话保留原发法 |
| `ui/main/automation-ipc.ts`、preload `automations-*` | `automations-stop` 收 `taskId,runId`；新增按 runId 只读补核（供「重新查看」）；记录更新事件带 runId；不向 renderer 给暂存会话的可编辑目标 |
| `ui/main/codepuppy-unattended.ts`、`ui/main/process-fence-workspaces.ts` | 无人值守登记与围栏目录资格按 run 保有到清理结束（仅在调度器传入的集合语义需要时改） |
| `ui/main/codepuppy-workdir.ts` | 运行目录用调度器分配的 runId（替换现有按时间拼的 ID） |
| `ui/renderer/services/engine-events.ts`、`ui/renderer/shell/notifications.ts`、`ui/renderer/shell/root.tsx` | 通用完成/错误提醒排除属于自动化原输入的回合；无可信终态锚或精确输入时不通知完成 |

### 顺序
1. 类型与任务存储：待确认记录、关联、按 runId 合并。跑 `ui/main/automation-ipc-delete.cases.ts`（经 `ui/main/subprocess-cases.test.ts`）确认存储读写未回归。
2. 调度器受理边界：暂存 → 激活、runId 贯穿目录与历史、`engine-session-turn.ts` 拆步。跑 `ui/main/engine-session-turn.test.ts` 与 `ui/main/unattended-run.engine.cases.ts`（经 `ui/main/engine-cases.test.ts`），新增「暂存不执行、激活后执行」用例。
3. 停止、预算与放槽：stop IPC 换形、PATCH 前后两支、204 已送达、主引擎换代、下一项按 FIFO 继续、围栏与登记保有。同上两个文件新增用例。
4. 失联与补核：回执丢失/等待断开/结果暂读不到 → 待确认；重连、启动、「重新查看」按原 ID 补核；暂存遗留只读 + 取消。同上新增用例。
5. 通知：主进程系统通知去重；renderer 通用提醒归属。跑 `tc/app-shell.cases.ts`（经 `ui/renderer/subprocess-cases.test.ts`）与 `ui/renderer/services/engine-sync.test.ts`。
6. 段收尾：通用验证；同步 `engine-cases.test.ts` 的 `pass` 计数。

### 风险
- 引擎 inbox 端口语义（PATCH 不重建已删项、DELETE 的 204 可能已送达）是放槽正确性的前提：步骤 2、3 只在真引擎用例里断言，不用桩；任一前提被推翻即返回 `BLOCKED: design — §4.1`。
- 暂存阶段被其它入口唤醒（设计 §4.6 第 1 行列出的接缝）：步骤 4 加打开结果、切会话、重载三条否定用例；出现额外唤醒即返回设计。
- `unattended-run.engine.cases.ts` 慢（90 s 单例上限）：新增用例只放受理、停止、失联三组必要分支，失联用宿主 fetch 层注入（丢回执、断等待），不加重复计时用例。
- 旧记录无 runId：按设计 §4.1 保留原资料与入口，不迁移、不补写。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 | `ui/main/unattended-run.engine.cases.ts` 新用例：自然触发与立即运行各自在丢回执、等待断开、结果暂读不到时记 `unconfirmed`；补核后同一 runId 原位更新为实际终态；核实期间引擎只有原 prompt；「重新运行」新开 runId | integration（真引擎宿主 `engine-cases.test.ts`）：受影响 PR 与夜间 | 去掉待确认分支即记成 failed；补核去重缺失则出现第二条记录或第二次 prompt |
| AC-01 | 同文件：系统通知用 electron `Notification` 桩计数，待确认 0 次，确认后 1 次，再读回仍 1 次；`tc/app-shell.cases.ts` 新用例：切档已提交、取消先于送达的空闲事件不触发通用完成提醒 | integration | 通知挂在每次读回或空闲事件上时计数 > 1 或空转换误报完成 |
| AC-02 | `ui/main/unattended-run.engine.cases.ts` 新用例：未受理/已受理 × 受理前后停止 × 预算到达；PATCH 前停止后迟到 POST 不执行且槽已放；PATCH 后停止走 DELETE + 精确读，已送达则 interrupt 并静止；下一任务在原执行结算后开始；手动停止 0 次系统通知；已完成运行保留结局与产出 | integration：受影响 PR 与夜间 | 去掉 PATCH 前门控则迟到请求开始执行；凭 204 放槽则两次执行重叠 |

### 偏离记录
- 2026-12-16 · AC-04 的计数领域函数 `runStats`（`ui/renderer/features/automations/automation-plan.ts`）与其用例 `automation-plan.fast.test.ts` 由 R1 交付，原计划在 R2 · 实施派发把「计数领域事实」划给 R1；R2 只做展示 · 本提交。
- 2026-12-16 · 调度器行为用例落在既有假引擎宿主 `ui/main/moderation-automation.cases.ts`（经 `ui/main/subprocess-cases.test.ts`，生产调度器 + 按真实收件箱语义的假客户端），引擎停启前提落在既有真引擎宿主 `ui/main/engine-session-turn.cases.ts`（经 `engine-session-turn.test.ts`）；`unattended-run.engine.cases.ts` 只同步停止调用签名。原因：同样走生产入口，故障注入可确定且快一个数量级 · 本提交。
- 2026-12-16 · 既有消费点最小接线：`automation-detail.tsx` 停止带 runId、在跑那一次不在历史重复、`unconfirmed` 写「结果待确认」；`automations-sidebar.tsx` 待确认为 pending。展示设计仍归 R2 · 本提交。
- 2026-12-16 · 通用提醒归属的判据落在 `ui/renderer/services/engine-sync.test.ts`（真原生客户端 + 生产投影器 + 生产 `remindsFor`，覆盖人工回合、自动化回合与其合成回流、取消先于送达的空结算、自动化失败）与 `ui/renderer/shell/routes.test.ts`，不改 `tc/app-shell.cases.ts`；`root.tsx` 无需改动（它只调 `remindsFor`）。原因：归属在投影里算，在这里能同时看到终态事件 ID、idle 锚与原输入元数据 · 本提交。
- 2026-12-16 · §4.6 RUN 首个运输断点的观测点由 R1 在调度器内加（`automation: run step / stage / settled` 三类结构日志，同 runId 关联路由、起止、应答是否已到、归类原因与枚举结论），判据在 `moderation-automation.cases.ts` · 本提交。
- 2026-12-16 · R1 审计修正（Codex 审计 `3ce6358cb9..36a495b8e6` 的 #1–#3、#5–#9；#4 由 R2 `f8ddf3ac1d` 的 `originalTurnDesc` 交付，R1 不重复）：界面投影 `rendererRunRecord` / `rendererTask` 放在 `ui/shared/automation-types.ts`，由 main 的清单、补核回执与 `run-finished` 共用；唤起后改为只凭确切原项状态监管运行位；补核按退避自动重试（测试接缝 `setRecheckRetryForTests`）；停止意图随关联落盘，缺证时记待确认。判据分别在 `automation-ipc-delete.cases.ts`、`automation-cloud-refusal.test.ts`（迟到受理后打开原行）、`moderation-automation.cases.ts`，以及真引擎 `engine-session-turn.cases.ts`（切档没生效时 wait 立刻返回、不结算）。两条旧用例原先写的是被审计判错的行为（换代即失败、停止收尾读不到即定案），已按审计改写 · `cae12ca08a`、`78789d2b87`。
- 2026-12-16 · 为按原快照写回与写盘结果（#5、#6）新增 `ui/main/automation-run-records.ts`，记录构造从调度器移入，调度器回到 800 行以下；`ui/main/codepuppy-workdir.ts` 加只读 `readRunFile`；`recordAutomationRun` 返回 `written`。`ui/main` 目录合计仍高于棘轮基线，基线未改 · `78789d2b87`。
- 2026-12-16 · #7、#9：`AutomationRunRecord` 加 `observed`（最近一次故障的阶段与时间，结算后保留）；RUN 步骤日志的 `responded` 改为 `headers: arrived | none`，由 `observedFetch` 在请求边界记录，不再从 Transport 推断；`waitAutomationTurn` 的 `onStage` 改为逐请求的 `step`，新增路由 `cloud.runs`、`session.job.list`，每步带阶段与轮次 · `d583857e81`。
- 2026-12-16 · #8：终态提醒归属在锚前读不到输入时逐页读取（`engine-events.ts` 的 `settledOwner`）。`engine-sync.test.ts` 的假引擎改为新的在前、按 limit/cursor 分页，不带 limit 或按 asc 读时行为不变。交互发送与 `recentMessages` 未改 · `b4e1f4c47f`。
- 2026-12-17 · 与 R2 同次结果读取（原回合止于下一条人工输入）合并后，真引擎 `unattended-run.engine.cases.ts` 的「AC-06 消息插话」超时。原因是人工插话落在原回合执行中，原输入与插话之间没有空闲结算，读取恒为未结算，调度器对已送达的原输入一直占着运行位，后面的运行全部排在它后面。现改为：已送达且回合静止却连续 3 轮读不到结算 ⇒ 记待确认并让出运行位，由后台补核按原 ID 读；停止收尾同样设上限。`moderation-automation.cases.ts` 的假引擎新建会话时清掉同 ID 的旧消息，并新增让出与补核结清的用例。合并 R2 的读取后，真引擎宿主 20/20、moderation 宿主 44/44；插话之后原运行该怎么结算由 R2 的读取决定 · `3d9d6ce713`。

## R2 运行结果、计数、任务选择与时间（AC-03、AC-04、AC-09、AC-13 运行入口）

- 依据：SPEC v1 AC-03、AC-04、AC-09、AC-13（BR-03、BR-04、BR-09、BR-12）；设计 §4.1 末段（统计）、§4.2 第 1～4 条；样张 `#runs` `#result`。依赖 R1 的记录类型与补核 IPC。
- 核对：`3ce6358cb9` · 编排器 Codex GPT-6 · 通过。交接：R1 原作者（`1e2e4d8d26`）只续做通知隔离与校验；本段由独立实施 lane 在 `1e2e4d8d26` 上接手，直接消费 R1 的记录类型、`automations-stop/recheck` 与 `runStats`。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `ui/renderer/features/automations/automation-detail.tsx`、`automation-plan-rows.tsx`、`automations-page.css` | 运行表固定可键盘打开的「查看结果」；详情直接显示同次回复与已核实文件，按来源打开文件/原会话/目录；「重新查看」调 R1 补核，「重新运行」走既有立即运行；待确认与失败运行显示阶段、UTC 时间、参考号；暂存会话无可进入动作 |
| `ui/renderer/features/automations/automation-plan.ts` | 统计：进行中、待确认、已结束分开；跳过单列且不进成功分母；停止进尝试分母；平均成功用时只取有时长的成功 |
| `ui/main/engine-session-turn.ts`（读结果部分）、`ui/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts`、必要时 `session-timeline/cards/tool-card-model.ts` | 从原 promptId 分页到下一条人工输入边界读同次回复与写入回执；候选解析认已完成的 `edit` 与 `apply_patch` 的 `update`，排除删除、正文猜路径与后续人工轮 |
| `ui/renderer/features/preview/file-request.ts`、`codepuppy-session-workspace.tsx`、`ui/renderer/index.tsx`（预览路由） | `PreviewRequest` 加可选 `session` scope，只允许匹配的原会话右栏取用；无对应页签时经既有 `startChat(directory)` 建一次承载 |
| `ui/renderer/automations/automation-state.ts` | `resolveAutomationView` 用左栏同一筛选，零项筛选不回退到筛选外任务；操作对象取已解析对象 |
| `ui/shared/automation-nl.ts`、`ui/renderer/features/automations/automation-new.tsx` | 解析区分无时刻、合法时刻、`invalid-time` 片段（UTF-16 偏移）；表单就地标出无效片段，修正后显示并保存实际计划；不回落 09:00 或 LLM |

### 顺序
1. NL 与选择：`automation-nl.ts`、`automation-state.ts`、`automation-new.tsx`。跑 `ui/shared/automation-nl.test.ts`；新建模块同名的 `ui/renderer/automations/automation-state.fast.test.ts` 放 `resolveAutomationView` 用例。
2. 统计：`automation-plan.ts`；新建模块同名 `ui/renderer/features/automations/automation-plan.fast.test.ts`。
3. 同次结果读取与文件候选：跑 `ui/main/engine-session-turn.test.ts`、`ui/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.test.ts`、`session-timeline/cards/tool-card-model.test.ts`（若改）。
4. 预览请求绑定原会话：跑 `ui/renderer/features/preview/file-request.test.ts`、`ui/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.test.ts`、`tc/automation-run-route.cases.ts`。
5. 详情与运行表 UI（按样张 `#runs` `#result`，复用设计系统组件与 `tabular-nums`）：跑 `ui/renderer/automations/automations-page.browser.test.ts`（浏览器组 `--parallel=1`）。
6. 段收尾：通用验证；同步宿主表计数。

### 风险
- `local-artifacts.ts` 被文件页签共用：只扩候选解析，不改去重键；`local-artifacts.test.ts` 的既有去重用例保持不变以防 T 段回归。
- 历史记录无 promptId：只在 typed target 与持久事实唯一时界定，否则保留已知入口（设计 §4.2 第 1 条），不做推测归属。
- 新任务存储字段为 R1 产物：R2 不改其形状，缺字段时返回 `SEAM-CHANGE-NEEDED`。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-03 | `local-artifacts.test.ts` 新用例：同次 `edit`/`apply_patch update` 计入，删除与后续人工轮写入不计入；`engine-session-turn.test.ts`：读结果止于下一条人工输入 | integration：受影响 PR 与夜间 | 去掉边界即把人工追问的文件归到原运行；不认 update 则漏掉同次修改 |
| AC-03 | `file-request.test.ts`：绑定会话的请求不被其它会话取走；`tc/automation-run-route.cases.ts`：详情打开文件进入原会话右栏、无页签时建一次承载、暂存会话无入口 | integration | 无 scope 时当前其它会话会抢走预览 |
| AC-03 | `automations-page.browser.test.ts`：窄窗、三栏、大字号下时间/状态/「查看结果」可见且无横滚；长摘要行可打开 | integration（浏览器组） | 布局回归时元素越界或需横滚 |
| AC-04 | `automation-plan.fast.test.ts`：六类状态混合的计数、分母与平均用时；补核只改原记录后重算 | fast：受影响 PR 与夜间 | 跳过进分母或待确认计为失败即断言不等 |
| AC-09 | `automation-nl.test.ts`：「每个工作日 02:17」「每天下午 3 点 15 分」保留时刻，「每天 25:61」给出无效片段偏移，省略时刻用原默认；`automation-state.fast.test.ts`：零项筛选不显示筛选外任务；`automations-page.browser.test.ts` 新建表单修正后保存值等于画面值 | fast + integration | 越界折成 09:00 或详情回退到筛选外任务即失败 |
| AC-13（运行） | `automations-page.browser.test.ts`：失败/待确认运行显示阶段、时间、参考号，有确实关联才给会话/交付入口 | integration | 无关联时出现跳转或阶段缺失即失败 |

### 偏离记录
- 2026-12-16 · 同次结果的原回合界定与回复提取放在新模块 `ui/renderer/features/automations/run-result.ts`（用例 `run-result.fast.test.ts`），文件仍由 `readLocalArtifacts` 扫描：其加 `writes`（`created` | `created-or-updated`）与 `root`（只扫根会话原回合）两个参数，文件页签缺省不变。原因：既有用例钉住文件页签不认编辑已有文件，改成全局认会改变「本次产出」· 本提交。
- 2026-12-16 · `resolveAutomationView` 增 `{ kind: "empty" }`（当前筛选下零项且不是「全部 + 一条都没有」）；主区 `automations-page.tsx` 按样张 `#runs` 云端空筛选给空态 · 本提交。
- 2026-12-16 · 同次结果在 renderer 读：`automation-state.ts` 加 `registerAutomationSessionReader`，外壳 `index.tsx` 用既有 `server.lookup(...).session.messages` 登记；main 不引 renderer 扫描（四层模块图），也不新增 IPC。结果抽屉为新文件 `features/automations/automation-run-sheet.tsx`（设计系统 `Sheet`/`KeyValueCard`/`CollapsibleGroup`/`DirectoryRow`）· 本提交。
- 2026-12-16 · 正在跑的那一次不给「打开会话」：按设计 §4.2「沿用活跃行没有可进入会话动作的现状」，样张 `#runs` 活跃行菜单里的「打开会话」未实现；设计优先于样张。样张菜单项的副标题（`sub`）设计系统 `MenuEntry` 无此字段，未加 · 本提交。
- 2026-12-16 · `PreviewRequest` 的 `session` scope 由会话页 `takePreview(directory, {serverKey, sessionID})` 取用；未建 `test-component/automation-run-route.cases.ts`：路由半场由 `automation-cloud-refusal.test.ts` 的真实点击用例（查看结果 → 抽屉 → 点文件 → 先记工作区、再按原会话绑定预览、打开原会话；别的会话取不走）与 `file-request.test.ts` 承担；无页签时由既有会话打开路径建页签，没有另走 `startChat` · 本提交。
- 2026-12-16 · 机械同步：`scripts/project-writable-navigation.tsv` 的 R5 引用随「查看结果/更多操作」与抽屉动作移位（`onClick` → `rowMenu` + `actions` ×3），类别仍为 `reference:R5`；`automation-cloud-refusal.test.ts` 的运行中夹具补 `activeRun`（R1 起停止按原 runId，旧夹具无 runId 时停止不会发出）· 本提交。
- 2026-12-16 · 原回合边界不含会话里的 shell 命令：上一提交把 v2 `shell` 消息算作人工输入，会让无人值守 AC-06（shell 不接管在册运行）的运行结局读成待确认；main `engine-session-turn.ts` 与 renderer `run-result.ts` 改为同一条规则（renderer 按 `services/engine-shapes.ts` 的 `${id}:assistant` 投影识别 shell），各加一条用例 · 本提交。
- 2026-12-16 · 第二轮（Codex 审计 M1～M6、m7、m8，编排器全部接受）：
  - 原输入不在原会话里（被编辑重发移走或删除）一律待确认，main `readAutomationTurnResult` 不再回落读最新一页；renderer `readRunResult` 返回 `{ found: false }`，抽屉明说「原会话里已找不到这次运行的原输入」，不拿之后的内容代替。真引擎用例：原回合在第二页且之后一轮失败、原输入被编辑移走且之后一轮失败（R1 审计第 4 条一并收口）。
  - 子会话只扫原回合里有完整起止时间的那次子代理调用期间的工具记录（`local-artifacts.ts` 的 `submissionsOf`/`withinWindows`），人工追问续用同一子会话的写入不归属；调用没结束不归属。子会话读失败只计入 `unread`，根回复与其他已核实文件照常显示；根会话读失败仍整体失败。读失败提示只在保存摘要是成功结局时引用它，不把原始错误文本当摘要。
  - 运行所在目录取 `association.directory`，没有时取原会话持久的 `directory`（`AutomationSessionReader.directory` 用既有 `session.get`），不用任务当前的项目；都读不到时提示、不打开。上一条「未建 `automation-run-route.cases.ts`」作废：同名文件已归 #1951（路由交接），本轮另建 `test-component/automation-run-preview.cases.ts`，挂真会话页证明绑定原会话与原目录的预览被原会话右栏取用、别的会话或别的目录取不走；登记在 `subprocess-cases.test.ts`，`.gate-tests` 的宿主读取表补这一项。
  - 「在访达中显示」只认 `<运行目录>/.codepuppy/runs/<runId>`（云端用 `jobId`），且须与记录的 `runDir` 一致，经既有 `workspaceFile.reveal`（安全相对路径、包含、拒绝链接、真实路径复核）定位其中的 `status.json` / `artifacts.json`；待确认、暂存的记录不带关联时拿任务项目当候选根，同样须与 `runDir` 逐字一致；失败、搬走或路径不符都提示，不加 IPC。
  - 「重新查看」的提示跟着最新的同一 runId 记录：手动补核仍待确认、随后后台补核结算了，只说已结算。
  - 多日的自定义周期（分钟、小时各一个值，如「每周一和周四」）日子照原周期，「几点」单列可改；越界时刻时「几点」留空待选，保存 `分 时 原日子`（`automation-plan.ts` 的 `planHasTime`）。
  - 运行表在容器宽 ≤360px（约 960px 窗口放大到 160% 且左栏开着）时单元格可换行，列宽 30/30/40，更多按钮可换到下一行。浏览器场景加 `?runs=mixed`（a1 共 13 次混合状态、补核桩），任务清单桩每次返回拷贝；默认场景不变。
  - 测试替身：`moderation-automation.cases.ts` 的假引擎在用例之间复用会话号却不清旧送达，`message.list` 会拿上一个用例的原输入 id；以前靠回落最新一页掩盖，现在新建会话时去掉同号的旧送达（真实引擎里新会话没有消息），用例断言不变。
  - 机械同步：`project-writable-navigation.tsv` 的 R5 引用随打开路径收拢为 `openRun` + `actions` 各一处。
  - 依赖：R1 拥有 `main/automation-scheduler.ts` 与 `codepuppy-workdir.ts`，本轮未改；运行目录与 `runDir` 以它写下的记录为准。会话页取预览的真实路径沿用 M 段现有发送/页签代码，本轮未改。

## M 首发、生成中提交与停止归属（AC-05、AC-06，含设计 §4.6 SEND 与性能分段）

- 依据：SPEC v1 AC-05、AC-06（BR-05、BR-06）；设计 §4.3、§4.6 第 4、5 行；样张 `#conversation`。依赖 R1（`engine-events.ts` 通知区）与 R2（`index.tsx` 预览区）已合入。
- 核对：IMPLEMENT — 3ce6358cb9 • orchestrator Codex GPT-6 • 通过。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `ui/renderer/services/engine-client.ts` | 新会话预分配 `SessionID` 并透传 `POST /api/session` 的 id；精确 `session.get` 与 `GET /api/session/:id/message/:messageID` 对账；拒绝与未知分开；停止保持 `session.interrupt` 默认语义 |
| `ui/renderer/codepuppy-ui/codepuppy-composer.tsx`、`pending-sends.ts` | 提交时绑定服务器、目录、提交身份、客户端消息 ID、载荷与投递值；回执缺失时待核实，已受理只读，明确拒绝走既有可编辑恢复与同提交重试 |
| `ui/renderer/codepuppy-ui/CodePuppyHome.tsx`、`codepuppy-new-session.tsx`、`launch-draft-handoff.ts`、`new-session-draft-stash.ts` | 首页与草稿页按钮/回车共用提交；草稿所有者在重挂后恢复同一次提交 |
| `ui/renderer/index.tsx`（草稿交接）、`ui/renderer/stores/tabs.tsx`、`ui/renderer/shell/root.tsx`（交接相关） | 确认受理后的单次可见交接：目标路由、目录、页签替换、输入清理串接；新页面就绪前不清暂存、不把目录置空 |
| `ui/renderer/features/session-dock/inbox-queue.ts`、`session-workspace/session-composer-dock.tsx` | 待送只在排队条，送达后只在时间线，乐观气泡按同 ID 让位；显式立即发送沿用既有改档 + `interrupt({resume:true})` |
| `ui/renderer/services/engine-events.ts`（停止与终态区）、`session-workspace/user-stopped-turns.ts` | 停止请求归原回合：点击即「正在停止」，回执与结算分别折叠；确定失败恢复控件；迟到旧状态不把已终止回合改回生成中 |
| `ui/main/startup-timeline.ts` 或既有结构日志点 | 设计 §4.6 SEND 分支与性能分段的脱敏记点（阶段、时间、关联值、代次、状态码、枚举因子） |

### 顺序
1. 会话 ID 预分配与精确对账：`engine-client.ts`。跑 `ui/renderer/services/engine-sync.test.ts`、`ui/renderer/engine-connection.test.ts`。
2. 首发提交身份与草稿恢复：composer、`pending-sends.ts`、首页/草稿页、草稿暂存。跑 `ui/renderer/codepuppy-ui/composer-draft-persist.fast.test.ts`、`tc/new-session-workspace.cases.ts`（四种情形 × 按钮/键盘）。
3. 交接：`index.tsx`、`tabs.tsx`、`root.tsx`。跑 `tc/new-session-workspace.cases.ts`、`tc/use-projects.cases.ts`、`ui/renderer/reload-place.test.ts`。
4. 生成中提交与停止：`inbox-queue.ts`、dock、`engine-events.ts`、`user-stopped-turns.ts`。跑 `ui/renderer/features/session-dock/inbox-queue.test.ts`、`ui/renderer/services/engine-sync.test.ts`、`tc/session-second-send.cases.ts`、`tc/session-mounted-slots.cases.ts`。
5. SEND/性能记点：只加记点，不改行为；跑 `ui/main/renderer-diagnostic-redaction.test.ts` 确认脱敏。
6. 段收尾：通用验证；同步宿主表计数。

### 风险
- 首发重挂的首因未锁定（设计 §4.6 SEND 行）：步骤 2、3 的用例分别覆盖「受理先到、路由未提交」与「读取缺席」两支，不按单一假设修。
- 乐观气泡与持久消息双显：只按同一客户端消息 ID 认领，`inbox-queue.test.ts` 的既有去重用例保留。
- composer 文件大（2700 行）：只改提交与恢复路径，不顺手重构。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-05 | `tc/new-session-workspace.cases.ts` 新用例：首页与草稿页 × 按钮/回车 × 正常但会话晚可见 / 已受理回执丢失 / 暂不可核实后重入 / 明确未受理；断言进入原对话且只有一条该消息，暂不确定时文本与投递方式仍属原提交，未受理时草稿与选择可恢复并可重试 | integration（`ui/renderer/subprocess-cases.test.ts` 宿主）：受影响 PR 与夜间 | 无 ID 预分配时回执丢失会建第二个会话；无精确对账时以缺席判失败并清草稿 |
| AC-06 | `inbox-queue.test.ts`：同 ID 待送与送达只显示一次；`engine-sync.test.ts`：中断后迟到状态不回到生成中、下一条可发送；`tc/session-second-send.cases.ts`：继续发送、切走切回、立即发送各只处理一次；`tc/session-mounted-slots.cases.ts`：点击停止即「正在停止」、失败后控件恢复 | integration | 去掉同 ID 让位即双显；迟到事件覆盖终态即回合重新显示生成中 |
| §4.6 SEND/性能 | 一次性：按 X 段记录脱敏日志片段（命令 + 输出） | one-time | 不适用（取证，不是行为） |

### 偏离记录
- `ui/renderer/sidebar/use-projects.ts`（同一调用链）：`startChat` 透传预铸会话 id，建会话回执丢失时按 id 精确读回；原表未列。
- `packages/ui-mac/test-component/fake-engine.fixture.ts`：共享假引擎补 2.x 按 id 读消息的接口，精确对账在各真组件用例里可用。
- `ui/renderer/services/engine-shapes.ts`：时间线不再投影排队项后删去无人调用的 `toQueued`。
- `ui/renderer/i18n/{zh,en}.ts`：新增「正在停止」文案；`ui/preload/types.ts`：登记五个 SEND／回合记点名（编排器已批的计划观察）；r2 再加 `renderer.turn.accepted`、`delivered`、`step` 三个，共八个。
- 未改：`stores/tabs.tsx`、`shell/root.tsx`、`user-stopped-turns.ts`、`ui/main/startup-timeline.ts`（r2 的记点用例只导入它的校验器原样重放）。交接顺序在 `index.tsx` 以同批次换路由与页签，目录先记给新会话由首页／草稿页两处负责。
- `index.tsx` 的批次顺序没有可挂 `ChatMain` 的现成用例；由「交接那一刻目录已知」的四格用例（撤掉即红）覆盖其直接后果。
- 3D-2「移除后立刻重读」单跑通过，但在负载下的 affected 运行里等读回超时复现；`inbox-queue.ts` 的移除改为引擎确认撤回（204）即移行，旧单测「只靠撤回事件移行」随之改写，失败仍不乐观删行。
- r2（Codex R1 审查 5 Major + 1 Minor，`ba46d1b651`..HEAD）：
  - #1、#2（`ba46d1b651`）：新增 `codepuppy-ui/first-send-launch.ts`（同一调用链），首发的提交关联、按下时内容与当前状态按 draftId 归草稿所有者，输入框重挂原文与附件取回；回执丢失先按原会话、原 messageID 只读核实，读不到显示待核实而不报发送失败；`i18n/{zh,en}.ts` 加核实文案。`new-session-workspace` AC-05 用例重写。
  - #3、#4（`56fca01ab0`）：改了原「未改」里的 `pending-sends.ts` 与 `session-composer-dock.tsx`——停靠区显示着的排队项让时间线同 id 乐观气泡让位，撤回时一并撤下；`engine-events.ts` 回合结束随帧读取失败只记日志，照样结算空闲与停止。
  - #5（`0fc575f450`）：`engine-events.ts` 受理、送达、模型步骤、第一输出、结算都带提交的 messageID 与引擎事件时间 `eventAt`（渲染时点仍是 `rendererNow`），工具先行也记第一输出。证明放在 `tc/session-mounted-slots.cases.ts`（真 composer 发送 + 假引擎 + preload 桥，记点原样过 main 的 IPC 校验），不在 `engine-sync.test.ts`：那里没有 preload 桥，按下记点也不在投影层。场景的入队帧补上引擎恒带的 `created`。本条是行为证据，不替代 X 段对真机的一次性取证。
  - #6（`67be5be027`）：`sidebar/use-projects.ts` 的复制对话先读收件箱再读消息页、按 id 去重；`engine-client.ts` 的共享消息读保持只给已送达的。
  - 宿主表计数：`new-session-workspace` 81、`session-mounted-slots` 24、`use-projects` 21。

## T 读看位置、文件位置、历史安装与搜索焦点（AC-07、AC-08、AC-10、AC-14、AC-13 回合入口）

- 依据：SPEC v1 AC-07、AC-08、AC-10、AC-14、AC-13（BR-07、BR-08、BR-10、BR-12）；设计 §4.2 第 4 条（回合故障）、§4.4、§4.5 第 1 条；样张 `#conversation`。依赖 R2 的 `local-artifacts.ts` 与预览 `session` scope、M 的 composer 不再变动。
- 核对：IMPLEMENT — 3ce6358cb9 • orchestrator Codex GPT-6 • 通过。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `ui/renderer/codepuppy-ui/session-timeline/session-timeline.css`、`session-timeline-view.tsx`、`session-timeline.tsx` | 空回合参与正常布局与命中，提示随所属回合移动；宽代码与表格在各自容器内横滚，正文不横移；「修改后再试」绑定所在行并用既有聚焦通道回到本会话输入框，不调用先 revert 的编辑重发 |
| `ui/renderer/codepuppy-ui/session-timeline/timeline-model.ts` | 回合故障优先用已知结构错误；安装 part 保留持久 stage，终态按当次回执，缺终态为未确认 |
| `ui/renderer/codepuppy-ui/session-timeline/cards/hub-install-card.tsx` | 历史结局与当前连接分开显示；当前连接读 Hub 类型化投影，不覆盖安装终态 |
| `ui/renderer/codepuppy-ui/session-workspace/session-workspace-shell.tsx`、`ui/renderer/features/preview/files-panel.tsx` | 文件筛选、产出范围、相对目录按服务器/目录/会话键存于高于页签内容的 rail 状态；标题/状态变化只更新数据，预览往返与切回会话恢复 |
| `ui/renderer/features/command-palette/command-palette.tsx`、`ui/renderer/shell/app-shell.tsx` | 打开时焦点直接给 combobox，关闭还原原焦点，回车交结果导航 |

### 顺序
1. 时间线空回合与宽内容：跑 `session-timeline/session-timeline.test.ts`、`tc/session-preview-surfaces.cases.ts`。
2. 「修改后再试」聚焦：跑 `tc/session-mounted-slots.cases.ts`。
3. 回合故障与安装 part：`timeline-model.ts`、`hub-install-card.tsx`。跑 `session-timeline/timeline-model.test.ts`、`tc/hub-install-card.cases.ts`。
4. 文件位置：跑 `session-rail/files/session-rail-files.test.ts`、`tc/session-preview-surfaces.cases.ts`、`ui/renderer/features/preview/rail-preview.browser.test.ts`（审查与终端切回仍可用）。
5. 全局搜索焦点：跑 `tc/app-shell.cases.ts`、`ui/renderer/codepuppy-ui/modal-presence.test.ts`。
6. 段收尾：通用验证；同步宿主表计数。

### 风险
- 空回合样式与页面空态共用（设计 §2 P-04）：只拆回合内的类，页面空态用例保持不变。
- 文件状态上移后与 R2 的预览 `session` scope 交互：步骤 4 加「从运行详情打开文件后返回文件页签」用例。
- AC-14 粘贴路径若焦点已正确仍丢字：按设计 §4.4 第 2 条分叉核原生菜单分发，记录事件与焦点属性后再改，不猜修。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-07 | `session-timeline.test.ts` 新组件用例：两次空回合 + 早先成功轮，滚动与折叠后提示仍在各自回合；`tc/session-preview-surfaces.cases.ts`：长代码/表格自身横滚、后续正文可读；`tc/session-mounted-slots.cases.ts`：鼠标与键盘点「修改后再试」焦点进本会话输入框，草稿与历史不变 | integration | 绝对定位残留时提示脱离回合；只聚焦不绑行或走 revert 会丢草稿/历史 |
| AC-08 | `session-rail-files.test.ts` 与 `tc/session-preview-surfaces.cases.ts`：改标题、状态变化、写入、预览往返后筛选/范围/目录恢复，同次写入只一条，切会话各自状态 | integration | 状态随页签重挂即回到默认筛选 |
| AC-10 | `timeline-model.test.ts`：committed/拒绝/错误按当次 part，缺终态为未确认；`tc/hub-install-card.cases.ts`：当前包可用/已移除/读取中/读取失败/未知五态下历史结局不变、当前连接据投影 | integration | 用当前状态覆盖历史即把已移除显示为安装中 |
| AC-14 | `tc/app-shell.cases.ts` 新用例：⌘K 后立即粘贴中文进搜索框、原草稿不变、Esc 还原焦点、回车交结果 | integration | 焦点未移交时粘贴落进草稿 |
| AC-13（回合） | `timeline-model.test.ts`：有结构错误时显示事实，普通空回答沿用已批提示 | integration | 结构错误被通用提示掩盖即断言不等 |

### 偏离记录
- AC-07 的位置与命中证据改放真浏览器用例 `session-timeline/session-timeline-selection.test.ts`（夹具 `tc/session-timeline-selection.browser.tsx` 的 `?sample=a4`）：happy-dom 没有布局，`session-timeline.test.ts` 与 `session-mounted-slots.cases.ts` 量不出矩形、命中与横滚。`session-mounted-slots.cases.ts` 未改（M 的区域）。
- AC-08 的证据只放 `tc/session-preview-surfaces.cases.ts` 的生产右栏用例；`session-rail-files.test.ts` 测的是旧的 `session-rail/files` 视图、不在生产挂载链上，未改。改动文件多了 `features/preview/index.ts`（导出 `createFilesViewState` / `FilesView`），`session-right-rail.tsx` 未改（视图持有者经 `files` 展开传入）。
- AC-10 的卡片样式落 `session-timeline/cards/cards.css`（安装卡样式的既有文件）。
- AC-13（回合）沿用既有判定：有结构错误的空回答走回合错误行（`timeline-model.test.ts` 既有「APIError ⇒ turnError、无错 ⇒ emptyTurn」断言与 `empty-turn.fast.test.ts`），本段未改投影；空回答行补了所属回合的 `data-user-message-id`。
- 宿主表计数：`app-shell.cases.ts` 61 → 62、`hub-install-card.cases.ts` 18 → 19、`session-preview-surfaces.cases.ts` 36 → 37（只动本段新增用例的三行，整合时按加法合并）。
- R1 审计（6 条，编排器全部接受）的修复：
  - #1–#3 安装卡：连接状态查询失败写「读取失败」，main 给的 `observation=unavailable` 投影（冷读 / 热缓存）写「未观测到」，词、工具数与动作只取真观测到的那一份；同一请求在 main 的终态压过调用自己的出错（main 上仍在途写正在安装、在途时一直读到落定，没有回执才写「未能安装」）；时间线行带上已核验入参的安装范围（只写 `this-project`，缺省 = 所有项目），卡按（包，范围）取包账本那一份与它的投影。`timeline-model.ts` 因此多一个 `scope` 字段。
  - #4 文件位置：选择改由窗口唯一的 `sessionFilesViews`（`features/preview/files-panel.tsx`，与 `sessionDraftStash` 同级、按会话身份键）持有，会话页传给右栏；首页右栏仍各自持有。没放进 `stores/`：`FilesView` 类型属 `features/preview`，`stores` 不得导入 `features`。`tc/session-preview-surfaces.cases.ts` 的 AC-08 用例原地改走生产 `SessionWorkspaceShell` + 真同步 store（路由分支按 `renderer/index.tsx` 同形模拟），宿主计数不变。时间线本机交付卡经一个与 `session-timeline.tsx` 的 `openWorkspaceFile` 同体的三行适配器进右栏（该绑定没有可单独挂载的出口）。
  - #5 回合错误原文：`tool-redactor.ts` 新增 `redactMessage`（`redactText` + 本机绝对路径换成「[已隐藏]」，只用于错误原文，工具输出不走它），在 `turnErrorOf` 调用；截断改走共享脱敏的空白回退，`timeline-model.test.ts` 既有「有界」断言由恰好 4000 改为 ≤ 4000 且 ≥ 3488。
  - #6 空回答行：改用设计系统 `Icon` / `Button`（xs、secondary），保留 `a-tl-int-continue` 类（M 的 `session-second-send.cases.ts` 用它选按钮）；链接式续钮的样式加 `:not(.ui-btn)`，登记簿 `session-timeline-view.tsx` intrinsic-control 18 → 16。
  - 宿主表计数：`hub-install-card.cases.ts` 19 → 22（新增三个用例）。

## H 定制中心检索、来源区分与连接测试（AC-11、AC-12、AC-13 来源入口）

- 依据：SPEC v1 AC-11、AC-12、AC-13（BR-10、BR-11、BR-12）；设计 §4.5 第 2、3 条、§4.2 第 4 条（来源故障）、§4.6 第 6 行；样张 `#connections`。依赖 T 的 `hub-install-card.tsx` 已合入。
- 核对：PHASE: IMPLEMENT — 3ce6358cb9 • orchestrator Codex GPT-6 • 通过。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `ui/main/plugin-sources.ts` | Registry 命名空间校验接受非顶级位置的数字起首标签（`com.4xciv/explore`），真正坏记录仍整源格式失败；实现时 grep 同一正则的其它副本并只保留一处 |
| `ui/renderer/extensions/extension-hub.tsx`（检索区）及其来源结果渲染 | 同词重试按查询代次与 `source` 合并，保留未结算来源的可用结果；旧代不覆写新词；全部来源成功且全空才显示无匹配；来源错误可复制脱敏摘要 |
| `ui/main/package-mcp-activation.ts`、`ui/main/ext-ipc.ts`（`extensions-reconnect`） | 收敛内部结果带实际范围与节点组件身份；返回同一次 `attempts`；缺匹配为未确认，不合成原因 |
| `ui/renderer/extensions/extension-hub.tsx`（已安装区）、`installed-package-detail.tsx` | 同名助手显示来源与范围；账本加载中、连接检查中、空、失败分别呈现；连接测试结束后显示本次结果；Esc 关菜单还焦点，重试不串到助手配置 |

### 顺序
1. 命名空间校验：跑 `ui/main/plugin-sources.test.ts`、`ui/main/install-from-source.test.ts`（精确安装校验回归）。
2. 检索逐源合并与完整性：跑 `tc/plugin-source-results.cases.ts`、`ui/renderer/extensions/plugin-search-layout.browser.test.ts`。
3. 连接测试回执：跑 `ui/main/package-mcp-activation.test.ts`、`ui/main/ext-ipc.test.ts`、`ui/main/ext-ipc.cases.ts`（经 `ui/main/subprocess-cases.test.ts`）。
4. 已安装区呈现与键盘：跑 `tc/hub-three-pages.cases.ts`、`tc/mcp-needs-auth-wiring.cases.ts`、`ui/renderer/extensions/extension-hub.browser.test.ts`。
5. 当前诊断清除回归：跑 `ui/renderer/codepuppy-ui/problems-entry.test.ts`、`ui/renderer/features/settings/settings-surfaces.browser.test.ts`。
6. 段收尾：通用验证；同步宿主表计数。

### 风险
- 放宽校验误收坏记录：步骤 1 同时加「真正坏记录仍整源失败」的反向用例。
- 中继 2xx 畸形响应未复现：不扩大 relay/direct 回退（设计 §4.5 第 2 条），只记 §4.6 取证。
- 同名 MCP 在其它范围：步骤 3 用两个范围同名节点的用例防串。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-11 | `plugin-sources.test.ts`：`com.4xciv/explore` 与同页合法项可展示，真正坏记录整源失败；`tc/plugin-source-results.cases.ts`：同词重试保留他源结果、切词按新词、全部成功全空才显示无匹配；`install-from-source.test.ts` 既有精确安装用例不变 | integration | 旧正则拒绝整页；重试清空视图时他源结果消失 |
| AC-12 | `package-mcp-activation.test.ts`/`ext-ipc.test.ts`：attempts 按范围与节点映射，同名他范围被筛掉，缺匹配为 unconfirmed；`tc/hub-three-pages.cases.ts`：来源/范围可分、加载与检查态、空与失败、本次测试结果、Esc 还焦点 | integration | 丢弃同次收敛结果则测试后无本次反馈或显示通过 |
| AC-13（来源） | `tc/plugin-source-results.cases.ts`：来源错误显示阶段与可复制脱敏摘要；`problems-entry.test.ts`：恢复后当前问题清除 | integration | 摘要含原始响应或恢复后仍列出即失败 |

### 偏离记录
- 检索合并与来源诊断实际落在 `ui/renderer/extensions/plugin-source-results.tsx`（`extension-hub.tsx` 只接线）；阶段文案键在 `ext-package-presentation.ts`，文案在 `i18n/zh.ts`、`en.ts`。
- `PLUGIN_SOURCE_ORDER` 与 `allPluginSourcesSucceeded` 从依赖 Node 的 `ui/main/plugin-sources.ts` 移到 `ui/shared/plugin-install.ts`，main 原样导出，renderer 用同一判定（规则不变）。
- 连接测试回执类型 `ConnectorAttemptV1` 与 `PackageActionResult.attempts` 落在 `ui/shared/extension-status-projection.ts`（preload 已引用该类型，通道不变）。
- 已安装区另触及：`ext-presentation.tsx`（本次结果文案共用一处；行上「更多」菜单 Esc 只收起菜单并把焦点还给按钮）、`builtin-controls-panel.tsx`（搜索时系统内置条目也带来源标签，菜单按钮名带来源与名字）、`features/extensions/extensions-sidebar.tsx`（首次读到前左栏计数显示「…」不显示 0，列表显示「读取中…」，读完才可能是「还没有安装扩展包」；读不到另成一态）、`extension-hub.css`（本次结果一行的样式）。
- 已装包详情的连接器状态词、头部状态与「检查中」判定（未读到投影，或本轮没读到引擎且该条无已知稳态）作为纯函数移到 `ext-package-presentation.ts`，`installed-package-detail.tsx` 只调用（审计 R1 后：模块体积回到 800 行内）。
- `tc/hub-three-pages.cases.ts` 的「review B7」用例把来源检索替身改成 main 的真实形状（五个来源都结算成功、零候选）：旧替身零来源也判无匹配，正是 AC-11 要去掉的判定。

## X 跨段取证与真机（设计 §4.6、spec 报告覆盖 9.2/9.4）

- 依据：设计 §4.6 全表；SPEC v1「报告覆盖与现有回归」；owner 2026-12-16「所有问题处理完后再用 computer use 全面跑一轮真机回归测试。」
- 核对：待编排器核对后由首个实现提交填写。

### 改动
| 文件 | 改什么 |
| --- | --- |
| 无新增产品文件 | 只消费 R1（运行阶段关联）、M（SEND 与性能记点）、H（来源与连接取证）已加的脱敏记点 |

### 顺序
1. H 合入后，在本机开发构建按设计 §4.6 各行各跑一次，记录命令与脱敏日志片段（阶段、时间、关联值、代次、状态码）到本节偏离记录或编排器指定的验证记录。
2. 编排器在全部审计处置后执行 computer use 真机回归，覆盖 AC-01～AC-14 与报告覆盖表的回归项；不在 lane 内执行。

### 风险
现有样本不支持统一时限或泄漏结论（设计 §4.6 性能行）：只记录分段，不据此加时限或门禁。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| 9.2、9.4、§4.6 | 一次性命令 + 脱敏输出；真机回归记录 | one-time | 不适用（取证） |

### 偏离记录
暂无

## 整合（`codex/qa16-integrated`）

### 偏离记录
- 2026-12-17 · 整合树的跨段双审计（Codex GPT-6.1-Sol、Agy Gemini 4 Carbon，依据 `7315873193..2448cdcf3e`，两方都判 FIX-THEN-MERGE）合并成 7 条接缝，编排器全部接受，由 Claude Opus 5.5 在 `f1bdfea064` 上逐条修复；每条用例都先在旧代码上确认为红：
  1. AC-13（两方都报：Codex Minor、Agy Major）：`automation-run-sheet.tsx` 的诊断读已保存的 `observed`，补核结算后屏上和复制内容仍写「出问题的环节」「出问题的时刻（UTC）」· `d8e23e60c5`。
  2. AC-06（Codex）：`engine-events.ts` 在回合结束时逐页回读通知归属；这一步失败（如 503）时只记日志、归属按未知处理，照常结算空闲与停止。未知归属不发空闲完成提醒；出错提醒按设计 §4.1 照发 · `c1ef80f669`。
  3. AC-02（Codex）：`automation-scheduler.ts` 中，持久记录 `association.endRequest === "user-stop"` 的运行即使补核为成功也不发系统通知。`moderation-automation.cases.ts` 原来断言这条通知存在，改为断言没有通知 · `99867c36ae`。
  4. AC-05（Codex）：`codepuppy-composer.tsx` 在首发的本机内容审核 await 之前，先把 launch 记录登记为 `sending`，这样切走时组件卸载照常暂存草稿；审核拦下或提前返回时，还原登记前的阶段。没有选择「审核前写 submitted」：那样会留下一个陈旧的 submitted，被之后对更早一次提交的核实误清 · `d6438c2e72`。
  5. AC-03（Codex）：`local-artifacts.ts` 中，后台子代理在父调用结束后写的文件仍算同一次；边界改为子会话里该调用之后的下一条人工输入（按有限的创建时间），续用同一子会话的人工追问仍排除。`humanInput` 从 `run-result.ts` 移到 `local-artifacts.ts`，两处共用 · `ac7728bc12`。
  6. AC-10 / AC-12（Agy，一条 Major 一条 Minor）：
     - `extension-status-word.ts`：冷启动时还没有观测（`observation: unavailable` + `loaded: unknown`）写「检查中」，状态键用 `checking_connection`，避开包行更新检查已占用的 `checking` 锚点。
     - 新增 `extensionSettling`：`connecting` 只在 `observation === current` 时算在途。`extension-hub.tsx`、安装卡和 `package-stage.tsx`（同一判据的第三处，原表未列）共用它。
     - 安装卡的「在定制中心查看」与 `runExtensionProblemAction` 带上 `packageScopeOf(pack)`；`extension-problem-action.ts` 的选项增 `scope`。
     - 安装卡对未观测的状态仍写「未观测到」（T 段已批的 AC-10 用例）· `8e16c61a98`。
  7. AC-06（Agy）：只带附件（音视频或文档）的排队消息。
     - `inbox-queue.ts` 的 `QueuedItem` 增 `attachments`；转换用 `engine-shapes.ts` 新增的 `messageAttachmentOf` / `promptFileUrl`，与已送达消息同一套。
     - 停靠区显示附件名（`queuedLabel`）；「退回编辑」经 `composer-attachments-core.ts` 的 `composerAttachmentsOf` 把附件放回输入框。
     - `codepuppy-composer.tsx` 的草稿端口 `write` 增可选附件；`session-composer-dock.tsx`、`codepuppy-session-workspace.tsx`、`session-dock.tsx` 负责接线。
     - `session-preview-surfaces.cases.ts` 的夹具补 `attachments: []`（机械同步）· `1888305c36`。
- 宿主表计数：main `moderation-automation` 44（不变）；renderer `new-session-workspace` 83 → 85、`hub-install-card` 22 → 24、`hub-three-pages` 97 → 98、`session-mounted-slots` 24 → 25。
- 模块体积：本轮 `src/main` 只净增 2 行（`automation-scheduler.ts`）。`tree packages/ui-mac/src/main` 实测 69317，基线 68542，超出 775 行，其中 773 行在整合前就已存在；仍只告警，不拦截。
- 没有跑的真引擎用例：`composer-tier-matrix`（只用到未改的 `createProjector`）、`engine-config-fence` 与 `codepuppy-reasoning-badge-parity`（只导入 `engine-shapes` 的类型），本轮改动不经过它们。
