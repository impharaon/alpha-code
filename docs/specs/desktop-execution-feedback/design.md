---
id: DESIGN-desktop-execution-feedback
title: 桌面执行反馈与结果恢复技术设计
summary: 按原操作身份核实受理、执行和产出，让运行历史、会话与定制中心从既有事实来源恢复。
kind: tech-design
status: approved
version: 1
spec: SPEC-desktop-execution-feedback
spec_version: 1
review:
  rounds: 2
  reviewed_sha: "760bf9e3a31feaafb869cd31b0446bff801742ce464c603813bf2bb2eba0fa88"
  verdict: pass-with-notes
owners: [owner]
last_reviewed: 2026-12-16
---

# DESIGN-desktop-execution-feedback｜桌面执行反馈与结果恢复技术设计

本文冻结桌面执行反馈与结果恢复的技术契约。用户体验和验收按规格及样张执行，审阅范围与遗留取证见 §10。

## 1. 基线

- [规格 v1](spec.md) 钉在 `26dc192729491fa054a0f79e643549160cc2d237`，基于经 R1 吸收的草案 `21f5f6d17c`。[批准样张](../../design/2026-12-16-execution-feedback/frames.html) 钉在 `f5d585758b73247dc3de772dfdc619672cb0adcb`。技术设计由 Codex（gpt-6.1-sol，xhigh）编写。
- 已批准 [首页创建 v1 AC-03/05](../home-session-creation/spec.md#验收)、[草稿转会话 v1 AC-01/04/05/06](../draft-to-session/spec.md#验收) 和 [桌面体验 v1 AC-01/02/03/05/08/13/14](../desktop-ux-standardization/spec.md#验收)。
- 已批准 [无人值守 v5 现行条款](../unattended-run-permissions/spec.md)、[结果空间 v1 AC-02/03/04/05](../session-results-workspace/spec.md#验收)、[桌面唯一权威 v1 AC-03/05](../desktop-sole-authority-and-ux/spec.md#验收) 与 [错误寿命 v2 AC-01/08](../error-message-lifetime/spec.md#验收)。同时适用 [ADR-022](../../../.claude/rules/adrs/ADR-022-automations.md)、[ADR-025](../../../.claude/rules/adrs/ADR-025-user-workspace-alpha-dir.md)、[ADR-056](../../../.claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md)、[ADR-057](../../../.claude/rules/adrs/ADR-057-headless-design-system-and-ratchet-gate.md)、[ADR-058](../../../.claude/rules/adrs/ADR-058-native-view-coordinator-and-rich-blocks.md) 及 [#2000](https://github.com/impharaon/alpha-code/issues/2000)、[#2004](https://github.com/impharaon/alpha-code/issues/2004)、[#2018](https://github.com/impharaon/alpha-code/issues/2018)。
- 本设计覆盖规格 v1 AC-01～14，含 1.4、6.3、7.1–7.4、8.4、9.2、9.4。其中 6.3、8.4 的既有行为按规格回归。

## 2. 地面真相

源树是 `ecaa3ed993`，发布对照是 0.3.9 `fbce98bef8`。下文统一使用仓库相对路径，`ui/` 代表 `packages/ui-mac/src/`。

| 证据 | 结论与依赖 |
| --- | --- |
| P-01 调度与单主引擎 | 三次短自动化均先记运输失败，稍后持久成功。停止样本在用户点击后先写 stopped，持久中断晚约 9.4 秒。生产使用同一 `serverReady` 和本机键。桌面 embed 给 `start` 传空 lifecycle，托管服务器独有的启动恢复扫尾在此关闭。见 `ui/main/automation-scheduler.ts:178,258,331,365`、`ui/main/index.ts:1136`、`packages/ui-mac/engine/engine-embed.ts:100`、`packages/server/src/process.ts:113`。 |
| P-02 交付 | 站会历史一例在失败状态文件之后有同次会话的成功写入及持久成功，另一例无可验证成功。运行目录的摘要可能由工具写入；同名、文件时间、正文链接都不足以证明归属。现行成功分支用助手正文写摘要，文件原子替换，历史与文件无跨文件事务。见 `ui/main/engine-session-turn.ts:26`、`ui/main/automation-scheduler.ts:340,389`、`ui/main/codepuppy-workdir.ts:109,160`、`ui/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts:66,169`。 |
| P-03 会话 | 两次首发自提交 ID 到用户消息落库分别 46/308 ms，续聊 22/31 ms。首发草稿叶另在提交后 76/295 ms 重挂。草稿页签先换后导航，当前目录可暂时为空并重挂叶。通用失败提示也来自发送返回和 runtime 换代。普通继续发送透传设置的 queue/steer，立即发送才调带 resume 的 interrupt。见 `ui/renderer/index.tsx:268,428,526`、`ui/renderer/shell/root.tsx:267`、`ui/renderer/services/engine-client.ts:261,319`、`ui/renderer/codepuppy-ui/codepuppy-composer.tsx:2269,2383`、`ui/renderer/features/session-dock/inbox-queue.ts:48,148`。 |
| P-04 呈现 | 空回合与页面空态共用绝对定位及 pointer-events 样式；现有「修改后再试」只聚焦。文件右栏随对象 key 与页签内容重挂而失去本地选择。新建任务把输入越界折入缺省时刻，详情可回退到筛选外。见 `ui/renderer/codepuppy-ui/session-timeline/session-timeline.css:200,1217`、`ui/renderer/codepuppy-ui/session-timeline/session-timeline.tsx:404`、`ui/renderer/codepuppy-ui/session-workspace/session-workspace-shell.tsx:578`、`ui/renderer/features/preview/files-panel.tsx:69`、`ui/renderer/automations/automation-state.ts:59`、`ui/shared/automation-nl.ts:30,88`。 |
| P-05 定制中心 | 历史安装 part 已证实完成且 stage 为 committed。现场无当前连接投影快照。合法数字起首域名标签已在生产解析器重现误拒，现场中继体未知。包读取与 MCP ready 各有时钟；重连 IPC 丢弃同次收敛结果。见 `ui/renderer/codepuppy-ui/session-timeline/cards/hub-install-card.tsx:109,154`、`packages/ext/src/hub-tools.ts:195,211`、`ui/main/plugin-sources.ts:362,481,999`、`ui/renderer/extensions/extension-hub.tsx:208,3137`、`ui/main/ext-ipc.ts:1212,1292`。 |

待确认的首错按 §4.6 的可证伪边界处理。两条发送与自动化使用共同 SDK 协议，交互使用 renderer fetch，调度使用 main fetch，自动化另等 wait、后台作业与结果读回。现有证据支持共同的状态正确性原则，两条运输只按各自的阶段关联验证。

## 4. 接口契约

### 4.1 原运行、停止与统计（AC-01、02、04）

调度器在 FIFO 取得槽时分配符合 `isSafeRunId` 的唯一运行 ID。触发时刻、项目与输入是本次快照。ID 贯穿活跃行、任务历史、目录和状态文件。现有任务历史扩展为可持久化待确认状态，记录更新事件带同一 ID；renderer 只消费记录及 Scheduler 的过程状态。

```ts
type AutomationRunIdentity = { taskId: string; runId: string }
type AutomationObservationStage = "create" | "stage" | "activate" | "wait" | "background" | "result" | "stop"
type LocalRunAssociation = {
  directory: string
  sessionId?: string
  promptId?: string
  activation: "not-requested" | "requested"
  endRequest?: "user-stop" | "deadline" | "engine-exit"
}
type LocalAutomationRunProgress =
  | { status: "running" | "stopping"; stage: AutomationObservationStage }
  | { status: "unconfirmed"; stage: AutomationObservationStage }
  | { status: AutomationRunStatus } // 复用现有终态枚举
```

`running/stopping` 由调度器发布。持久的 `AutomationRunRecord` 原位容纳 `unconfirmed`、对应 `stage`、运行 ID 与关联，终态仍用原枚举。尚未建会话或产生提交时对应 ID 缺席。scope 保持既有任务存储隔离。关联在首个可能生效的请求前写入现有记录，新旧 `status.json` 仍是项目内的运行留痕，历史索引由任务存储持有。启动、同连接恢复与用户打开待确认行时按原 ID 只读补核，按 runId 串行合并以免回退或重复记录。历史没有可靠关联时保留原资料与可用入口。

**受理与启动边界。** 只对新建的一次性本机无人值守会话，继续通过同一个 `serverReady` 的主进程 SDK 工作。会话和 `promptId` 按本次固定，等待 `unattendedRuns.register` 后，单次调用 `POST /api/session/:sessionID/prompt`，带 `{id: promptId, delivery: "queue", resume: false, metadata: {codepuppyAutomationRunId: runId}}`。此调用持久接收输入且不唤起执行。只在 POST 回执或确切 inbox 项证明同一输入已暂存、且本次仍允许启动后，记下 `activation: "requested"`，调用同项 `PATCH /api/session/:sessionID/inbox/:inboxID` 改为 `steer`。此端口以同 ID 和 queue→steer 的行更新作为唤醒前置；不存在、已删或已送达的项不会由 PATCH 重建。记录启动意图的动作与调用发出同归本次调度器，停止一旦在此前获胜，之后不再发 PATCH。保持只有一次业务 POST。临时一句话解析保留独立发法和原清退。见 [受理和唤醒](../../../packages/core/src/session/session.ts#L136)、[待处理状态迁移](../../../packages/core/src/session/inbox.ts#L398)、[引擎请求合同](../../../packages/protocol/src/groups/session.ts#L337)、`ui/main/codepuppy-unattended.ts:41`、`ui/main/engine-session-turn.ts:26`。

**暂存会话的边界。** 只有主进程持有用于核实的内部会话 ID。活跃/待确认事件只投影原记录所需状态，去掉尚不可交互的目标。运行详情可以按原运行读取状态，但沿用活跃行没有可进入会话动作的现状。在暂存未启动或未清的状态，不把可编辑会话目标交给结果页、通知、恢复的页签或其它导航；这项条件只作用于新建的一次性自动化会话。原会话能够安全交互后按已有回跳打开；已有会话与历史链接照常。会话/消息读、`view`、`wait` 与 renderer 同步不唤醒；项目/快捷搜索复用隐藏自动化标题的列表；后台活动只有已存在的云、MCP 或运行时任务才提供会话来源。桌面新代未启用托管服务的恢复扫尾。原因是同会话任何其他 prompt/控制唤醒仍可消费 queue 项。被放弃的暂存输入在重连、启动或打开原记录时，按既有存储关联读并取消原 inbox 项。暂存清理只使用读取和取消，保持遗留输入无法自行开始；不调任何带唤醒的操作，也不公布为可编辑目标。见 `ui/renderer/features/automations/automation-detail.tsx:245,299`、`ui/renderer/sidebar/use-projects.ts:128`、`ui/renderer/shell/app-shell.tsx:191,210`、`ui/main/activity-ipc.ts:194,212`、`packages/core/src/session/session.ts:61,278`、`packages/core/src/session/inbox.ts:475,567`、`packages/ui-mac/engine/engine-embed.ts:102`、`packages/server/src/process.ts:113`。

**停止、超时与槽位。** 现有 stop IPC 接 `taskId,runId`，旧按钮不会停下一条。停止在命令送达前先登记实际意图，预算沿原规则从取槽计时。尚未发启动 PATCH 的运行可以在原停止或预算到达时结束占槽；即使原 POST 迟到也只会暂存，未完成的读清理保有原关联。已发 PATCH 时，先用 `DELETE` 取消同一 inbox 项，再读取确切消息和 inbox。204 也可表示已送达，不能凭状态码放槽：确切消息已送达则按原 session interrupt，等待引擎中断结算及静止；仍在 inbox 或读取失联则继续由本次清理。启动后的读取确认原项已被取消且未送达时，迟到 PATCH 无可启动项，安全释放。实际完成先发生便收尾并保留已完成的结果；明确用户停止、已有预算超时和主引擎换代各保留原因。终态及后台作业读取沿 `session.wait`、`experimental.job.list` 的 descendants 与 `waitForSessionCloudRuns` 复用原边界。对已派发云交付保持原身份及晚到交付读取；不会因为读取原结果而重派。见 [取消冲突与 204](../../../packages/server/src/handlers/session.ts#L539)、[中断确认与静止](../../../packages/core/src/session/run-coordinator.ts#L142)、`ui/main/cloud-ipc.ts:137`。

后续触发照常进入 FIFO，进入队列和开始下一次执行是两个动作。运行后半段失联时停止/预算结束等待界面，最多占用原本可执行的同代引擎，连接恢复后按原 ID 清理并释放，验证引擎已退出时结束同代运行责任。启动前的迟到请求始终不可自行执行，因此“健康引擎、POST 在受理之前断开、始终无记录”不会永久占槽。文件围栏目录资格、无人值守登记、表单监听和未结清的执行观察按原 run/session 保有；输出给 `setAutomationDirectories` 的目录集合是现有启用任务与仍有运行责任的并集。完成清理只移除本次的资格/登记，已发内核授权延续该代既有边界。未确认时没有新的提交、无并发执行、无人工审批。见 `ui/main/automation-scheduler.ts:178,196,269`、`ui/main/index.ts:1131`、`ui/main/process-fence-workspaces.ts:487`。尚在同代的真正活动回合在所有相关读和取消端口都不可达时需要等通道恢复或该代实际退出，不能凭预算宣称已安全停止。

**系统通知。** 本机自动化通知和运行行消费同一个终态转换，沿用 `notify.system` 与手动停止免通知。待确认不发失败通知；读回后只有一个以 runId 归属的终态转换可以通过既有通知出口，读取已有终态不再次发送。终态先存，系统交付保留尽力语义。通用对话完成/错误提醒按原运行的持久输入标识排除自动化回合。现有事件投影以终态事件 ID 对应的 `idle` 消息为锚，在该锚之前找出所属持久用户输入，读取随受理原消息保存的 `codepuppyAutomationRunId`。原自动化派生、只有合成后继输入的回流仍归该原输入；后续人工输入拥有自己的回合。缺少可信终态锚或精确输入的回合不通知完成。用一个否定场景核实：切档已落库，随后取消在原用户项送达之前删掉它，迟到唤醒仅产生空闲结算；该空转换既不令原自动化记成功，也不触发通用完成提示。后续独立交互仍按实际输入通知。见 `ui/main/automation-scheduler.ts:211,218`、`ui/renderer/shell/root.tsx:243`、`ui/renderer/shell/notifications.ts:11,43`、`ui/renderer/services/engine-events.ts:349`、`packages/core/src/session/message-updater.ts:70,149`、`packages/schema/src/session-message.ts:25`。

现有统计投影使用同一规范行集。进行中与待确认独立；结束指标只读取证已有终态的集合，跳过单独表达；停止可见并作为非成功的已结束运行进既有尝试分母，跳过和待确认不进入成功率；平均成功用时只纳入有时长的成功记录。不同来源沿各自真实终态归一，核实后同 ID 更新并按已存在的统计规则重新计算。见 `ui/renderer/features/automations/automation-plan.ts:169`、`ui/renderer/features/automations/automation-detail.tsx:245,385`。

### 4.2 结果、计划与诊断（AC-03、09、13）

- 本机结果从原 `promptId` 起，按引擎持久顺序分页到下一条人工输入边界，提取同次回复、idle 与写成回执。只沿该段内已核实的子会话归属读取，保留原工作派生的后台交付。复用 `readLocalArtifacts` / `scanLocalArtifacts` 的路径和去重权威，扩展同一候选解析以认已完成的 `edit` 和 `apply_patch` 的 `update` 回执，沿用 `openTargetOf` / 已核实 patch 文件字段，排除删除、输出正文猜路径及后续人工轮文件。无 promptId 的旧记录，仅在现有 typed target 和持久事实能唯一确定原运行时使用该界；证据不足时保留已知入口。读为同次已关联项目和会话位置，任务改过项目不改历史落点。见 `ui/main/engine-session-turn.ts:37`、`packages/core/src/session/store.ts:132`、`ui/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts:66,118,177`、`ui/renderer/codepuppy-ui/session-timeline/cards/tool-card-model.ts:1308,1378`。
- 本机文件用 `WorkspaceFile`，导航至本次原会话并把一次性预览请求绑定该会话的服务器及目录。扩展现有 `PreviewRequest` 的 scope，加可选 `session: {serverKey: string; sessionID: string}`；已有目录请求继续仅按目录取。已绑定请求只允许匹配的原会话右栏取走，main 再校验相对路径、真实目标和普通文件。云端继续按 `cloud-job` 和托管 `RunArtifact` 寻址；用当前匹配工作区消费同一预览，否则按 `tabs.all()` 和现有 `hrefFor.session` / `hrefFor.newSession` 切换匹配目录的页签。没有对应目录页签时由既有 `startChat(directory)` 建立一次合法承载，同一范围的继续查看复用它。新旧运行目录只经原项目、运行索引、围栏验证后给文件夹入口；正文链接、同名路径和任意 `report.md` 不代表同次附件。已有其它来源或回复仍可用；晚到经核实的文件回到原行。固定查看动作沿用可访问详情控件。见 `ui/renderer/features/automations/automation-detail.tsx:231,275,299`、`ui/renderer/index.tsx:374,380`、`ui/renderer/features/preview/file-request.ts:9,24`、`ui/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx:168`、`ui/main/rail-preview-host.ts:820`。
- `resolveAutomationView` 使用与左栏同一 `automationMatchesFilter`，空、加载、已选择任务、新建分别由现有资源与显式动作决定；查询和写入操作使用已解析对象。共享 `parseAutomationText` 以解析命中区分无时刻、合法时刻与 `{kind: "invalid-time"; start: number; end: number}`（原输入 UTF-16 偏移，end 不含）；显式无效片段交给现有表单修正，不以 09:00、LLM 回退或上一预览盖掉。省略时刻沿用既有默认，小时/分钟沿用实际有效输入。Esc 只关当前层场景按现有菜单规则验核。见 `ui/renderer/automations/automation-state.ts:35,59`、`ui/shared/automation-nl.ts:12,30,71`、`ui/renderer/features/automations/automation-new.tsx:48,78,94`。
- 当前设置继续读取 `unresolvedProblems()`；原故障用 run identity、会话原回合消息或来源结果的已保存事实就地定位。最小脱敏信息为 UTC 时间、已有类型化阶段及同一原操作的参考号/可跳目标，缺已证关联时无跳转。同一搜索请求中的已知错误可复制摘要，刷新或重开后只读现有实际留存，历史无资料不合成。当前问题恢复后仍按 v2 清除。空回答优先消费现有已知的结构错误，无可靠原因时沿用已批的候选原因措辞和操作。保留导出及重启入口各自的作用，不另建历史日志。见 `ui/renderer/features/settings/sections-system.tsx:191,215`、`ui/renderer/codepuppy-ui/problems.ts:23`、`ui/renderer/codepuppy-ui/session-timeline/timeline-model.ts:994,1151`、`ui/main/logging.ts:36,63`。

### 4.3 首发、插入与停止（AC-05、06）

- `/` 首页与 `/new-session` 草稿页的按钮、回车共用 composer 的提交。按下时绑定服务器身份、目录、原草稿/首页提交身份、同一客户端消息 ID、完整载荷与此次投递值。新会话时预分配 `SessionID.create()` 并透传既有 `POST /api/session` 的可选 id；回执丢失按精确 `session.get` 校验原范围和落点再继续。此创建按已有 ID 回用，同并发竞争只保留同一个已投影会话。明确拒绝与未知分开。请求前的 model/agent 切换出错时原 prompt 尚未发出，保留底层具名原因和现有会话身份；确属发送请求歧义则保留待确认。
- 草稿所有者接管本提交关联和原内容，使用既有草稿/首页存储在重挂后恢复。正常接受或准确读到同 ID inbox、持久 message 或原服务器可信事件时，进入同一目标会话。精确读取 `GET /api/session/:sessionID/message/:messageID` 代替以有限页的缺席判失败。404、读失败或事件缺席单独无法断定 POST 未受理。拒绝后走现有可编辑恢复；用户在已核实原服务器、会话、同一 ID、完整载荷和投递值时，可明确重试同一提交。已受理只读，内容变更属于新请求，旧异步结果不能拿走新草稿。
- 确认后的同一可见交接把目标路由、已知目录、草稿页签替换和输入清理串接到现有 route 主人。旧路由仍在时允许使用已绑定目录并延后释放草稿身份，只有新会话页面就绪后清理暂存；目录暂时未定位不把 terminal 目录置空。现有乐观消息使用原 ID 被同一持久消息认领。证据 `ui/renderer/codepuppy-ui/CodePuppyHome.tsx:139`、`ui/renderer/codepuppy-ui/codepuppy-new-session.tsx:180`、`ui/renderer/services/engine-client.ts:183,261,319`、`ui/renderer/codepuppy-ui/codepuppy-composer.tsx:1081,2220,2269`、`ui/renderer/codepuppy-ui/pending-sends.ts:54,75`、`ui/renderer/index.tsx:268,526`、`ui/renderer/stores/tabs.tsx:87,116`、`packages/schema/src/session-id.ts:5`、`packages/protocol/src/groups/session.ts:165`、`packages/core/src/session.ts:288`。
- 默认继续发送 queue 等回合边界，设置 steer 等下一安全步骤，显式立即发送复用现有 inbox 改档和 `interrupt({resume:true})`，已送达与撤回取同 ID 的收件箱引擎事件。真实待送在排队条展示，送达后时间线展示；立即上屏的乐观气泡按同 ID 让位，避免同时呈现两次。dock 自有 inbox list 与事件读，时间线应从已送达消息投影。同步数据还有摘要导出与产物读路径，避免全局丢弃已有数据。按钮与时间线共享原回合的停止请求归属，控制上屏即进入「正在停止」，HTTP 回执与引擎结算分别折叠；终态事件归原回合，迟到旧状态不覆盖该终态或后继轮。普通停止保留 `session.interrupt` 默认语义。确定失败时撤销“正在停止”的请求状态、恢复原控制并将迟到中断交实际事件消费；暂未确认时沿原会话读取结局。自然完成由原回合证据结算。已有本机用户停止归因仍管对应轮。证据 `ui/renderer/features/session-dock/inbox-queue.ts:48,72,148`、`ui/renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx:189`、`ui/renderer/services/engine-client.ts:375`、`ui/renderer/codepuppy-ui/session-workspace/user-stopped-turns.ts:24`、`ui/renderer/services/engine-events.ts:225,326,354`、`packages/core/src/session/runner/llm.ts:187`。

### 4.4 读看位置与搜索焦点（AC-07、08、14）

- 时间线用原有回合键和 `userMessageID` 保留错行归属。空回合参与正常布局和命中，沿用现有滚动锚与内容尺寸；富文本保持单一正文编排，超宽代码与表格各自承载横滚。原「修改后再试」关联所在行并走既有聚焦能力，保留后续历史与当前草稿，不调用会先 revert 的编辑重发。文件区用既有服务器、目录、会话值键保存 `{ filter: FilesFilter, relativeDirectory: string, artifactScope: ArtifactScope }`，使用现有 file/preview rail 高于页签内容的状态所有者。变更状态或标题只更新数据；预览切回、开合栏和切回会话恢复对应值；审查终端及预览位置走原契约。已验证写入仍按现有相对路径去重。见 `ui/renderer/codepuppy-ui/session-timeline/session-timeline-view.tsx:355,436,852`、`ui/renderer/codepuppy-ui/session-timeline/session-timeline.tsx:404`、`ui/renderer/codepuppy-ui/session-workspace/session-edit-user-message.ts:46`、`ui/renderer/codepuppy-ui/session-workspace/session-workspace-shell.tsx:534,578`、`ui/renderer/features/preview/files-panel.tsx:69,218`。
- 全局搜索使用当前 Dialog 的 opening focus 接缝直接把焦点归给已有 combobox，关闭还原原焦点，选中结果时由原结果导航接管。以真实按键顺序确认指令分派、弹层打开、focusin、paste 目标和查询更新，并观察原草稿有没有被粘贴污染。若 paste 时焦点已经正确，分叉核查原生菜单分发与剪贴板路由。轨迹仅记录事件和焦点属性。见 `ui/renderer/features/command-palette/command-palette.tsx:111,134`、`ui/renderer/shell/app-shell.tsx:149`。

### 4.5 安装事实、来源与测试反馈（AC-10、11、12）

- 已核实工具 subject 的安装 part 由现有工具卡投影保存持久 stage。最终 committed、拒绝或错误由当次回执/part 决定，即便当前没包、包已删、请求内存记录过期或状态查询失败。进行中的卡只用同请求实际在途的证据。历史终态缺失显示未确认。当前连接使用 Hub 的同一类型化连接投影，加载、缺席、失败、重连随当前查询，不覆盖安装终态。回合步骤的计时继续使用既有真实时点和格式，辨明推理不足半秒可舍入为 0 秒。见 `packages/ext/src/hub-tools.ts:211,381`、`ui/renderer/codepuppy-ui/session-timeline/timeline-model.ts:205`、`ui/renderer/codepuppy-ui/session-timeline/cards/hub-install-card.tsx:109,191`、`ui/renderer/codepuppy-ui/session-timeline/process-fold.tsx:100`。
- 现有 sourcesSearch IPC 继续以查询及请求 ID 调用同一五源聚合，与 #1950 的同词重试、缓存和安装完整性合同一致。同词重试时 renderer 按查询代次及 `source` 合并进度，保留尚未结算来源的同词可用结果，收到该来源当前有效状态时才覆盖其自身。旧代响应不可覆写新词或清空后的视图。全部来源成功结算且结果全空时才显示无匹配。仅修改共享 Registry validator 的合法数字起首域名标签边界，真正坏记录仍按整源格式失败。同源错误由其它来源隔离；沿用 `allPluginSourcesSucceeded` 判定完整性。精确坐标重新验证身份、版本、发布材料、包内容与原批准计划。只有能在原链路重现中继 2xx 畸形响应时再裁决是否扩大 relay/direct 回退。见 `ui/main/ext-ipc.ts:1118`、`ui/main/plugin-sources.ts:80,362,418,481,845,909,999,1019`、`ui/main/install-from-source.ts:62,229`。
- 内置助手行用已安装/搜索共用的来源与范围展示。Esc 收起操作菜单并归还焦点，重试不串到助手配置命令。账本是否加载与 Hub 连接检查各读实际资源。现有 extensions-reconnect 继续接受包、范围及可选组件；返回现有 `PackageActionResult.status` 与同一次 `attempts: ReadonlyArray<{componentId: string; outcome: "connected" | "failed" | "unconfirmed"; reason?: string}>`。扩展现有收敛内部结果以携带 `applyAt` 实际选中的图范围与节点组件身份；以该范围和图节点从 `name` 映射回 `componentId`，筛掉同名的其它范围。缺匹配结果为未确认。原 scope 有项目取原项目；全局仍使用 main 已配置默认工作区与实际活跃目录，复用已有 `applyAt` 和收敛选中的真实适用范围，禁止 UI 填任意路径重开连接。只有至少一项确有同次尝试、且全部适用目标都已 connected 时才显示通过。一处明确 failed、disabled、needs_auth、未完成客户端注册或 unavailable 时保留该组件的实际原因和既有处理方向；pending、not-loaded、无可归属的尝试或部分观测中断时未确认，有明确信息可并存。收敛输出没有观测原因时不合成；异步回调仅应用于原组件和范围。见 `ui/main/ext-ipc.ts:277,283,1207,1292`、`ui/main/package-mcp-activation.ts:112,153,245,338`、`ui/renderer/extensions/extension-hub.tsx:1988,3137,3156`、`ui/renderer/extensions/installed-package-detail.tsx:196`。

### 4.6 有界取证与观测（9.2、9.4 及现场疑点）

复用脱敏启动时间线与既有结构日志/测量点，只允许阶段、时间、原操作关联值、代次、状态码及枚举型错误因子。无正文、认证头、令牌、绝对用户路径、原始响应或菜单文本。

| 问题 | 分叉判据 |
| --- | --- |
| 自动化启动边界 | 分别断开暂存 POST 的受理前/后，停止或预算在切档前/后，覆盖 204 同时已送达、重连、新代、迟到云交付。对专用会话核对普通提示、切档、技能、压缩、合成回流、清撤回、移动、原生调度和托管恢复均不会在暂存阶段经打开结果、切会话、恢复或重载触发。对永久放弃的暂存项，同代重连和重开仅执行只读探针与取消。验证原输入未开始或已确切中断、原围栏与资料仍归本次、下一项按原串行规则开始；出现额外唤醒即返回 §4.1。唤醒接缝见 `packages/core/src/session/session.ts:149,187,253,275,323,351`、`packages/core/src/session/move.ts:157`、`packages/core/src/schedule.ts:439,520`、`packages/server/src/process.ts:113`。 |
| 原通知边界 | 待确认后重读成功只通知一次。切档已提交而取消先于投影送达时，只出现空闲事件且没有持久原用户输入，两个通知出口均保持静默；下一次真实交互照常通知。 |
| RUN 首个运输断点 | 同 run 关联 SDK route 和起止、响应头已到标志及归类 cause，和受理/idle 时点对齐。若首 wait 已返回或失败路由是 POST，则排除首 wait 假设。GET form 警告独立。 |
| SEND 草稿重挂 | 按同提交记录受理、只读回查、晋升、目录有无、路由提交、卸载与 toast 分支。受理回执在先而路由未提交则定位交接；读取缺席则继续确切消息/事件分叉。 |
| 性能区间 | 提交和气泡上屏、持久受理、模型准备、第一输出及回合结算分别记点。共同约 14–15 秒落在助手 ID 到 attempt，按估算、请求 hooks、attempt 起点分割；两次首发随后约 33/71 秒才在相同目的地看到隧道允许，记录 CONNECT 到达、上游可用、模型输出以区分。首发与续聊各自归因；资源、导航和重载按既有样本办法区分进程与可见结果。现有样本不支持统一 SLA 或泄漏结论。 |
| B5、C2 与 B4 | Registry 按源/中继选择、HTTP 状态、页序与校验阶段区分响应和本地拒绝；查询全部结算后再判空。连接测试对齐账本读回和同次收敛结果。用实际指针及 Esc 路径区分来源重试与助手隐藏。历史安装重放保留 stage 并同时观察当前包加载、已删和失败；既有现场缺帧不当作已归因。 |

## 5. 数据与失败

原操作身份承担幂等，结果读取不建立第二份执行。暂存进入 inbox、切档、取消、投影和终态各使用已有引擎事务/序列。原运行与无人值守隔离由引擎和既有 main 登记持有；运行历史保存同次来源及读到的结局。许可撤销、分代退出、明确停止、时间预算各按本源结算。文件与历史更新允许单边成功，靠本来已经确认的运行、会话及文件关联重新显示，旧目录没有可信归属时以已有入口收口。读取已绑定项目继续走围栏、Safe WorkspaceFile、托管校验及授权现状。连接/搜索的部分结果继续在各自原来源可见，退出或旧请求重入时只提交当前身份匹配的帧。无数据迁移。

## 6. 架构落点

| 模块 | 所有权与依赖 |
| --- | --- |
| 桌面 main、preload、shared | 调度器、现有任务存储和项目 run 路径承担运行身份；现有 SDK 提供引擎的接受与结果；IPC 只投影本机权限允许的结果。主窗口临时只拥有打开目标。 |
| renderer / routes、会话状态与组件 | route 与页签负责草稿交接，原引擎同步持有会话数据，composer/dock 持有等待和按键反馈。现有会话 rail store 保有单会话视图状态，富内容和焦点在相应 Feature 与 Design System 接缝内。 |
| 定制中心 main/renderer | 现有来源聚合持有完整性与证据；现有 Hub 投影持有当前连接和安装账本；历史卡只取已核实工具 part，renderer 读取 main 投影，不自行查询账本或重做规则。 |

沿用 [模块地图](../../architecture/modules.md) 与 [K1/K2](../../architecture/constraints.md)。本设计的运行、连接、产物各只有一个规则/事实所有者，沿用已接管的图与 IPC 签名方向。现有 MCP 状态子串偏离在本次涉及的新反馈上使用既有类型化观测，独立旧状态投影清理未纳入本候选。开第二引擎无法纠正失联状态，还会改变自动化批准义务。全局事件仓会复制已有历史与即时权威。直接从报告正文或搜索结果按路径安装/打开会绕过已有验证。没有新协议代次、外部依赖、数据库或守卫。

## 8. 拆分决定

适用仓库仅 alpha-code。运行与诊断的共享契约由桌面 main 产出并由原 IPC 消费；renderer 通知归属消费已有主进程运行身份与会话事件。实施计划按既有职责和验收依赖拆分。

## 9. 回滚

无不可逆数据迁移或新外部状态变更。

## 10. 裁决与审查结论

| 本设计采用的边界 | 依据 |
| --- | --- |
| 已受理与最终结算分别取证；未核实交付保持可读。保留真正停止、超时和完成的语义 | 已批准无人值守 v5、#2004、P-01–03 与本版规格 AC-01/02 |
| 首发对账和晋升分别保证；错误操作沿用原草稿聚焦；旧空回答无确证时保留已有说法 | 已批准首页与草稿 AC、#1318、P-03–04；草稿重挂首因按 §4.6 核实 |
| 历史安装、真实连接与来源完整性各消费自己的证据 | 已批准桌面权威 AC-03、#1950、P-05；沿用同词重试和真实坏项全源失败，原中继响应和菜单偶发误隐藏仍待证 |

| 审阅版本与范围 | 审计方 | 结论和吸收 | 留档 |
| --- | --- | --- | --- |
| R1 规格快照 `198495f8b1bb`、设计快照 `657fecab2536`，预审批可实现性 | Claude Opus 5.5、Gemini 4 Carbon High | 两方要求修正后再送审。吸收待确认持久形状、同次终态通知、区分原调度/预览/会话归属、创建 ID 与精确对账、待送投影、既有文件筛选类型、来源重试逐源合并和组件尝试回执。§3/7 按模板保留为退役编号。 | 旧版缺 AC-02 有效放槽条件。R1 未审阅本版的暂存与启动契约，该决策交 R2 单独复核。 |
| 受理断开后的放槽 | 已冻结，证据见 §4.1 | 采用现有 `queue + resume:false` 与同项已验证激活。正常 POST 加健康负读/晚到守卫，可能在轮询前已开启外部动作。删除会话只有删除后外键挡写，没有将“空”判定和删除封成原子门，能误删竞态中的会话/子项。自动重发会复活取消后已无 inbox 行的同 ID。拒绝三种路径。 | 历史首错、资源停顿、原中继体和菜单误隐藏仍是取证事项。 |
| R2 候选快照 `760bf9e3a31f`，仅 AC-02 的 §4.1、§10 | Claude Opus 5.5 | 定向只读结论 `FIXED` 适用于设计前提。核实暂存不触发执行、队列行切档有前置条件、取消 204 仍需精确读取、启动前可安全放槽。现稿保留相同的停启判据。通知关联标记和可见目标的内部投影不改变启动、取消或放槽条件。 | §4.6 吸收其它唤醒入口和暂存后清理只取消的定向探针。现场验证见 §4.6，由实施与真机回归完成。 |

2026-12-16 owner 批准了本版规格、技术设计和样张。

> 批准，按这版 spec/design 和 UI 样张继续，分 scope 逐个派发 Claude 主刀开发，Codex 负责独立审计，主 session 只做编排。所有问题处理完后再用 computer use 全面跑一轮真机回归测试。

编排器依据 R1 双模型审阅、R2 定向复核和本次批准，冻结候选 `dfbf38e68f40` 的技术决定。该决定覆盖本版规格与样张所列范围。
