---
id: DESIGN-v033-core-reliability
title: 0.3.3 核心可靠性接缝（引擎活性、Location 级收敛、回合准入、遮盖故障隔离）技术设计
summary: 冻结 Wave 0-A 三簇的跨层契约：引擎连接门不再因探活失败卸载工作台、每服务器单客户端单事件流、重载只发差集且仅用户「立即重载」可强制、声明式插件与连接器变更在 Location 内收敛不重启引擎、凭据拉取超时不再重启引擎；发送带客户端 messageID 幂等对账、普通发送一律排队、回合阶段投影与空回合判定；冷启动时 MCP 收敛不再扣住插件就绪闩；遮盖诊断零秘密、执行事实与正文分两层、失败写入接地。
kind: tech-design
status: approved
spec: SPEC-desktop-ux-standardization
spec_version: 1
review:
  rounds: 1
  reviewed_sha: 13d09f9814
  verdict: approved
owners: [owner]
last_reviewed: 2026-12-06
---

# DESIGN-v033-core-reliability｜核心可靠性接缝 技术设计

本文只记决定：跨 `packages/core`、`packages/ext`、`packages/ui-mac`（main + renderer）的契约、落点、失败与幂等语义及送审前裁决。改哪些文件、先后顺序和具体用例归实现会话按 `delivery-spec` §1 选定的执行计划；§3、§7 已退役，编号不复用。

## 1. 基线

- **性质**：0.3.2 正式包真机 QA 后的结构性修复 Wave 0-A（三簇 A1 + A2 + A3），由总跟踪 `impharaon/alpha-work#303` 授权；不新增产品能力，不另立规格。验收锚点取自下列已批规格（链接钉在 `1d8f1db551e6a6d3b17a1a140cd14b0572d13f85`）：
  - [SPEC-desktop-ux-standardization v1](https://github.com/impharaon/alpha-code/blob/1d8f1db551e6a6d3b17a1a140cd14b0572d13f85/docs/specs/desktop-ux-standardization/spec.md)：BR-09、AC-14（持久输入排队可见，用户继续发消息时处理状态可见）。frontmatter 的 `spec` 指向它，因为 A2 的排队语义是本设计唯一的产品可见行为改动。
  - [SPEC-secrets-usable-not-visible v8](https://github.com/impharaon/alpha-code/blob/1d8f1db551e6a6d3b17a1a140cd14b0572d13f85/docs/specs/secrets-usable-not-visible/spec.md)：BR-03、BR-05、BR-07、AC-08（遮盖失败整段隐藏、退出码仍可见）。
  - [SPEC-stored-credentials-fence v2](https://github.com/impharaon/alpha-code/blob/1d8f1db551e6a6d3b17a1a140cd14b0572d13f85/docs/specs/stored-credentials-fence/spec.md)：BR-05、AC-05（主进程迟迟不应答时这次装载不使用旧表、进入恢复路径、用户不需要重装或重启）。
  - `alpha-code#1563` AC1（已关闭）：普通对话不受挂起连接器影响。
- **覆盖票**：

  | 票 | 簇 | 本设计承接的小节 |
  | --- | --- | --- |
  | `#1918` 首发报失败并清空输入、后台已有答复 | A1 + A2 | §4.1、§4.2、§4.6、§4.7 |
  | `#1919` 单个插件变更使其他插件转圈、工作区跳到断连页 | A1 | §4.1、§4.4、§4.5 |
  | `#1920` 切换项目后引擎恢复选回另一工作区 | A1 | §4.1、§4.2 |
  | `#1932` 有消息排队时上一回合缺少最终答复 | A2 | §4.7 |
  | `#1946` 五分钟无可辨进展 | A2 | §4.8 |
  | `#1963` 冷启动时握手中的连接器拖住短问 | A2 | §4.9 |
  | `#1318` 空返回提示（已关闭，判定扩面） | A2 | §4.8 |
  | `#1943` 遮盖回落隐藏、随包工具来源未知 | A3 | §4.10、§4.11 |
  | `#1960` 四种办公附件始终显示未读 | A3 | §4.11 |
  | `#1961` 写入失败后仍给出产物名 | A3 | §4.12 |

- **已定勿重开（owner 2026-12-06，编排器转述）**：① ADR-051 修订——声明式插件 / MCP / 连接器变更在 Location 级收敛，**不重启** sidecar 引擎进程；只有宿主可执行代码变更才重启引擎。② 零 v1 复活（保留 OpenCode 2 V2 `Session.prompt` / `SessionInbox`、ADR-056～058 五层前端权威、ADR-004 原生 HTTP 云直连）；不新增任何用户确认、限额、配额、强制等待或诊断术语墙（CLAUDE.md 原则 1）。
- **输入**：编排器提供的三家审计综合（A1～A3 簇，仓外文件）。本设计在 `1d8f1db551` 上逐条复核了承重断言，两处与代码不符的已在 §10 订正（R3、R19）。

## 2. 地面真相

调查边界：只回答「每簇的断裂点在哪、现有哪条权威可以复用、哪里必须开口」。以下全部在本 worktree `1d8f1db551` 用源码阅读与 `rg -n` 核对，未运行桌面程序；`#1963` 冷路径中有一个分支无法静态定案，停止条件与诊断见 §4.9.3。

### 2.1 A1 引擎活性与重载

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 连接门在任何一次探活失败时卸载整棵工作台 | `packages/ui-mac/src/renderer/shell/root.tsx:85-120`（`<Show when={healthy() === true} fallback=…>` 包住 `props.children`，含 `ShellRoutes`） | 探活失败 = 路由、首页选择、草稿、终端全部销毁；这是 `#1918` 清空输入与 `#1920` 选回另一工作区的共同放大器 |
| 健康只来自单次 3 秒探活 | `packages/ui-mac/src/renderer/stores/engine-server.tsx:11-12`、`:52-61`（`Promise.race([health, 3s])`）、`:92-96`（10 秒轮询）；探活 = `api.server.info`（`renderer/services/engine-client.ts:395`） | 引擎忙于长回合时（`#1918` 引擎 PID 未变）一次慢应答即判死 |
| 服务端事件流有 15 秒心跳 | `packages/server/src/handlers/event.ts:13-25`（`server.connected` 首帧 + `Stream.tick("15 seconds")` 注释心跳） | 活性信号已存在，只是渲染端没读 |
| 客户端有「收到任何帧」钩子，渲染端未接 | `packages/client/src/shared-events.ts:14-18`（`onActivity`）；`packages/client/src/promise/generated/client.ts:336`；`renderer/services/engine-events.ts:268-275`（`streamEngineEvents` 未传 `onActivity`） | 开口只在渲染端自有服务层 |
| 同步 store 已有连接标志与重连循环 | `renderer/stores/engine-sync.tsx:171`（`global.connected`）、`:316-332`（`server.connected` ⇒ connected、重新 bootstrap）、`:340-350`（流结束 ⇒ connected=false、1s→10s 退避重连）、`:364-367`（`on`） | 「重连只换底层传输」的机制现成 |
| **生产渲染端已是每服务器一条事件流** | `renderer/index.tsx:258-262`（`events: (listener) => sync.on(listener)`）；`sidebar/use-projects.ts:584-621`、`extensions/use-extensions.ts:930-957`、`codepuppy-ui/background-problem-watcher.tsx:127-179` 均优先用共享 `events` | 审计「三处各开事件流」不成立（§10 R3）；剩余重复是各自 `createEngineClient` 的 HTTP 客户端（`use-projects.ts:633-643`、`use-extensions.ts:969`、`background-problem-watcher.tsx:171`）与仅在无共享流时才走的后备流 |
| 首页选择只存在组件局部 | `renderer/codepuppy-ui/CodePuppyHome.tsx:51`（`chosenWs` 局部 signal）、`:63` | 组件一卸载即回落默认目录 |
| 会话目录在重连窗口内会短暂变空 | `renderer/index.tsx:163`（窗口级 `workspaceDirectory`）、`:274-286`（`sync.session.directoryOf(id)` 未定位前为 undefined）；`shell/root.tsx:152-170`（`WorkspaceTerminal` 以目录为键整棵重建） | 需「同一会话保留上次已解析目录」 |
| 引擎换代会整页重载、路由靠重载位置恢复 | `renderer/reload-place-store.ts:33-58`；`renderer/index.tsx:154-157` | 窗口级选择要与重载位置同一持久范围 |
| 重载请求发出**全部**包的条目 | `packages/ui-mac/src/main/ext-ipc.ts:292-293`（`graphs.flatMap(...)` 取作用域内全部包图） | `pendingFor(directory, itemID)`（`main/reload-coordinator.ts:204-212`）把无关插件都标成「待重载」⇒ `#1919` 其他插件转圈 |
| `force` 语义被写反 | `ext-ipc.ts:284`（`force = nextPackages === previousPackageDefinitions`：包集合没变的启停反而强制）；`:319`（原生来源开关 `force: true`）；合法来源只有 `renderer/extensions/use-extensions.ts:912-914`（`"user: reload now"`） | 强制会跳过忙碌等待（`packages/ext/src/reload-scheduler.ts:178-200`），在跑的会话被打断 |
| 重载端点重建**每一个**已加载 Location 并取消待审批 | `packages/protocol/src/groups/location.ts:51-58`（描述原文：Pending permissions and forms are cancelled）；`packages/core/src/location-service-map.ts:20-36`；调度器只用这一条（`reload-scheduler.ts:202`） | 上游无按 Location 重建的端点；作用域收窄只能靠「少发、只发差集、不强制」 |
| 连接器变更走整进程重启 | `ext-ipc.ts:264-295`（`connectorChange` 含 `startupDefinitions` 与 `customMcpDefinitions`）；`main/reload-coordinator.ts:138-161`（`reloaded` 后 `restartConnectors`）；`ext-ipc.ts:246`、`main/index.ts:1009`（`officialRuntime.refresh` ⇒ `requestSidecarRespawn("connector-change")`）；宿主代码变更直接 `officialRuntime.refresh()` 不等空闲（`ext-ipc.ts:289`） | 违反 owner 裁决 ①；宿主代码重启也会打断在跑工具 |
| 包 MCP 已有按名串行的运行时收敛，经引擎 API 逐 Location 生效 | `main/package-mcp-activation.ts:90-103`（`createManagedMcpConvergence`）、`:217-290`（`client.experimental.mcp.add/connect/disconnect/remove`）；`ext-ipc.ts:234-258`；引擎覆盖层 `packages/core/src/mcp/index.ts:1102`（`overrides`） | 包 MCP 的 Location 级收敛机制现成，不需要重载或重启 |
| 引擎配置文件热重载已存在、逐服务器收敛 | 显式层 = main 写的 `user-last-good.jsonc`（`main/codepuppy-config-injection.ts:233`）；`packages/core/src/config/discovery.ts:148`、`config/watch.ts:20`（显式文件进监视计划）、`config.ts:371-394`（变更 ⇒ `config.updated`）；`config/plugin/mcp.ts:24-31`（⇒ `mcp.reload()`）；`mcp/index.ts:1141-1152`（只替换/移除变了的服务器）；agent / command / skill / policy 等经 `config/plugin/entry-observer.ts:20` 同样热加载 | 声明式 agent / command / 技能路径变更可以不重建 Location |
| 停用包 agent 的意图写在 fork 时冻结的内联配置里 | `main/codepuppy-config-injection.ts:493-498`（包 MCP 名一律内联中和、停用 agent 内联 `{disabled:true}`）；内联层排在显式层之上（`packages/core/src/config.ts:337-342`）；显式层投影本就跳过停用项（`main/packages-store/projections.ts:25`） | 这是「agent/command 启停必须重启引擎」的真实原因；运行时意图应只在热层表达 |
| 出网放行集在 main、按 CONNECT 逐次判定，但只在 fork 时重算 | `main/server.ts:361-386`（`refreshConfiguredEgressDestinations`，含 `installedMcpDestinations`），唯一调用 `server.ts:832`；`main/network-egress-derived.ts:150-160`（`setConfiguredEgressDestinations` 整份替换） | 自建连接器的出网放行可以在 main 内热替换，不必换代 |
| 进程围栏没有任何 MCP 定义输入 | `main/process-fence-plan.ts:304-343`（`PlanProcessFenceInput`：只有路径、写位置、代理端口、凭据存放点） | 连接器增删不需要 ADR-051 围栏修订推送；`FenceRevisionCommand`（`shared/execution-wire.ts:18-26`、`:68-80`，`server.ts:1048-1115`）仍只管写入范围 |
| 凭据拉取超时 / 读表失败 ⇒ 重启引擎 | `main/sidecar-credentials.ts:73-82`（10 秒无回复发 `credentials.unavailable`）、`:119-141`（`answerCredentialsMessage` 两条分支都 `respawn()`）；`main/index.ts:774`、`:1653` | 每个慢装载都可能触发一次换代；重启队列只做「1 在跑 + 1 排队」合并，不按代去重（`main/sidecar-lifecycle.ts:104-126`） |
| 写后有回执的整表推送已存在 | `main/sidecar-credentials.ts:188-200`（T2a：`credentialStoreWritten` / `credentialsPublished`） | 凭据恢复可以「推表 + 非强制重载」替代重启 |

### 2.2 A2 回合准入与冷启动

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 引擎按 messageID 幂等、先到者赢 | `packages/core/src/session/session.ts:155-194`（`Effect.uninterruptibleMask`；`messageID = input.id ?? SessionMessage.ID.create()`；先 `admission.reconcile` 命中即返回已有）；`session/inbox.ts:79-84`（只比 session 与类型，不比 delivery）、`:177-188` | 客户端只要生成并持有 id，同 id 重发不会重复入队；请求一旦到达，客户端断开也不会中断准入 |
| HTTP 已接受 `id` 与 `delivery` | `packages/protocol/src/groups/session.ts:337-356`（payload：`id?`、`delivery?`；错误：`ConflictError`、`InvalidRequestError`、`SessionNotFoundError`）；id 文法 `packages/schema/src/session-message.ts:21-25`（`msg_` 前缀 + `ascending()`） | 不需要改协议 |
| 渲染端从不传 id 与 delivery | `renderer/services/engine-client.ts:255-263`（只在调用方给了 `messageID` 时带 id，从不带 delivery）；会话页发送 `codepuppy-ui/codepuppy-composer.tsx:2032-2049`、首页 `sidebar/use-projects.ts:489` 均未给 | 引擎默认 `"steer"`（`session.ts:165`） |
| steer 在下一个步骤边界插入，queue 等回合结束 | `session/inbox.ts:53-57`（`"steer"` 只升 steer；`"input"` 在空闲边界可升一条 queued）、`:565-588`；`session/runner/llm.ts:70-77`、`:175` | 忙时追发落成 steer ⇒ 上一回合工具结束后的终稿被新输入抢占（`#1932`）；空闲时 queue 立即被取走 |
| 「立即插入」已存在 | `renderer/features/session-dock/inbox-queue.ts:84`（`insertNow` ⇒ `session.inbox.update(..., "steer")`）、`:25-29`（`inbox.list` / `cancel` / `update`） | steer 只需这一个来源 |
| 发送失败时会话页保留草稿，首页在接口未返回时视为失败 | `codepuppy-composer.tsx:2032-2049`（失败 toast、草稿保留）；`:1925-1969`（首页 `startChat` 返回 undefined ⇒ toast） | 歧义错误（传输断开 / 超时）与确定错误不分 |
| 状态投影只有 busy / retry / idle | `renderer/services/engine-events.ts:23-35`（事件集）、`:205-262`（`text.started/delta`、`tool.input.started`、`tool.progress`、`tool.success/failed`、`inbox.*`、`execution.started` ⇒ busy、`retry.scheduled` ⇒ retry、回合结束 ⇒ idle） | 阶段所需事件全部已在流上，只缺投影 |
| 空回合判定要求 `finish=unknown` 且输出 0 | `codepuppy-ui/session-timeline/timeline-model.ts:956-978`、`:1434`；呈现行 `session-timeline-view.tsx:806-830`；文案 `i18n/zh.ts:1807-1811`（owner 2026-09-11 裁决：不断言内容安全） | 扩面判定可复用同一行与已批文案 |
| 准入前等插件就绪闩 | `session/session.ts`（`instances.provide` ⇒ `SessionPrompt.prepare`）⇒ `session/prompt.ts:40`（`yield* Plugin.awaitActivation`）；运行器 `session/runner/llm.ts:78`、`:225` 再等一次 | 闩被扣多久，短问就等多久 |
| 插件激活扣住闩跨过整个 `State.batch` | `packages/core/src/plugin.ts:115-160`（`acquireUseRelease(hold(), …)` 内 `State.batch(...)`）、`:266`（`awaitActivation: ready.await`）；`packages/core/src/state.ts:96-112`（batch 结束时**等完**所有通知再返回） | 批内任何状态通知的耗时都算进准入等待 |
| MCP 的状态通知同步等完收敛，变更的服务器同步握手 | `mcp/index.ts:1205`（`notify: State.reconcile(... reconcileLock.withPermit(reconcile()))`）；`state.ts:118-127`（`Fiber.await`）；`mcp/index.ts:1121-1137`（首次启动 fork，不等）对比 `:1141-1152`（变更：打断旧启动后 `replaceServer`；新出现的服务器同样同步 `replaceServer`）；`:979-996`（`replaceServer` 内 `yield* entry.connection.start`，即完整握手） | 激活批内若有服务器定义变化，闩被扣到该服务器握手结束（实测 22 s / 50 s / 18 s） |
| 激活期间 ext 会改写 MCP 定义 | `packages/ext/src/plugin.ts:470-505`（`mcp.transform`：Office 服务器环境 `await documentHost().pythonEnvironment(...)` 与停用标记）；`packages/ext/src/policy/index.ts:388-396`（`{workspace}` 替换） | 与上一行合起来即 `#1963` 的静态链；是否落在「首次启动之后」需真机确认（§4.9.3） |
| 2 秒宽限只管模型调用读工具表 | `mcp/index.ts:176`（`STARTUP_GRACE_MS`）、`:1355-1365`（`awaitStartup`）；`packages/core/src/tool/mcp.ts:173-180`（`flush`），由 `session/context.ts:127-133` 在准入**之后**调用 | 解释「有 2 秒宽限仍被拖住」：阻塞点在准入前的就绪闩，不在宽限 |
| 其他准入前等待有界 | `packages/core/src/config/codepuppy-project-gate.ts:343-363`（原生来源同步）经 `packages/ext/src/hub-bridge.ts:141`（`DEFAULT_TIMEOUT_MS = 20_000`）；`#1963` 隔离宿主两次冷样本都记到 native source sync timeout（该宿主无桌面 IPC） | 有界、不依赖 MCP；保留，纳入诊断 |

### 2.3 A3 遮盖与交付

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 宿主文件读失败的放行集过窄 | `packages/ext/src/secret-files.ts:269-282`（`available()` 只放过 `ENOENT` / `EACCES` / `EPERM`）；扫描 `:101-168`、刷新 `:213-224` | 任何其他错误（锁住的浏览器 SQLite 等）⇒ 整次刷新失败 ⇒ 本 Location 后续每次调用都隐藏 |
| 所有遮盖失败路径静默吞错 | `packages/ext/src/secret-mask.ts` 的 `catch {}`：`:254`（capture）、`:283`（read）、`:295`（begin）、`:321`、`:327`（result）、`:355`、`:359`（error）、`:379`（progress）、`:394`（preview） | 无法从日志判断真机诱因 |
| 已有释放排空 | `secret-mask.ts:44-52`（`closing` 后只收在跑调用，`settle` 在 `calls.size === 0` 才 `files.dispose()`）；SPEC5-03：释放期间的 shell capture start 一律扣留（`:215-218`） | 排空机制现成；虚假「Location released」来自强制重载打断在跑工具（A1） |
| 隐藏分支丢失来源快照与内层调用回执 | `secret-mask.ts:126-131`（`hiddenMetadata`：`toolCalls: []`，`codepuppyDisplay` 只取 `state.published`）；首个 progress 失败时 `published` 为空（`:368-386`） | 随包工具显示「第三方·未知」（`#1943`）；附件「已读取」判据读不到内层调用（`#1960`） |
| 来源快照由策略在决策时写一次 | `packages/ext/src/policy/display.ts:19`（`DISPLAY_KEY`）、`:21-29`（`displaySnapshot` 经 `parseToolDisplaySnapshot`）、`:52-57`（progress 包装）、`:79`、`:87` | 可信来源只有策略的按调用快照，不是工具交来的同名字段 |
| Code Mode 内层回执形状 | `packages/core/src/codemode/tool.ts:30-34`（`{ tool, status: "running"｜"completed"｜"error", input? }`）、`:126`、`:169-176` | `input` 是动态数据，可能含秘密；`tool` 与 `status` 是执行事实 |
| 附件「已读取」按 Code Mode 路径与附件路径判定 | `renderer/codepuppy-ui/session-timeline/timeline-attachments.ts:83-104`（`officeCallsOf`）、`:115-130`（`attachmentReadOf` 比对 `input.path`）；附件路径文法 `packages/ui-mac/src/shared/attachment-path.ts:5`、`:55`、`:77-80`（`attachments/<uuid>/<单段名>`，名字已在用户消息元数据里） | 可信面要保留「这次调用读的是哪个暂存附件」，且只能是附件文法内的路径 |
| 「本次产出」只认已完成的写入回执并逐个 stat | `renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts:58-80`（只收 `completed`；`metadataOnly` 跳过）、`artifacts-core.ts:144-163`（present / missing / unknown） | 交付面本已接地；来源快照丢失会让成功写入被 `metadataOnly` 漏掉 |
| 失败写入已有一条「别找绕路」提示通道 | `packages/ext/src/policy/display.ts:108`、`:142-157`（`attachWriteDenied`，仅 EPERM）；注入登记 `packages/ext/src/context-injection.ts:614-615`、`:639-647`（`tool-failure` sink） | 失败写入接地复用同一 sink，不另开通道 |

## 4. 接口契约

### 4.1 引擎连接生命周期（`#1918`、`#1919`、`#1920`）

权威：`renderer/stores/engine-server.tsx` 的 `EngineServer`（server 级，ADR-056 决定 4）。连接门 `shell/root.tsx` 只消费它的投影；传输由 `stores/engine-sync.tsx` 持有。

```ts
// stores/engine-server.tsx —— 每个服务器 key 一份
export type EngineConnectionPhase = "cold-booting" | "unreachable" | "ready" | "reconnecting"
export type EngineConnectionState = {
  phase: EngineConnectionPhase
  /** 进入当前 phase 的时刻(ms) */
  since: number
  /** 最近一次收到事件流任何一帧(含 `: heartbeat` 注释帧)的时刻;从未收到为 undefined */
  lastActivityAt?: number
  /** 「两次探活之间没有任何流活动」前提下连续失败的探活次数 */
  quietProbeFailures: number
  /** 这个服务器是否曾进入过 ready(探活成功或收到流活动都算) */
  everReady: boolean
}
// EngineServer 新增只读访问器;既有 healthy(key) 保留为 phase === "ready" 的派生,不再单独写入
connection(key?: Conn.Key): EngineConnectionState

// stores/engine-sync.tsx —— 开口
createEngineSync(input: { client: EngineClient; openLink?: (url: string) => void; onActivity?: () => void })
/** 非终结:中止当前事件流,由 `start()` 的既有循环立即重订;不清 store、不换 client、不触发 dispose */
EngineSync.reconnect(reason: "stream-stall" | "probe-failures"): void
```

推导规则（冻结）：

1. **输入只有两个**：事件流活动（`streamEngineEvents` 把 `onActivity` 透传给 `EngineSync`，再经 `createEngineSync` 的 `onActivity` 回报给 server）与既有探活（`HEALTH_POLL_MS`、`HEALTH_TIMEOUT_MS` 原值不变）。
2. 探活成功 ⇒ `quietProbeFailures = 0`、`phase = "ready"`、`everReady = true`。
3. 收到任何流活动 ⇒ 更新 `lastActivityAt`、`quietProbeFailures = 0`、`phase = "ready"`、`everReady = true`。
4. 探活失败（含超时）只有在「上一次探活之后没有任何流活动」时才计数。
5. `!everReady`：`quietProbeFailures < 2` 一律 `cold-booting`（首个探活在引擎尚未监听时失败，不再在 0 ms 闪出「连不上引擎」）；`>= 2` ⇒ `unreachable`。
6. `everReady && quietProbeFailures >= 2` ⇒ `phase = "reconnecting"`，并调用 `sync.reconnect("probe-failures")`。
7. **半开事件流独立检测**：`everReady` 且 `now - lastActivityAt > STREAM_STALL_MS` ⇒ `sync.reconnect("stream-stall")`，`phase` 不因此改变（HTTP 探活可能仍成功）。`STREAM_STALL_MS = 2 × 服务端心跳周期 + HEALTH_TIMEOUT_MS = 33 s`；渲染端的心跳周期与 `packages/server/src/handlers/event.ts:23` 的 `"15 seconds"` 用一致性检查绑定，不各写一份（K2）。
8. `EngineSync` 收到 `server.connected`：退避延迟复位到 `1_000`（`engine-sync.tsx:340-350`）；若这不是该 sync 的第一次连接，调用 `notifySseReconnected()`（`renderer/runtime-recovery.ts:100`）——接替将被删除的 `sidebar/use-projects.ts:607`，保住 `codepuppy-composer.tsx:1772` 的恢复路径。

连接门渲染（冻结）：

| 条件 | 渲染 | 子树 |
| --- | --- | --- |
| `cold-booting` | 既有启动面「正在启动本地引擎」（`root.tsx:89`） | 不挂载 |
| `unreachable` | 既有「连不上引擎」与三个动作（`root.tsx:90-113`） | 不挂载 |
| `ready` | 子树 | 挂载 |
| `reconnecting` | 子树 + 顶部非阻断提示：沿用现有文案「连不上引擎」与动作「重试」「重启本地引擎」「换到 …」，组件取设计系统既有提示条（ADR-057 Tier 3 `InlineNotice/Banner`） | **保持挂载** |

不变量：

- **I-A1** 子树（`MenuCommandBridge`、`TurnNotifications`、`ShellRoutes` 及其下全部）在某服务器首次 `ready` 之后，**不因该服务器的探活或事件流状态而卸载**。只有用户主动切换服务器（`setActive`，`EngineServerProvider` 的 keyed `<Show>`）与引擎换代引发的整页重载（I-11 / BR-07）会重建子树。
- **I-A2** 不新增配置项、不新增用户等待：阈值 2 是「容忍一次瞬时失败」的最小值，节拍沿用既有常量，停顿窗口由服务端心跳派生。提示条不阻挡任何输入。

### 4.2 窗口级工作区选择（`#1920`）

权威：新的窗口级 store，落在 `renderer/stores/`（ADR-056 决定 4 的 window 级）。

```ts
// stores/window-workspace.ts
export type WindowWorkspaceChoice = { serverKey: string; directory: string }
export type WindowWorkspace = {
  /** 首页 chip 的显式选择;undefined = 未显式选择(落默认对话目录,ADR-025 2026-07-28 修订不变) */
  homeChoice(): WindowWorkspaceChoice | undefined
  chooseHome(choice: WindowWorkspaceChoice | undefined): void
  /** 会话页:同一 sessionID 的最后一次已解析目录 */
  lastSessionDirectory(sessionID: string): string | undefined
  rememberSessionDirectory(sessionID: string, directory: string): void
}
```

- 持久范围与 `reload-place-store.ts` 相同：跨整页重载存活、跨应用重启不存活。
- `CodePuppyHome` 的 `chosenWs` 改读写 `homeChoice()`；仅在 `homeChoice().serverKey` 等于当前服务器 key 时生效。默认目录口径（`CodePuppyHome.tsx:54-64`）不变。
- `index.tsx` 的会话目录投影改为：`sync.session.directoryOf(id) ?? lastSessionDirectory(id)`；解析出值即 `rememberSessionDirectory`。重连、重载期间不再出现 `undefined → 目录` 的跳变，`WorkspaceTerminal` 不因此重建。
- 选择只被用户显式改动（chip、打开项目、新对话入口）或切换服务器清除；连接门、重连、整页重载都不清除。
- 路由状态不另存：I-A1 之后 `ShellRoutes` 的 `MemoryRouter` 不再随连接门卸载，路由在重连期间原样保留；整页重载仍由 `reload-place-store.ts` 恢复。

### 4.3 每服务器单客户端单事件流（ADR-056 决定 2）

```ts
// sidebar/use-projects.ts 的 ServerInfo —— 新增 client(开口)
export type ServerInfo = {
  baseUrl: string
  fetch: typeof fetch
  events: (listener: (directory: string, event: EngineEvent) => void) => () => void
  auth: EngineSync
  /** 该服务器唯一的原生客户端 = EngineServer.client(key) */
  client: EngineClient
}
// services/engine-events.ts —— streamEngineEvents 新增活动回调(开口)
streamEngineEvents(api: EngineApi, emit: EngineEmit, options: { signal: AbortSignal; internalDirectories?: () => Promise<EngineInternalDirectories>; onActivity?: () => void })
```

- `EngineClient` 只由 `EngineServer` 按连接身份构造（`engine-server.tsx:46`）；渲染端其余生产代码不得自行 `createEngineClient` 连接已在清单中的服务器。`use-projects`、`use-extensions`、`background-problem-watcher` 一律取 `ServerInfo.client`。
- 事件只经 `sync.on`（`engine-sync.tsx:364-367`）订阅；`streamEngineEvents` 的生产调用点只有 `engine-sync.tsx` 的启动循环。三个 hook 的后备事件流删除：没有 `events` 就没有事件，测试夹具自行注入假的 `events`。
- `use-projects.ts:652` 的 `probeEngine` 改用 `ServerInfo.client.health()`，不再构造临时客户端；`engine-server.tsx:46` 是渲染端唯一的生产 `createEngineClient` 调用点。
- 机械门：ADR-057 的 CI 静态检查加一条——渲染端生产代码中 `createEngineClient` 与 `streamEngineEvents` 的调用点集合等于上述两处，只减不增。

### 4.4 重载请求、作用域与 `force`（`#1919`）

权威：main 的 `ReloadCoordinator`（`main/reload-coordinator.ts`）是唯一请求方；ext 的 `reload-scheduler.ts` 是唯一执行者。

```ts
// main/reload-coordinator.ts
export type ReloadOrigin =
  | "user-reload-now"        // 定制中心「立即重载」:唯一可以 force 的来源
  | "ledger-commit"          // 包账本提交后需要 Location 重建的差集
  | "native-source"          // 原生来源开关(skill/agent/command/mcp)
  | "skill-content"          // 已装包的技能内容变更
  | "model-catalog"          // 模型目录变更
  | "connector-workspace"    // 连接器工作区跟随
  | "credential-recovery"    // §4.6:凭据拉取失败后的恢复
  | "host-code"              // 宿主可执行代码变更:Location 空闲后重启引擎
export type ReloadRequestInput =
  | { origin: "user-reload-now"; scope: ReloadScope; items: ReloadItem[]; reason: string; force: true }
  | { origin: Exclude<ReloadOrigin, "user-reload-now">; scope: ReloadScope; items: ReloadItem[]; reason: string; force?: never }
// GenerationRecord.connectorChange 改名为 restartEngine: boolean,且只在 origin === "host-code" 时为 true
```

- **`force` 唯一来源**：`origin === "user-reload-now"`。IPC `ext-reload-request`（`ext-ipc.ts:858-866`）携带 `origin`；`force: true` 搭配其他 origin 时拒绝并返回 `{ ok: false, reason: "Invalid reload request" }`。`ext-ipc.ts:284` 的推导与 `:319` 的 `force: true` 删除。
- **差集 `items`**：账本提交时按作用域比较提交前后的包指纹（包 ID → 摘要、启停、组件集合），`items` 只含新增、移除、摘要或启停有变的包 ID 及其组件 ID；无差集 ⇒ 不发请求。`pendingFor(directory, itemID)`（`reload-coordinator.ts:204-212`）的条目级判定改为「在途代的差集 `items` 含该 itemID」，不再以 `connectorChange` 为前提；因此只有真正变了的条目显示待重载。经托管收敛生效的包 MCP 不产生重载代，其进行中状态由收敛结果（`PackageMcpActivationV1`，`package-mcp-activation.ts:37`）呈现。
- **执行侧**：`reload-scheduler.ts` 的忙碌等待对一切非 `user-reload-now` 请求生效（`:184-200` 原样）；一批中只要有一个 `force` 才跳过等待（`:178` 原样）。
- **`restartEngine`**：只由宿主代码变更（`ext-ipc.ts:261` 的 `hostCodeDefinitions` 指纹，及原生来源中 `kind === "plugin"`）产生。走与普通重载相同的代际与空闲等待，ext 报 `reloaded` 后 main 才经重启队列重启引擎（复用 `reload-coordinator.ts:138-161` 的流程）；不再在 `ext-ipc.ts:289`、`:319` 直接调用 `officialRuntime.refresh()`。用户「立即重载」可带 `force` 越过等待。

声明式变更的收敛机制（owner 裁决 ①，冻结）：

| 变更 | 收敛机制 | 重建 Location | 重启引擎 |
| --- | --- | --- | --- |
| 包 MCP 安装 / 启停 / 卸载（含自建连接器） | ① main 先热刷新出网放行集（§4.5）；② `syncExplicitConfig()`，显式层投影把托管包 MCP 名写成中和形态（§4.5）；③ `createManagedMcpConvergence` 按名逐 Location 收敛（`package-mcp-activation.ts:90-103`） | 否 | 否 |
| 全局包 agent / command 安装 / 启停 / 卸载 | `syncExplicitConfig()` ⇒ 引擎监视显式文件 ⇒ `config.updated` ⇒ agent / command 观察者热加载（`config/plugin/entry-observer.ts:20`） | 否 | 否 |
| 项目包 agent / command 安装 / 启停 / 卸载 | 项目包不写全局显式文件；ext 在 `plugin-package-invocation.ts:637` 的 `watchRuntimeSnapshot` 回调里调用既有 `context.agent.reload()` 与 `context.command.reload()`（`packages/plugin/src/promise/agent.ts:16`、`command.ts:25`） | 否 | 否 |
| 技能路径变更（随包技能目录、生成目录） | 同上，`skills.paths` 在显式层 | 否 | 否 |
| 已装包的技能**内容**变更、原生来源开关、`cloud` 条目、模型目录、连接器工作区 | 非强制重载请求（只带差集 `items`） | 是（空闲后） | 否 |
| 宿主可执行代码（`opencode-plugin` 组件、原生 `plugin` 来源） | `origin: "host-code"`，空闲后重启 | — | 是 |

单一属主：包 MCP 的连接只由托管收敛经引擎运行时覆盖层（`mcp/index.ts:1102`）控制；配置层（内联中和、显式定义）不得独立启动它。

### 4.5 ADR-051 围栏、出网与 fork 时冻结内容（`#1919`）

- **进程围栏不动**：连接器增删不改变 `PlanProcessFenceInput`（`process-fence-plan.ts:304-343` 无 MCP 输入），不发 `FenceRevisionCommand`；ADR-051 的修订推送仍只管写入范围（`server.ts:1048-1115`）。
- **出网放行集热替换（开口）**：`refreshConfiguredEgressDestinations(userDataPath)`（`server.ts:361`，今为模块私有）导出，由账本提交路径在托管 MCP 收敛之前调用；它整份替换动态半场（`network-egress-derived.ts:158`），代理按 CONNECT 逐次判定，替换即生效。fork 时那一次调用（`server.ts:832`）保留。**失败语义原样**：派生失败时清空动态半场（`server.ts:391-394`），已安装 MCP 目的地读不出时该半段为空（`:364-366`）——移除连接器后刷新失败只会更严，绝不保留旧集合（fail-closed）。
- **fork 时内联内容只放与代际无关的治理**（开口）：`codepuppy-config-injection.ts:498` 的「停用包 agent 内联 `{disabled:true}`」删除——启停意图只由 main 写的显式层表达（`projections.ts:25` 已跳过停用项）。包 MCP 名的中和同时写进热层：`packageEngineDocument`（`projections.ts:43`）对托管包 MCP 只输出 `NEUTRALIZED_MCP_SERVER`（`mcp-default-deny.ts:24`）形态，因此 fork 之后才安装的包 MCP 也不会被显式层监视先行启动，托管收敛始终是唯一启动方；fork 时内联中和（`:493-496`）保留。若实现会话发现别的消费者依赖内联停用（例如与用户自定义 agent 同名），返回 `SEAM-CHANGE-NEEDED`，不得改回 fork 时冻结。
- `ext-ipc.ts:264`、`:268` 的 `startupDefinitions` / `customMcpDefinitions` 不再驱动重启；保留与否由实现会话按差集计算的需要决定。

### 4.6 凭据拉取失败与重启去重（`#1919`；修订 DESIGN-stored-credentials-fence §4.2 的恢复路径）

```ts
// main/sidecar-credentials.ts —— answerCredentialsMessage 的 deps 变更
deps: {
  table: () => CodePuppyCredentials
  post: (message: CredentialsMessage) => void
  /** 取代 respawn:推送当前整表(T2a,有回执)并请求一次 origin "credential-recovery" 的非强制重载 */
  recover: (reason: "pull-timeout" | "table-unreadable") => void
  log: (line: string) => void
}
// main/codepuppy-sidecar-messages.ts —— ReloadRequestMessage(:149-155)与 buildReloadRequest(:478-491)增 origin: ReloadOrigin
// packages/ext/src/reload-scheduler.ts —— 开口
ready(directory: string, token: unknown): void   // plugin.ts:723-724 与 hubBridge.locationReady 同处调用
// main/sidecar-lifecycle.ts —— 重启请求带观察到的代
export type SidecarRespawnRequest = { trigger: SidecarRespawnTrigger; observedGeneration: number }
```

- **拉取超时**：`credentials.unavailable`（`sidecar-credentials.ts:73-82`）⇒ `recover("pull-timeout")`：main 读表、经 T2a 推送并等回执（`credentialsPublished`），随后请求 `credential-recovery` 非强制重载。那次装载照旧不用任何表（AC-05「不使用旧表」不变）；**不重启引擎**。
- **读表失败**：照旧回 `error`；main 按有界退避重试读表与推送（1 s 起倍增，封顶既有 `CREDENTIALS_PULL_TIMEOUT_MS`），直到成功或该代结束；其间 `credentialStoreWritten`（`sidecar-credentials.ts:188-195`）到来则立即重试一次。成功后同样请求 `credential-recovery`。
- **冷启动首个 Location**：`Config.load()` 早于 `reloads.register`（ext `plugin.ts:138`），此时 `instances.size === 0`（`reload-scheduler.ts:171-177`）会把请求当「下次装载读新状态」直接报 `reloaded`——但正在装载的那个 Location 已经用空表装完。规则：`origin === "credential-recovery"` 且没有已就绪（`ready`）的 Location 时，调度器记一个待办而不报完成；第一个 `ready(directory)` 到来时执行一次非强制重载。其他 origin 的「无实例即完成」语义不变。
- **活动查询未知**：`busy()` 返回 `unknown`（`reload-scheduler.ts:187-191`）时不再停在 `waiting` 无人唤醒，改为复用既有 `retryLater()`（`:113`）有界重试，连续 `MAX_FAILURES`（`:87`）次仍未知 ⇒ 报 `failed` 并给具名原因。会话忙碌 ⇒ `waiting` 且不重载的不变量不变。
- 重启队列丢弃 `observedGeneration` 早于「最近一次已开始 fork」的请求（那次 fork 已重读全部环境与凭据）；同代重复请求合并。仍会重启引擎的触发只剩：宿主代码（§4.4）、身份在场性变化（`index.ts:797-803`）、`provider-change`、`byok-change`、崩溃自愈。
- 来自非当前代子进程的 `credentials.*` 消息忽略并记一行（不含值）。

### 4.7 发送幂等、对账与排队（`#1918`、`#1932`）

```ts
// services/engine-client.ts —— promptAsync 契约(开口:透传 delivery)
promptAsync(sessionID: string, body: {
  messageID: SessionMessageID          // 必填;由调用方按「提交快照」铸造
  delivery: "queue" | "steer"          // 必填;普通发送恒为 "queue"
  agent?: string
  model?: { providerID: string; modelID: string }
  variant?: string
  parts: PromptPartInput[]
}): Promise<{ admitted: true } | { admitted: false; failure: SendFailure }>

export type SendFailure =
  | { kind: "definite"; error: "conflict" | "invalid-request" | "session-not-found" | "selection-failed" }
  | { kind: "ambiguous"; cause: "transport" | "timeout" | "server-error" }

// renderer 的提交快照(composer 与首页 startChat 共用)
export type PromptSubmission = {
  messageID: SessionMessageID          // SessionMessage.ID.create()(@opencode/schema/session-message,session-message.ts:25)
  sessionID?: string                   // 首页:建好会话后回填
  directory: string
  snapshot: { text: string; parts: PromptPartInput[]; agent?: string; model?: { providerID: string; modelID: string }; variant?: string }
}
```

- **首页入口（开口）**：`projects.startChat`（`use-projects.ts:87-101` 声明、`:433-498` 实现）接收 `PromptSubmission.messageID` 并以 `{ sessionID } | SendFailure` 结果取代今天的 `undefined`；技能入口与命令入口（`engine-client.ts:271`、`:275`）同样显式带 `delivery: "queue"`。
- **铸造与复用**：用户按下发送时，对当前草稿内容生成一次 `PromptSubmission`。内容（`snapshot` 任一字段）未变时再次发送复用同一 `messageID`；内容一改即作废并在下次发送时重铸。首页沿用 `homePendingSession` 复用已建会话（`codepuppy-composer.tsx:1925-1926`）。
- **错误分类**：`selectAgent` / `selectModel` 失败、或 `session.prompt` 返回带类型的引擎错误 ⇒ `definite`。传输断开、请求超时、无类型 5xx ⇒ `ambiguous`。
- **对账（只读，不自动重发）**：`ambiguous` 时依次检查 ① `session.inbox.list({ sessionID })` 含该 id；② `message.list({ sessionID, order: "desc" })` 的最新一页含该 id；③ 对账期间事件流上出现 `session.inbox.enqueued` / `session.inbox.delivered` 且 id 相同。任一命中 ⇒ `admitted: true`。均未命中 ⇒ 按失败呈现，草稿保留、`messageID` 保留，用户再按发送即同 id 幂等重发。
- **草稿清除不变量**：草稿（文本、提及、附件）只在 `admitted: true` 之后清除；`definite` 与未确认的 `ambiguous` 一律保留原文。首页在 `admitted: true` 后照旧 `onSubmitted` 跳转到会话页。
- **排队**：composer 与首页的普通发送一律 `delivery: "queue"`，不读客户端忙闲（空闲时引擎在空闲边界立即取走，`inbox.ts:53-57`、`:582-585`）。`"steer"` 只来自 `inbox-queue.ts:84` 的「立即插入」。斜杠命令与技能入口（`engine-client.ts:265-277`）同样带 `delivery: "queue"`。

### 4.8 回合阶段投影与空回合判定（`#1946`、`#1318`）

阶段是既有合成事件 `session.status` 的 busy 变体的一个字段（不另开第二条状态通道，K2）：

```ts
// services/engine-events.ts 合成的 session.status
type SessionStatus =
  | { type: "idle" }
  | { type: "busy"; phase?: TurnPhase }   // bootstrap(engine-sync.tsx:221)由 session.active() 得知忙碌时尚无阶段事实,留空直到下一个事件
  | ({ type: "retry"; attempt: number; next: number } & ReturnType<typeof errorData>) // 既有形状(engine-events.ts:257-258),即 provider_retrying
export type TurnPhase =
  | { kind: "admitted"; since: number }            // 空闲会话收到 session.inbox.enqueued,到 session.execution.started 之前
                                                   // (忙碌会话的排队条目由收件箱停靠区呈现,不改变会话阶段)
  | { kind: "awaiting-first-token"; since: number } // session.execution.started / session.step.started,本步尚无 text/reasoning 起始
  | { kind: "streaming"; since: number }            // session.text.started|delta、session.reasoning.started|delta
  | { kind: "running-tool"; since: number; toolCallID: string } // session.tool.input.started|called → tool.success|failed
```

- `since` 取进入该阶段的事件时间；UI 用 `now - since` 显示已等待时长，不设任何上限或超时动作。
- 转移：`retry.scheduled` ⇒ `retry`；回合结束事件（`TURN_END_EVENTS`，`engine-events.ts:34`）⇒ `idle`；其余按上表最近一次事件。阶段文案与呈现位置由 UX 在既有会话停靠区决定，不新增确认或控件。
- **空回合判定**（`isEmptyUnknownTurn` 改名为 `isEmptyTurn`，取代 `timeline-model.ts:971`）：一个回合同时满足 ① 以 `session.execution.succeeded` 结束（非中断、非失败），且其助手消息 `typeof time.completed === "number"`、不是压缩摘要（`!summary`）；② 回合内所有助手消息无 `error`；③ 无任何非空白 `text` part（`reasoning` 不算回复）；④ 无任何 `tool` part ⇒ 呈现既有 `EmptyTurnRow`（`session-timeline-view.tsx:806-830`）与已批文案（`zh.ts:1809-1811`），不改文案、不新增断言。不再要求 `finish === "unknown"` 与 `tokens.output === 0`。

### 4.9 冷启动准入不被连接器握手扣住（`#1963`）

#### 4.9.1 准入合同

- **C-1** 从 `Session.prompt` 进入到 `admission.admit` 之间、以及运行器到 `llm.stream` 之前的任何等待，都不得依赖任一 MCP 服务器的握手结束。
- **C-2** 插件就绪闩（`plugin.ts:266`）只覆盖本地、有界的插件装载与变换工作；它所跨过的 `State.batch` 通知中，MCP 收敛只做登记与释放，握手在后台进行。
- **C-3** 调用某个尚在握手的服务器的工具，仍按既有语义等该服务器启动结束（`mcp/index.ts:426-430`）；调用已连接服务器的工具不等其他服务器。模型调用读工具表沿用 2 秒宽限（`:1355-1365`）。

#### 4.9.2 修法（落在既有接管文件 `packages/core/src/mcp/index.ts`，不新增接管）

- 收敛中「定义已变」与「新出现」的服务器，按首次启动同样的形状处理：`replaceServer` 同步完成释放旧条目、登记新条目（`register`）与停用分支，`entry.connection.start` 以 `fork(... locks.withLock(name), Effect.ensuring(entry.startup.open))` 后台进行，`entry.starting` 记下该 fiber（与 `:1129-1135` 同形）。`reconcile()` 返回不再等握手。移除与 Location 关闭路径照旧先打断 `entry.starting`（`:1148` 的既有顺序）。
- `MCP.connect`（`:1296-1308`）在取 `locks.withLock(name)` 之前先 `Fiber.interrupt(entry.starting)`（与 `:1148` 同序），不与在途的后台启动并行起第二次握手，也不会在 connect 时杀掉一个已连上的启动。托管收敛的 `add` → `connect`（`package-mcp-activation.ts:258-259`）因此在同一把服务器锁下串行收敛到一个连接。

#### 4.9.3 诊断跨度（真机确认用，零秘密）

静态链已在 §2.2 逐跳核实；唯一未定的是「冷启动时 ext 的 `mcp.transform` 是否在 MCP 首次收敛**之后**改了定义」。为在正式 Mac 冷启动一次定案，记录以下四个点（结构化日志，只含名字、阶段与毫秒，不含参数、环境变量或配置值）：

| 点 | 记录方 | 字段 |
| --- | --- | --- |
| `mcp.reconcile` | core（`mcp/index.ts` 收敛内） | `{ server, change: "boot" \| "changed" \| "added" \| "removed", inActivation: boolean, startForked: boolean }` |
| `plugin.activation` | core（`plugin.ts` 激活 hold 的获取与释放） | `{ phase: "held" \| "released", heldMs }` |
| `mcp.transform` | ext（`plugin.ts:470-505`） | `{ servers: string[] /* 本次改了定义的服务器名 */, durationMs, awaitedIpc: ("python-environment" \| "native-sources")[] }` |
| `plugin.awaitActivation` | core（`plugin.ts:266` 的 `awaitActivation`，即 `prompt.ts:40` 与 `runner/llm.ts:78`、`:225` 的等待点） | `{ caller: "prompt" \| "runner" \| "other", waitedMs, sinceActivationStartMs }`，以该 Location 首次激活开始（≈ Location 创建、含 `Config.load` 之后）为零点 |

停止条件：一次冷启动中 `plugin.awaitActivation` 的 `waitedMs` 小于 1 秒、且无 `change: "changed"｜"added"` 落在 `inActivation: true` 的握手上 ⇒ 修法已覆盖；否则按日志定位的那一跳返回本节修订。服务器名是用户配置键，不属于秘密。

### 4.10 遮盖诊断（`#1943`、`#1960`）

```ts
// packages/ext/src/secret-diagnostics.ts —— 遮盖路径唯一的日志形状
export type SecretMaskDiagnostic = {
  event: "secret-mask.failed"
  phase: "scan" | "refresh" | "begin" | "progress" | "result" | "error" | "read" | "capture" | "preview"
  /** 错误类别,闭集;不含消息正文 */
  errorCode:
    | "ENOENT" | "ENOTDIR" | "EACCES" | "EPERM" | "ELOOP" | "EISDIR" | "ENAMETOOLONG"
    | "SQLITE_BUSY" | "SQLITE_LOCKED" | "SQLITE_OTHER"
    | "PARSE" | "UTF8" | "PAYLOAD_SHAPE" | "LOCATION_RELEASED" | "CAPTURE_RELEASED" | "HIDDEN_PRIOR" | "IO_OTHER" | "UNKNOWN"
  /** 来源种类,取自受保护文件的既有分类(packages/schema/src/codepuppy-protected-files.ts),不含路径 */
  sourceKind: "env-file" | "credential-file" | "credential-store-sqlite" | "config" | "shell-capture" | "tool-payload" | "unknown"
  /** 遮盖产生的处置 */
  outcome: "file-unavailable" | "call-hidden" | "capture-withheld"
  tool?: string          // 工具技术名,可选
}
```

- 每个 `catch` 都发一条，写到 ext 既有日志通道。**不得**包含：秘密值、文件内容、文件路径、命令文本、工具入参或输出、错误消息原文。`errorCode` 由错误的 `code` 字段映射，映射不到即 `UNKNOWN`。
- `sourceKind` 的取值以受保护文件分类的现有枚举为准；本表列出的是需要覆盖的类别，名称以该分类为唯一权威，不另写一份（K2）。

### 4.11 读失败分类、按文件隔离与两层输出（`#1943`、`#1960`；ADR-050 澄清）

#### 4.11.1 读失败分类（判据：同用户的其他进程能否拿到这个文件的字节）

| 类别 | errno / 情形 | 处置 | 是否算遮盖失败 |
| --- | --- | --- | --- |
| 任何进程都拿不到 | `ENOENT`、`ENOTDIR`、`EACCES`、`EPERM`、`ELOOP`、`EISDIR`、`ENAMETOOLONG` | 视为不可用、无值（扩大 `secret-files.ts:269-282` 的放行集）；`literalTarget` 逐跳 `readlink`（`:240-254`）用同一放行集 | 否 |
| 可读，但这次读失败（`SQLITE_BUSY` / `SQLITE_LOCKED`、解析失败、其他 IO） | 只读打开 SQLite 凭据库时设 250 ms 忙等超时（`secret-files.ts:296` 的 `DatabaseSync`），吸收毫秒级写锁；仍失败 ⇒ 该文件此前采集的旧值继续参与遮盖（尽力保护），但这次刷新**算遮盖失败**，按 BR-07 整段隐藏 | 是 |

旧值只作附加保护，从不被当成「已采集当前内容」：被锁文件在锁住期间可能已从 S1 换成 S2，把刷新失败当成功就会漏出 S2（BR-03、BR-07）。

#### 4.11.2 两层输出

一次调用的结果分两层：

- **可信执行事实层**（遮盖失败也保留）：

  ```ts
  type TrustedExecutionFacts = {
    status: "completed" | "error"                     // 引擎给的调用结局
    // shell 调用:secret-mask.ts 既有 shellRuntime(...).fields 原样保留(AC-08 退出码可见),形状不在此重定义
    [DISPLAY_KEY]?: ToolDisplaySnapshotV1             // 只取策略按 callID 的快照(display.ts 的 snapshotOf),经 parseToolDisplaySnapshot 重验
    toolCalls?: Array<{                               // 仅 Code Mode execute
      tool: string                                    // 必须匹配 /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)+$/
      status: "running" | "completed" | "error"
      attachment?: string                             // 见下方「附件」规则
    }>
  }
  ```

- **动态正文层**（`output`、`content`、错误消息、工具入参、其余 metadata）：照旧遮盖；遮盖出错按 BR-07 整段换成 `MASKING_FAILED_TEXT`。

规则：

- **采集时机**：`secret-mask` 在调用 `files.refresh()` **之前**把可信事实（显示快照、内层调用的 `tool` / `status` / `attachment`）记进该调用的 `CallState`；`hiddenMetadata`（`secret-mask.ts:126-131`）只由这些事实构造，`codepuppyDisplay` 取 `snapshotOf(call.id)`，不论首个 progress 是否已发布；`toolCalls` 按上式白名单投影，而不是清空。
- **附件**：`attachment` 只在内层调用入参的 `path` 等于**这次会话里真实暂存过的附件**时出现，值为其相对路径（`attachments/<uuid>/<名>`）。来源 = ext 内按会话登记的暂存附件集 `SessionStagedAttachments`：`createAttachmentReaderHooks`（`packages/ext/src/attachment-reader-hooks.ts:86`）在 `session.hook.context` 里用 `stagedAttachmentOfText`（`:43`）认出暂存附件时登记 `(MaskCall.sessionID, path)`（`secret-mask.ts:28` 的 `MaskCall` 带 `sessionID`）。只符合路径文法、却不在登记集里的路径一律不保留——文法本身不构成豁免。
- **未遮盖的正常路径**：照旧保留经遮盖投影的原始 `input`，另加 `attachment`；渲染端判定改为 `call.attachment === meta.path || isTargetPath(call.input?.path, target)`（`timeline-attachments.ts:90-104`、`:115-130`），正常回合与 `local-artifacts.ts` 的读法都不变。

#### 4.11.3 排空

- 既有排空即契约：`closing` 后只收已开始的调用，`calls.size === 0` 才 `files.dispose()`（`secret-mask.ts:44-52`）；SPEC5-03 的「释放期间 capture start 一律扣留」不变。
- 虚假的「Location released」只来自在跑工具时发生的 Location 释放；§4.4 之后，除用户「立即重载」与退出应用外，不再在会话忙碌时释放 Location 或重启引擎。

### 4.12 失败写入接地（`#1961`）

- **给模型的接地句**：在 `tool-failure` sink（`context-injection.ts:614-615`）登记一条新文本 `NOTHING_PRODUCED_NOTE`，经 `display.ts` 现有的结果改写点（`attachWriteDenied` 同位，`:146-160`）追加到下列失败结局：`write`、`edit`、`patch`、第一方文档工具的 `error`；`shell` 的 `error`（含超时）**以及** `status === "completed"` 但退出码非 0；`subagent` 的拒绝或错误。语义：这次调用没有完成，它本要创建或修改的文件不能视为存在；不要把它当成结果写出名字或链接，要告诉用户没有生成。已有的 EPERM 专用句（`WRITE_REFUSED_NOTE`）优先，二者不叠加。文本受 REQ-157 注入登记簿与快照（`packages/ext/src/context-injection-inventory.snapshot.txt`）约束。
- **遮盖回落时保留**：这两句是策略注入的静态文本、零动态内容。遮盖失败的结果与错误路径（`secret-mask.ts:321-332`、`:355-365`）在 BR-07 占位句 `MASKING_FAILED_TEXT` 之后原样附上它们，占位句措辞不变；任何动态内容仍整段隐藏。
- **界面交付面**：「本次产出」仍只认「已完成回执 ∧ stat 为 present」（`local-artifacts.ts:58-80`、`artifacts-core.ts:144-163`），不新增界面；§4.11.2 恢复来源快照后，成功写入不再被 `metadataOnly` 漏掉。

### 4.13 接缝图

「开口」= 本设计决定新增或改变的可调用面；其余为消费方可合法调用的既有符号。

| 依赖的能力 | 消费方 | 现有符号（file:line） / 开口 |
| --- | --- | --- |
| 事件流活动（含心跳） | renderer services → stores | `packages/client/src/shared-events.ts:14-18` `onActivity`；`packages/server/src/handlers/event.ts:13-25`；**开口**：`streamEngineEvents` 透传 `onActivity`（`renderer/services/engine-events.ts:268-275`） |
| 探活 | stores | `renderer/services/engine-client.ts:395` `health`；`renderer/stores/engine-server.tsx:52-61` |
| 同步连接与重连循环 | stores | `renderer/stores/engine-sync.tsx:171`、`:316-332`、`:340-350` |
| 连接状态投影 | shell | **开口**：`EngineServer.connection(key)`（§4.1） |
| 同步传输重订与活动回报 | stores | `renderer/stores/engine-sync.tsx:340-350`（`start` 循环）；`renderer/runtime-recovery.ts:100` `notifySseReconnected`；**开口**：`createEngineSync({ onActivity })`、`EngineSync.reconnect(reason)`（§4.1） |
| 唯一事件订阅 | features / sidebar / extensions | `renderer/stores/engine-sync.tsx:364-367` `on` |
| 唯一客户端 | 同上 | `renderer/stores/engine-server.tsx:86` `client`；**开口**：`ServerInfo.client`（`sidebar/use-projects.ts:33-39`） |
| 重载位置持久范围 | stores | `renderer/reload-place-store.ts:33-58` |
| 窗口级选择 | features / shell | **开口**：`stores/window-workspace.ts`（§4.2） |
| 重载请求与报告 | main | `main/reload-coordinator.ts:106-125`、`:127-177`、`:204-212`；**开口**：`origin`、`restartEngine`（§4.4） |
| 重载执行与忙碌等待 | ext | `packages/ext/src/reload-scheduler.ts:87`、`:113`、`:161-224`、`:245-257`；登记 `packages/ext/src/plugin.ts:138`；**开口**：`ready(directory, token)`、请求消息 `origin`（`main/codepuppy-sidecar-messages.ts:149-155`、`:478-491`） |
| 项目包 agent / command 热加载 | ext | `packages/ext/src/plugin-package-invocation.ts:637`；`packages/plugin/src/promise/agent.ts:16`、`command.ts:25` |
| Location 重建 | ext → engine | `packages/protocol/src/groups/location.ts:51-58`；`packages/core/src/location-service-map.ts:20-36` |
| 包 MCP 运行时收敛 | main | `main/package-mcp-activation.ts:90-103`；`main/ext-ipc.ts:234-258` |
| 显式层写入 | main | `main/reload-coordinator.ts:23` 引入的 `syncExplicitConfig`；`main/engine-explicit-config.ts:35` `EXPLICIT_CONFIG_FILE` |
| 显式层热加载 | engine | `packages/core/src/config/discovery.ts:148`、`config/watch.ts:20`、`config.ts:371-394`、`config/plugin/mcp.ts:24-31`、`config/plugin/entry-observer.ts:20` |
| 内联配置去运行时意图、热层中和 | main | **开口**：删除 `main/codepuppy-config-injection.ts:498`；`main/packages-store/projections.ts:43` 输出 `NEUTRALIZED_MCP_SERVER`（`main/mcp-default-deny.ts:24`） |
| 出网放行集热替换 | main | `main/network-egress-derived.ts:158` `setConfiguredEgressDestinations`；**开口**：导出 `main/server.ts:361` `refreshConfiguredEgressDestinations` |
| 围栏修订（不用于连接器） | main ↔ sidecar | `shared/execution-wire.ts:18-26`、`:68-80`；`main/server.ts:1048-1115` |
| 凭据推送回执 | main ↔ sidecar | `main/sidecar-credentials.ts:188-200` |
| 凭据恢复 | main | **开口**：`answerCredentialsMessage` 的 `recover`（§4.6） |
| 重启队列按代去重 | main | `main/sidecar-lifecycle.ts:104-126`、`:132-147`；**开口**：`SidecarRespawnRequest.observedGeneration` |
| 幂等准入 | renderer → engine | `packages/protocol/src/groups/session.ts:337-356`；`packages/core/src/session/session.ts:155-194`；`session/inbox.ts:177-188` |
| 消息 id 铸造 | renderer | `packages/schema/src/session-message.ts:21-25` `SessionMessage.ID.create`（渲染端已合法引用 `@opencode/schema`，例 `codepuppy-ui/net-failure-copy.ts:6`） |
| 发送 | renderer | `renderer/services/engine-client.ts:255-263`、`:271`、`:275`；`sidebar/use-projects.ts:87-101`、`:433-498`；**开口**：必填 `messageID`、`delivery`，返回 `admitted` / `SendFailure` |
| 对账读 | renderer | `renderer/features/session-dock/inbox-queue.ts:25-29`（`session.inbox.list`）；`renderer/services/engine-client.ts:49`（`message.list`） |
| 立即插入 | renderer | `renderer/features/session-dock/inbox-queue.ts:84` |
| 阶段事件 | renderer services | `renderer/services/engine-events.ts:23-35`、`:205-262` |
| 空回合呈现 | renderer | `codepuppy-ui/session-timeline/session-timeline-view.tsx:806-830`；`i18n/zh.ts:1809-1811` |
| 就绪闩 | engine | `packages/core/src/plugin.ts:115-160`、`:266`；`session/prompt.ts:40`；`session/runner/llm.ts:78`、`:225` |
| MCP 收敛后台启动、connect 先打断 | engine | `packages/core/src/mcp/index.ts:979-996`、`:1104-1153`、`:1205`、`:1296-1308`（既有接管文件，ADR-041 等） |
| 诊断记录点 | engine / ext | `mcp/index.ts`、`plugin.ts`（既有接管）；`packages/ext/src/plugin.ts:470-505`；`packages/ext/src/policy/index.ts:406` |
| 暂存附件按会话登记 | ext | `packages/ext/src/attachment-reader-hooks.ts:43`、`:86`；`packages/ext/src/secret-mask.ts:28`（`MaskCall.sessionID`）；**开口**：`SessionStagedAttachments` |
| SQLite 忙等、readlink 放行集 | ext | `packages/ext/src/secret-files.ts:296`（`DatabaseSync`）、`:240-254` |
| 遮盖路径 | ext | `packages/ext/src/secret-mask.ts:44-52`、`:110-131`、`:192-197`、`:289-386`；`secret-files.ts:101-168`、`:213-224`、`:269-282`；**开口**：`secret-diagnostics.ts`（§4.10） |
| 来源快照 | ext | `packages/ext/src/policy/display.ts:19-29`、`:52-57`、`:79`、`:87` |
| Code Mode 内层回执 | engine → ext | `packages/core/src/codemode/tool.ts:30-34`、`:169-176` |
| 附件路径文法 | ext / renderer | `packages/ui-mac/src/shared/attachment-path.ts:55`、`:77-80` |
| 附件已读判定 | renderer | `codepuppy-ui/session-timeline/timeline-attachments.ts:83-130`；**开口**：读 `toolCalls[].attachment` |
| 失败接地句 | ext | `packages/ext/src/context-injection.ts:614-615`、`:639-647`；`policy/display.ts:146-160`；**开口**：`NOTHING_PRODUCED_NOTE` |
| 交付面 | renderer | `session-rail/artifacts/local-artifacts.ts:58-80`；`artifacts-core.ts:144-163` |

## 5. 数据与失败

- **准入幂等窗口**：同一 `messageID` 的第一次准入生效，之后同 id 请求返回已有记录（`inbox.ts:177-188`）。请求到达引擎后客户端断开不影响准入（`session.ts:156` 不可中断）。唯一可达的「丢消息」窗口是请求从未到达引擎：对账查不到 ⇒ 草稿与 id 都在，用户重按即补发。
- **对账竞态**：对账读与引擎写可能交错；事件流命中、inbox 命中、消息列表命中三者任一即确认，均未命中按失败呈现但保留 id——即使引擎稍后才落库，用户重发仍是同 id，不重复。
- **重载代际**：差集为空不发请求；同作用域的新代覆盖旧代（`reload-coordinator.ts:173-174` 原样）。`restartEngine` 代在 ext 报 `reloaded` 前不触发重启；ext 报 `waiting`（会话忙）时保持待定，不超时、不升级为强制。
- **凭据恢复**：推表回执与恢复重载按顺序执行；回执未到前不发重载。没有已就绪 Location 时恢复挂起到第一个 `ready`；恢复重载失败或活动查询持续未知沿用调度器既有失败计数与具名失败（`MAX_FAILURES`）。
- **出网放行热替换**：替换在托管 MCP 收敛之前完成；替换失败清空动态半场（`server.ts:391-394`），连接器连接被代理拒绝并以既有出网失败呈现，不静默、不保留旧集合。
- **旧值与刷新失败**：旧值只存在本 Location 内存，随 `files.dispose()` 清除、从不落盘；它只做附加遮盖，刷新失败照旧算遮盖失败（§4.11.1）。
- **MCP 后台启动**：收敛返回后，`awaitStartup` 与 `connected` 仍以 `entry.startup` 闩为准；被替换期间旧条目已释放，调用到该服务器的工具等新闩。Location 关闭时打断后台启动，客户端收尾关闭传输（`mcp/index.ts:1144-1147` 既有注释描述的路径）。
- **托管收敛的 add → connect**：由 §4.9.2 冻结的 `MCP.connect` 先打断在途启动再取锁，二者在同一服务器锁下收敛到一个连接。
- 不涉及数据库结构、持久格式或迁移。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| 连接状态机、窗口级选择 | `packages/ui-mac/` renderer `stores/`（ADR-056 server / window 级） | `services/` | `stores/engine-server.tsx`、`stores/engine-sync.tsx`、`reload-place-store.ts` |
| 非破坏连接门、提示条 | renderer `shell/` | `stores/`、`design-system/` | `shell/root.tsx`；ADR-057 Tier 3 提示条 |
| 活动透传、阶段投影 | renderer `services/` | `@opencode/client` | `services/engine-events.ts` |
| 单客户端收口 | renderer `sidebar/`、`extensions/`、`codepuppy-ui/`（过渡目录） | `stores/` | `ServerInfo`、`sync.on` |
| 发送幂等与排队 | renderer `services/engine-client.ts`、`codepuppy-ui/codepuppy-composer.tsx`、`sidebar/use-projects.ts` | `@opencode/schema` | `Session.prompt` 幂等、`inbox-queue.ts` |
| 空回合判定 | renderer `codepuppy-ui/session-timeline/` | — | `EmptyTurnRow` 与已批文案 |
| 重载 origin / 差集 / 宿主代码重启 | `packages/ui-mac/` main | ext 消息协议（`codepuppy-sidecar-messages.ts`） | `reload-coordinator.ts`、`reload-scheduler.ts` |
| 出网热替换、内联去运行时意图、凭据恢复、重启去重 | main | — | `server.ts`、`network-egress-derived.ts`、`codepuppy-config-injection.ts`、`sidecar-credentials.ts`、`sidecar-lifecycle.ts` |
| 遮盖诊断、两层输出、读失败分类 | `packages/ext/` | `packages/schema`（受保护文件分类、显示快照） | `secret-mask.ts`、`secret-files.ts`、`policy/display.ts` |
| 失败接地句 | `packages/ext/` | — | `context-injection.ts` 登记簿、`policy/display.ts` |
| MCP 收敛后台启动、诊断点 | `packages/core/`（既有 L3 接管文件 `mcp/index.ts`、`plugin.ts`） | — | `mcp/index.ts` 首次启动形状 |

- **新目录/新模块**：`renderer/stores/window-workspace.ts`（window 级状态，现有 store 都是 server/workspace/session 级）；`packages/ext/src/secret-diagnostics.ts`（遮盖路径的唯一日志形状，避免七处 `catch` 各写一份）。`docs/architecture/modules.md` 的 `packages/ext/` 行由实现提交补上 `secret-diagnostics.ts` 链接。
- **收敛**：三个 hook 的后备事件流与自建客户端随 §4.3 删除；`isEmptyUnknownTurn` 被 `isEmptyTurn` 取代；`ext-ipc.ts:284` 与 `:319` 的错误 `force` 删除。不承诺其他清理。
- **架构约束**：K2 —— 更好（客户端、事件流、阶段状态、遮盖日志形状各收为一份）。ADR-056 决定 2、4 —— 更好（兑现每服务器单客户端、window 级状态独立）。北极星 / ADR-029 —— 不变：core 只改既有接管文件 `mcp/index.ts` 与 `plugin.ts`（已在 `UPSTREAM_EXCLUDES`），不新增接管；`session.ts`、`prompt.ts`、`state.ts` 不改。ADR-037 —— 不涉及代次切换（同代 V2 接口补传既有字段）。ADR-048 —— 不交回任何权威；权威登记册中「MCP 独立启动」项（`mcp-independent-startup`）的握法从「依赖上游异步首启」扩为「收敛也后台启动」，实现提交同步登记册与反向判据。已知偏离表中 `use-extensions.ts:463-484` 的状态子串匹配不受影响。
- **工程标准**：新契约以领域概念命名（`EngineConnectionState`、`PromptSubmission`、`TurnPhase`、`TrustedExecutionFacts`、`ReloadOrigin`），票面情形是类型参数；未引入 agent 自定上限——阈值 2 与节拍均沿用既有常量（§10 R2）。
- **被否决的替代**：调大 3 秒探活超时（换一个慢操作照样卸载）；新增按 Location 重建端点（需接管 `protocol` 与 `server` 上游文件，且 Location 内热加载已覆盖声明式变更）；客户端按忙闲选 delivery（读到的忙闲有竞态，且空闲时 queue 已等价）；传输异常后自动重发（隐藏动作，违背「失败保留原文、由用户决定」）；整个 Location 遮盖失败时保留动态正文（违反 BR-07）。
- **安全面**（A3）：威胁边界 = ext 进程内的遮盖投影到助手、工具卡与会话记录。不变量：
  - **S1** 遮盖失败时，`TrustedExecutionFacts` 之外的一切字段都被替换；该类型的每个字段来自闭集枚举、引擎退出状态、策略按调用快照（经 schema 重验），或暂存附件路径文法——都不是工具输出、工具入参或文件内容的拷贝。
  - **S2** 工具自带的同名 `codepuppyDisplay` 永远不被采信；快照只来自策略按 callID 的存储。
  - **S3** `toolCalls[].tool` 不满足限定名文法即丢弃整条；`attachment` 只在入参路径等于本会话登记过的真实暂存附件时出现（文法不构成豁免），其文件名早已以明文存在于该会话的用户消息元数据（`attachment-path.ts:5`），不新增披露。
  - **S4** 诊断日志不含值、内容、路径、命令、入参、输出、错误原文（§4.10）。
  - **S5** 旧值只用于附加遮盖，不进入任何输出、日志或磁盘；它永不把一次失败的刷新变成「遮盖成功」。
  - **S6** 遮盖失败时随占位句保留的只有策略注入的静态接地句（§4.12），零动态内容。
  - 残留风险：可读但一时读不到的文件会让该 Location 的调用按 BR-07 隐藏，250 ms 忙等只吸收瞬时写锁；按文件隔离须经 BR-07 修订（§10 R24）。

## 8. 拆分决定

不适用。三簇全部落在 `alpha-code` 一个仓、同一负责方；`alpha-work#303` 只作总跟踪，不产出契约。

## 9. 回滚

不适用：无数据迁移、无不可逆数据变更。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| **R1** 连接门在首次 ready 后永不卸载子树；断连只显示非阻断提示条，复用现有文案与三个动作；冷启动面不变 | `root.tsx:85-120` 是 `#1918` 清空输入、`#1920` 选择丢失的共同放大器；提示条不新增步骤（CLAUDE.md 原则 1）；`1d8f1db551` |
| **R2** 活性 = 探活 + 事件流活动；只有「两次探活之间无任何流活动」的失败才计数，首次 ready 前不足 2 次失败保持「正在启动」，之后 2 次进入 reconnecting；半开事件流按心跳派生的 33 s 停顿窗口独立重订 | 心跳 15 s（`event.ts:23`）、轮询 10 s（`engine-server.tsx:11`）；R1 F3：HTTP 探活成功不代表事件流活着，且首个探活常在引擎监听前失败 |
| **R3（订正审计）** 生产渲染端已是每服务器一条事件流；剩余重复是 HTTP 客户端与后备流 | `index.tsx:258-262`、`use-projects.ts:584-621`、`use-extensions.ts:930-957`、`background-problem-watcher.tsx:127-179` |
| **R4** `ServerInfo` 增 `client`；三个 hook 不再自建客户端、后备流删除；CI 静态门只减不增 | ADR-056 决定 2；ADR-057 的棘轮门是既有机制 |
| **R5** 首页显式选择与会话最后目录进 window 级 store，持久范围同重载位置 | `CodePuppyHome.tsx:51`；`index.tsx:274-286`；`reload-place-store.ts:33-58`；ADR-025 默认目录口径不变 |
| **R6** `force` 唯一来源是用户「立即重载」；`ext-ipc.ts:284`、`:319` 的强制删除；IPC 对其他 origin 带 force 一律拒绝 | `ext-ipc.ts:284` 与 `use-extensions.ts:912-914`；`reload-scheduler.ts:178-200` 强制会打断忙会话 |
| **R7** 重载 `items` 只发差集；无差集不发请求 | `ext-ipc.ts:292-293` 与 `reload-coordinator.ts:204-212` 合起来造成「其他插件一起转圈」 |
| **R8** 声明式变更按 §4.4 表收敛，不重启引擎；宿主代码重启也走代际与空闲等待 | owner 裁决 ①；`package-mcp-activation.ts:90-103`、`config.ts:371-394`、`config/plugin/mcp.ts:24-31` 证明 Location 内热收敛现成；`ext-ipc.ts:289` 今直接重启会打断在跑工具 |
| **R9** 连接器变更不动进程围栏、不发围栏修订；出网放行集在 main 热替换 | `process-fence-plan.ts:304-343` 无 MCP 输入；`network-egress-derived.ts:158` 整份替换、代理逐次判定；ADR-051 修订推送语义保持「只管写入范围」 |
| **R10** fork 时内联内容只放与代际无关的治理；删除内联停用 agent | `codepuppy-config-injection.ts:498` 与 `config.ts:337-342` 的层序是 agent 启停须重启的根因；`projections.ts:25` 已在热层跳过停用项 |
| **R11** 不新增按 Location 重建端点；作用域收窄靠少发、差集、非强制 | `location.ts:51-58`、`location-service-map.ts:20-36` 只有全量重建；新增端点要接管 `protocol` / `server` 上游文件，代价高于收益（ADR-029） |
| **R12** 凭据拉取超时 / 读表失败不再重启引擎：推表（T2a）+ 非强制恢复重载；读表失败有界退避重试；无已就绪 Location 时恢复挂起到第一个 `ready`；活动查询未知有界重试；重启队列按观察代去重 | `sidecar-credentials.ts:119-141`；`reload-scheduler.ts:171-177`、`:187-191`；ext `plugin.ts:138`；SPEC-stored-credentials-fence AC-05；R1 F2 三处恢复缺口 |
| **R13** 本设计修订 DESIGN-stored-credentials-fence §4.2 的恢复路径（重启 → 推表 + 重载）；规格不变；该设计的消费方需在实现提交中同步引用 | 同上；`delivery-design` §4「新证据使设计失效时只回改受影响小节并通知消费方」 |
| **R14** `messageID` 按提交快照铸造（`SessionMessage.ID.create`），内容不变则复用 | `session-message.ts:21-25`；`inbox.ts:177-188` 先到者赢 |
| **R15** 传输类错误只读对账、不自动重发；未确认即按失败呈现但保留草稿与 id | 审计综合「禁止盲目重发」；自动重发是用户看不见的动作；同 id 手动重发由引擎保证不重复 |
| **R16** 普通发送恒为 `queue`（不按忙闲选择）；`steer` 只来自「立即插入」 | `inbox.ts:53-57`、`:582-585`：空闲时 queue 立即被取；客户端忙闲有竞态；`inbox-queue.ts:84` 现成；SPEC-desktop-ux-standardization AC-14 |
| **R17** 阶段作为 `session.status` busy 变体的字段，不另开通道 | K2；`engine-events.ts:256-262` 已在此合成状态 |
| **R18** 空回合判定扩面（结束、无错误、无可见文本、无工具调用），沿用 owner 2026-09-11 批准的行与文案，不加新文案 | `timeline-model.ts:956-978`；`session-timeline-view.tsx:806-830`；`zh.ts:1807-1811` 的「可能」措辞不是断言，满足「不臆断内容审查」；文案为产品所有，改动须回规格 |
| **R19（订正审计）** `#1963` 的阻塞点是准入前的插件就绪闩被 MCP 收敛同步握手扣住，不是 2 秒宽限失效；收敛改后台启动，`MCP.connect` 先打断在途启动再取锁；不新增接管 | §2.2 逐跳证据；`mcp/index.ts:1148`、`:1296-1308`；实测准入时刻 ≈ 握手时长 + 1.5 s；R1 F6 |
| **R20** 真机诊断四点（§4.9.3），只记名字、阶段、毫秒 | 未定分支只有「冷启动的定义改写是否晚于首次收敛」；停止条件已写明 |
| **R21** 遮盖诊断闭集形状单独成模块，`sourceKind` 以受保护文件分类为唯一权威 | 七处 `catch {}`（§2.3）；K2 |
| **R22** 「任何进程都拿不到字节」的 errno 视为不可用、不算遮盖失败 | 这些文件的内容不可能出现在同用户进程的输出里；`EACCES` / `EPERM` 已按此处理（`secret-files.ts:269-282`） |
| **R23（R1 撤回原裁决）** 可读文件一时读不到时，旧值只作附加保护，这次刷新仍算遮盖失败、按 BR-07 隐藏；SQLite 凭据库只读打开设 250 ms 忙等吸收瞬时写锁 | R1 F1（两家一致）：把刷新失败当成功会在 S1→S2 期间漏出 S2，违反 BR-03、BR-07；250 ms 为编排器裁定值，只缩短误隐藏、不放宽规则 |
| **R24** 从未采集成功且他人可读的文件：本设计**不**放宽，维持 BR-07 整段隐藏；「只隐藏触及该路径的调用」需要 SPEC-secrets-usable-not-visible BR-07 修订，走规格变更、由 owner 决定 | BR-07 原文：「遮盖这一步本身出错时，这一次的输出整段不交给助手」（`secrets-usable-not-visible/spec.md:62`）；按文件隔离会让间接读取（复制、管道、进程打印）漏出该文件秘密，是对安全承诺的收窄；先用 R21 的诊断看这一类在真机上占多少 |
| **R25** 遮盖失败仍保留可信执行事实层（§4.11.2）；事实在刷新前采集；来源快照只取策略存储；附件路径只在等于本会话登记的真实暂存附件时保留，正常路径保留原始入参并加 `attachment` | BR-07 隐藏的是「输出」；AC-08；R1 F7：仅凭路径文法豁免可被构造路径外带数据 |
| **R26** 排空沿用既有机制，SPEC5-03 不变；虚假释放由 R6、R8 消除 | `secret-mask.ts:44-52`、`:215-218` |
| **R27** 失败写入接地复用 `tool-failure` sink 新增一句，覆盖 shell 非零退出；遮盖回落时静态接地句随占位句保留；交付面不新增界面 | `context-injection.ts:614-615`；`display.ts:146-160`；`secret-mask.ts:321-332`、`:355-365`；R1 F8 |
| **R28** ADR-051 的 owner 修订（声明式变更 Location 级收敛）由编排器在 ADR-051 追加修订段，引用本设计 §4.4、§4.5；本次提交不改 ADR 文件 | ADR 属受保护规则资产；docs 契约不要求同提交更新 |
| **R29** 项目包 agent / command 经运行时快照监视直接热加载；托管包 MCP 中和写进热层，运行时安装的包也只由托管收敛启动 | R1 F5：项目包不写全局显式文件；fork 后安装的包不在内联中和清单里 |
| **R30** 出网放行热替换失败沿用清空语义，绝不保留旧集合 | R1 F4；`server.ts:391-394` |
| **R31** 首页 `startChat` 开口带 `messageID` 与结果分类；技能 / 命令入口带 `delivery`；忙碌阶段可空；空回合须已完成且非摘要；`#1963` 第四个诊断点锚在 core `awaitActivation`；`probeEngine` 复用共享客户端；`literalTarget` 放行集与 R22 同步 | R1 F9（Gemini，含两条 ARCH-NOTE） |

R1 由编排器派两家非作者模型族并行对抗审查，合并处置后一次吸收；结论登记在下表。

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 / `13d09f9814` / 全文 | Codex `gpt-6-astra`；Google Antigravity `gemini-4-carbon`（编排器合并处置） | F1 Blocker（两家）R23 把锁住刷新当成功会漏 S2 —— 吸收；F2 Blocker（两家）凭据恢复三处缺口：冷启动首 Location、读表失败无人唤醒、活动查询未知永久等待 —— 吸收；F3 Major（两家）半开事件流、冷启动 0 ms 闪屏与 `everReady`、`EngineSync` 接缝未开 —— 吸收；F4 Major（Codex）出网刷新失败须 fail-closed —— 吸收；F5 Major（两家）运行时安装包 MCP 双属主、项目包 agent/command 不热加载 —— 吸收；F6 Major（Gemini）`MCP.connect` 与在途启动并行 —— 吸收；F7 Major（两家）附件路径文法豁免可外带、正常路径与刷新前采集 —— 吸收；F8 Major（两家）shell 非零退出与遮盖回落丢接地句 —— 吸收；F9 Minor + 两条 ARCH-NOTE（Gemini）—— 吸收 | §4.1、§4.3、§4.4、§4.5、§4.6、§4.7、§4.8、§4.9.2、§4.9.3、§4.11、§4.12、§4.13、§5、§6、§10 R2、R12、R19、R23、R25、R27、R29～R31；docs 索引 / 链接 / NUL 闸通过 | 无未吸收项；BR-07 按文件隔离（R24）仍走规格变更由 owner 决定 |

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| BYOK / provider 变更改走 T2 热推表而非重启 | `index.ts:1653-1663` 仍重启；与 `#1919` 无直接关系 | 不在 10 张票范围；凭据热推的覆盖面需单独核 | 真机再见因换键引起的整页重载 |
| 锁住的浏览器 SQLite 用只读快照方式读取 | 可能进一步减少「可读但一时读不到」造成的隐藏 | 需先由 R21 诊断确认 `#1943` / `#1960` 的实际诱因 | 诊断显示主要为 `SQLITE_BUSY` 且首次即锁 |
| 遮盖失败时给模型的占位句附上退出状态 | 有助于模型判断命令已成功（`#1961` 重试那一轮） | BR-07 规定助手看到的句子；是否附加属规格措辞 | 规格修订 BR-07 时一并评估 |
| 助手正文里的本地相对链接点击行为 | 只有 `a.external-link` 被拦截（`renderer/index.tsx:180-183`），其他锚点的默认导航未核实 | 交付面已接地，正文链接不是交付物；未见用户可达缺陷 | 出现正文链接打开了不存在文件的报告 |
| Location 级单独重建端点 | 可进一步缩小「技能内容 / 原生来源」重建范围 | R11：需接管上游 `protocol` / `server` | 非强制全量重建在真机上仍造成可感知打断 |
