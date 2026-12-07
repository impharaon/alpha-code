---
id: PLAN-desktop-sole-authority-and-ux
title: Code Puppy 唯一配置权威与桌面交互收敛 实施计划
summary: 覆盖 #1994 Slice 3（统一三键权限、网络操作租约、排队单下拉）与 Slice 4（外壳有界滚动、无顶栏全幅预览）；其余切片由各自车道追加段落。
kind: plan
status: active
spec: SPEC-desktop-sole-authority-and-ux
design: DESIGN-desktop-sole-authority-and-ux
owners: [owner]
last_reviewed: 2026-12-07
---

# PLAN-desktop-sole-authority-and-ux｜Code Puppy 唯一配置权威与桌面交互收敛 实施计划

本文件按交付切片分段，由各实施车道在 PLAN 阶段写入自己的段落；已有段落作为证据保留。所有设计决定只链接 [design.md](design.md)，不在此复述。

## Slice 3 · 统一三键权限审批、网络操作租约与排队单下拉交互

- 依据：[SPEC v1](spec.md)（approved 2026-12-07）AC-04、AC-05，及 AC-03 的「确认前拒绝保留显示快照」半场、AC-01 的界面文案半场；[design.md](design.md) §4.3.4、§4.5.1、§4.5.2、§4.6、§4.1.4（`i18n/zh.ts:133,238`）@ `559559ab53`；样张 [`#unified-permissions-and-settings`](../../design/2026-12-07-1994-ux-convergence/frames.html#unified-permissions-and-settings)、[`#queue-single-dropdown`](../../design/2026-12-07-1994-ux-convergence/frames.html#queue-single-dropdown)；Issue [`impharaon/alpha-code#1994`](https://github.com/impharaon/alpha-code/issues/1994) 项 13、15、16、17b（显示快照）、18（文案）。
- 核对：3ee1271c3b · Orchestrator/gemini-4-carbon · 通过

### 改动

**Unit 1 · 三键审批、双作用域持久规则、网络操作租约、「工具与网络」合并页**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/tool-policy-wire.ts` | 加 `ApprovalDecision`、`ApprovalScope`（design §4.5.1 原形）、`CapabilityRule {action, resource, effect:"allow"}` 与带 `scope`/`at` 的条目；`inventory` 成功分支追加本目录可见的规则条目（项目 + 用户全局）；`setRecord` / `removeRecord` 输入扩为「既有工具记录（按 `directory` 路由，`extension-detail.tsx:122,338` 嵌入不变）」与「`{ scope, rules }` / `{ scope, rule }` 能力规则」两种形状。不增方法名（preload 透传既有四个方法，preload 不改）。 |
| `packages/ui-mac/src/shared/network-egress-wire.ts` | `EgressDecision` 改为 `ApprovalDecision`（删 `allow-session` / `allow-persist`，不双轨）；回执 `remembered` 改 `persisted`；加 `NetworkOperationRef`、`NetworkLease`；`EgressApproval` 带 `operation`（卡片来源徽标用连接器名）；`EgressSettings` 可用分支加 `leases`；`revoke` 输入改为 `{site} \| {leaseId}`；解析器同步。 |
| `packages/ui-mac/src/main/capability-policy-store.ts`（新） | 唯一属主：`<userData>/state/policy/capability-rules.json` 的读写（按 `account × ApprovalScope` 分区，原子 tmp+rename、`0600`，写入串行；坏文件读为空并记一行诊断，不静默改写）；导出 `policyAccountPartition()`——把 `server.ts:819-825` 的账户分区推导移入此处作为唯一实现。 |
| `packages/ui-mac/src/main/user-data-layout.ts` | 路径权威加 `policyCapabilityRules: "state/policy/capability-rules.json"`（ADR-052：路径只在此登记）。 |
| `packages/ui-mac/src/main/server.ts` | 内联账户分区推导改为调用 `policyAccountPartition()`（两行，行为不变）。 |
| `packages/ui-mac/src/main/tool-policy-ipc.ts` | 既有四个 handler 内分流：工具记录照旧走引擎 RPC；能力规则写/删走 capability store；`inventory` 由引擎清单的 `partition.workspace` 判定本目录是项目还是用户全局，合入对应规则条目。不新增 IPC 通道，`main/index.ts` 不改。 |
| `packages/ui-mac/src/main/network-egress-approval.ts` | 决策改 `ApprovalDecision`；`allow_once` 产生 `NetworkLease`（`connector` / `unattributed-destination` 两种，见 design §4.5.2）；`allow_always` 照旧写站点并在写失败时退为租约 + `persistenceError:"io"`；待批分组键改为 `(operation, host, port)`；`authorized(host, port, operation?)` 判站点 ∪ 同代次目标租约 ∪ 同操作连接器租约；代次变化/关闭即销毁租约；`settings()` 列出存活租约（连接器标记已结束的不列）；`revoke({leaseId})` 先删授权、再通知持有隧道的监听者；`revoke({site})` 同时撤其覆盖的租约。 |
| `packages/ui-mac/src/main/network-egress-grants.ts` | 授权单例接口随之带可选 `operation`，并加「隧道登记到租约 / 租约撤销回调」一组；`isUserGrantedEgressDestination(host, port)` 无操作时只认站点与同代次目标租约（`network-egress-derived.ts` 不改）。同调用链必需：代理与审批服务之间唯一的连接点。 |
| `packages/ui-mac/src/main/connector-egress-attribution.ts` | 加只读 `connectorOperationOf(authorization)`：仅对**存活**标记返回 `LaunchIdentity`；标记仍只做归组，不参与放行。 |
| `packages/ui-mac/src/main/network-egress-proxy.ts` | CONNECT 与普通 HTTP 两条路径：从归因头取操作，交给 `requestGrant` / 租约判定；经租约放行的隧道把两端 socket 登记到该租约，撤销时只断这些 socket。 |
| `packages/ui-mac/src/main/network-egress-ipc.ts` | `decide` 校验新枚举（旧值 `invalid-input`）；`revoke` 解析 `{site}` 或 `{leaseId}`。 |
| `packages/ui-mac/src/renderer/design-system/patterns/approval.tsx` | `ApprovalDockCard` 决策改为 `ApprovalDecision`：`拒绝`(ghost) \| `允许一次`(primary + autofocus) \| `始终允许`(secondary)；`allowAlways:false` 时只两键，绝不渲染置灰第三键；去掉 footerNote 说明位。 |
| `packages/ui-mac/src/renderer/design-system/components.css` | `.ui-approval` 与目标芯片、footer 按 design §4.5.2「卡片几何」一段落地（440px 上限、芯片可断行、三键右对齐单行，仅极窄视口换行）。 |
| `packages/ui-mac/src/renderer/features/session-dock/session-dock.tsx` | 仅随 `ApprovalDockCard` 新枚举调整 `ApprovalCard` 映射（同调用链必需）；排队栏 props 见 Unit 2。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/PermissionDialog.tsx` | 卡体改用 `ApprovalDockCard`（锚定与焦点外壳 `PermissionPanel` 保留）；删「记住范围」「每次确认」「找不到当前项目」三段说明与 `canAlways` 的 `projectID` 条件；`始终允许`：身份轴照旧写工具记录，能力轴按请求上 ext 写入的 `scope` 事实写能力规则，目录写入照旧走 `approveDirectoryWrite("always")`；持久化成功或失败都以 `once` 结束待答，失败时经现有 `Toaster` 告知未保存（design §4.5.1 失败边界）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/permission-watcher.tsx`、`renderer/index.tsx` | 去掉不再参与判定的 `projectID` 透传（作用域由 ext 依请求真实 Location 决定，design §4.5.1）；`index.tsx` 只删该 prop 位（若无需改则不动）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/permission-dialog.css` | 删除随说明段落退役的样式；网络卡/权限卡共用的外壳样式收敛到 `.ui-approval`。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/network-egress-card.tsx`、`network-egress.ts` | 卡体改用 `ApprovalDockCard`：标题 + 风险 + 来源徽标（连接器名）、单行可换行 `host:port`、三键；删 `unknown/viewed/scope` 三段说明；`rememberFailed` 改读 `persisted`。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/settings-tools.tsx` | 嵌入签名 `{open, active, directory, api}` 不变；新增「已允许的文件夹与命令」`DataTable`（类型 / 内容 / 范围 / 加入 / 移除），范围切换用 `SegmentedControl`（全局 / 当前项目，非项目时只有全局）；移除调用 `removeRecord({scope, rule})`。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/settings-network-egress.tsx` | 「联网站点 · 全局」表：站点行徽标「始终允许」，租约行徽标「本次运行」，各带「移除」（`{site}` / `{leaseId}`）；删 `settingsScope`、`passesScope` 两段说明；联网记录列表保留。 |
| `packages/ui-mac/src/renderer/features/settings/{sections.ts, settings-page.tsx, sections-system.tsx}` | 「工具权限」与「联网批准」合为一个分组「工具与网络」，单页依次挂本地工具、已允许的文件夹与命令、联网站点（同调用链必需：分组登记与页面装配只在这三处）。 |
| `packages/ui-mac/src/renderer/i18n/{zh,en}.ts` | 新三键与表头文案；删随说明段落退役的键；`codepuppy.ext.packageSourceOpenCode` 值改为不含上游品牌的来源名（如「npm 插件包」）。 |
| `packages/ui-mac/src/renderer/i18n/*.ts`（含 zh/en 以外各语言） | 删除无消费者的 `desktop.cli.*` 键（全仓除 i18n 外零引用，已核）；`locale-regression.test.ts` 的 `visibleOpencodeAllowlist` 去掉这两项，使既有「无自我品牌」用例对其恢复拦截。 |
| `packages/ext/src/policy/store.ts` | 加只读 `loadCapabilityRules(file, account, scopes)`：按文件 `mtime/size` 缓存解析，坏文件按「无规则」处理（结果仍是询问，不放宽）。 |
| `packages/ext/src/policy/index.ts` | ① `permission.hook("evaluate")`：非 Code Puppy 策略请求、`effect === "ask"`、且 `evaluateDirectoryWrite` 未因围栏要求询问时，按 design §4.5.1 次序（项目 > 用户全局）用能力规则把全覆盖的请求改 `allow`；`deny` 与 Code Puppy 自己的策略询问（every-time / install）不碰；仍询问时把本请求的 `ApprovalScope` 事实写入 `metadata`。② `policyWorkspace`：非 git 位置改为 `user-global` 分区（BR-04「无项目记入用户全局」）。③ 尾部 `execute.before`：`displaySnapshot` 移到 `confirm` / `hubInstallAsk` 之前保存，catch 路径把它写入 `error.metadata.codepuppyDisplay` 后再清理（design §4.3.4）。 |
| `packages/ext/src/policy/resolver.test.ts` | `#1644` AC1/AC3 两条编码旧「非 git 文件夹各自分区」的断言随 ② 改为「非 git 位置共享用户全局分区」；AC2（git 项目隔离）不动。 |
| `docs/architecture/codepuppy-authority-registry.json` | design §4.5.1 指定：`permission-session-grant` 升级为「main 围栏外置双作用域持久授权（引擎 DB 仍零持久授权）」，附 owner 2026-12-07 原话，`tests` 登记新增能力规则用例；`tool-policy-partitions` 的决定文本同步为「git 项目按项目、非 git 位置按用户全局」。 |

**Unit 2 · 排队单下拉、事件转发、退回编辑合并草稿**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/renderer/services/engine-events.ts` | 在现有 `session.inbox.*` 处理处把四类收件箱事件原样经 `emit` 转发给 `sync.on` 订阅者（design §4.6）。 |
| `packages/ui-mac/src/renderer/features/session-dock/inbox-queue.ts` | `InboxApi` 加 `interrupt(sessionID, {resume:true})`；`insertNow` 改 `sendNow`：已是 `steer` 直接 `interrupt`，否则先 `update`，409 时按对账结果继续或刷新（design §4.6 幂等重试）；`takeBack(id, readDraft)` 在 `cancel` **完成后**才读草稿并返回合并文本；`remove`/`clear` 失败不乐观删除；单行在途集合只禁用本行。 |
| `packages/ui-mac/src/renderer/design-system/rich/composer.tsx` | `QueuedInput` 加 `delivery`；`QueuedInputsBar`：删说明标题，1 条无顶栏、≥2 条右上「清空」；每行常显一个 `⋯`（`IconButton`「操作」+ `DropdownMenu`：立即发送 / 退回编辑 / 移除），`steer` 行显示「正在插入」徽标；行在途时只禁本行。 |
| `packages/ui-mac/src/renderer/features/session-dock/session-dock.tsx` | 排队栏 props 改为单一 `onQueuedAction(id, action)` + `queuedPending` 透传。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx` | 同调用链必需：`sync.on` 收到 `session.inbox.*` 调 `queue.apply`；`inboxApiOf` 接 `api.session.interrupt`；`退回编辑` 通过 composer 登记的读/写草稿口取最新草稿并写回合并结果、聚焦（无登记时退回现有 `requestEdit`）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.tsx` | 同调用链必需：`ComposerSessionDockApi` 加与 `registerFocus` 同形的 `registerDraft({ read, write })` 登记口，挂载登记、卸载注销；占位文案用新键「继续输入…」。 |
| `packages/ui-mac/src/renderer/i18n/{zh,en}.ts` | 菜单三项、「正在插入」、「清空」、「继续输入…」。 |

### 顺序

1. **Unit 1a（main + shared，红先）**：在 `network-egress-approval.test.ts`、`network-egress-proxy.test.ts`、`network-egress-ipc.test.ts` 先写租约/分组/撤销断隧道/新枚举用例并看到红，再改 wire、approval、grants、attribution、proxy、ipc；新建 `capability-policy-store.ts` 及其 `capability-policy-store.test.ts`；`tool-policy-ipc.ts` 分流与 `tool-policy-client.test.ts` 相关用例；`user-data-layout.ts`、`server.ts`。跑这五个测试文件 + `ui-mac` typecheck。
2. **Unit 1b（ext）**：`register-policy.test.ts` 先红（能力规则放行 / 次序 / deny 不动 / 策略询问不动 / scope 事实 / 撤销即询问 / 确认被拒仍带 `codepuppyDisplay`），再改 `store.ts`、`index.ts`；`resolver.test.ts` 改 #1644 两条；registry JSON 与 `authority-registry.test.ts`。跑这三个测试文件 + `ext` typecheck。
3. **Unit 1c（renderer）**：`PermissionDialog.test.ts`、`network-egress-card.test.ts`、`settings-tools.test.ts` 先红，再改 design-system 卡片/CSS、PermissionDialog、watcher、网络卡、设置三处与 i18n；`locale-regression.test.ts`、`ratchet-gate.test.ts`、`design-system.test.ts`。提交 Unit 1。
4. **Unit 2**：`inbox-queue.test.ts` 先红（幂等 sendNow 四分支、takeBack 在 cancel 后读草稿、失败不乐观删除），`engine-sync.test.ts` 加收件箱事件经 `sync.on` 到达的用例；再改 engine-events、inbox-queue、composer 排队栏、dock 与 composer 登记口、i18n。跑上述两文件 + `design-system.test.ts` + `ratchet-gate.test.ts` + typecheck。提交 Unit 2。
5. 返回前：`affected-tests --list` 取范围行；对改动导出所 mock/枚举的测试（grep `EgressDecision`、`allow-session`、`QueuedInputsBar`、`insertNow`、`ApprovalDecision`）各跑一次。

### 风险

- **能力规则越权**：持久 allow 只在引擎已判 `ask` 时生效，且跳过 Code Puppy 策略请求（every-time / install 每次询问）与围栏要求的目录写入询问；伪造的规则文件改不了 `deny`。由 register-policy 的「deny 不动 / 策略询问不动」两条反向用例守住。
- **`policyWorkspace` 改分区**：非 git 位置原有的逐文件夹记录不再被读取（不迁移旧记录）；git 项目分区不变。登记册与 #1644 用例同提交更新，避免登记册测试红。
- **`state/policy/` 读权限**：围栏只拒读凭据存放点，`state/` 对 sidecar 可读（已核 `process-fence-profile.ts:497-530`）；若实测被拒，停下返回 `SEAM-CHANGE-NEEDED`，不改路径。
- **租约与隧道生命周期**：撤销只断登记在该租约下的 socket，不碰站点规则放行的连接；代次变化统一销毁。由 proxy 测试的「撤销后同目的地新连接重新询问、站点放行的连接不受影响」守住。
- **设置页实时刷新**：工具策略面没有变更推送通道（不改 preload），审批后设置页在打开/激活时重读；网络面沿用既有 `subscribe`。
- **草稿合并竞态**：只在 `cancel` 成功后读草稿；`cancel` 失败（已送达）不回填，避免重复发送。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-04 联网一次租约不连弹 | `main/network-egress-approval.test.ts`：同代次同目的地并发请求一次 `allow_once` 后全部放行、不出第二张卡；连接器操作租约不放行无归因流量；换代即失效 | fast：受影响 PR 与夜间 | 无租约时第二个请求重新入卡，`listApprovals` 出现第二张 |
| AC-04 撤销立即受控 | `main/network-egress-proxy.test.ts`：`revoke({leaseId})` 断开该租约的活动隧道，随后同目的地 CONNECT 重新询问；站点放行的隧道不断 | integration（本地真 socket）：受影响 PR 与夜间 | 不登记隧道时 socket 存活；不删授权时第二次 CONNECT 直接 200 |
| AC-04 新枚举 | `main/network-egress-ipc.test.ts`：`allow_once/allow_always/deny` 接受，`allow-session` 返回 `invalid-input`；`revoke` 两种输入 | fast | 旧枚举仍被接受 |
| AC-04 持久作用域 | `main/capability-policy-store.test.ts`（新模块）：账户 × 项目/用户分区读写、删除、坏文件读为空；`ext/policy/register-policy.test.ts`：项目规则 > 用户全局 > 询问，`deny` 与策略询问不变，请求 metadata 带 scope，删规则后再次询问 | fast / integration（ext 真引擎宿主） | 无读取逻辑时请求仍 ask；次序反了时用户全局 allow 覆盖项目 |
| AC-04 卡片三键 | `codepuppy-ui/PermissionDialog.test.ts`：无项目能力轴请求出现可点「始终允许」，顺序 拒绝/允许一次/始终允许、主按钮自动聚焦中间；点击后写规则并以 once 回复；持久失败仍 once 并提示；every-time 只两键；卡内无「找不到当前项目」「记住范围」；`network-egress-card.test.ts`：同顺序与决策值，无说明段 | fast（组件运行时） | 保留 `projectID` 条件时按钮置灰；旧顺序时按钮序断言红 |
| AC-04 设置闭环 | `settings-tools.test.ts`：规则表列出两种范围并可移除；`network-egress-card.test.ts` 内 `SettingsNetworkEgress`：租约行「本次运行」可撤 | fast | 不读 `rules`/`leases` 时表为空 |
| AC-04 440px 不溢出 | `design-system.test.ts`：`.ui-approval` 宽度/换行/目标芯片规则；一次性：Electron 440px 窗口截图（长域名、长目录各一张）记录命令与路径 | fast + one-time | 规则回退时断言红；截图可见越界 |
| AC-05 | `inbox-queue.test.ts`：sendNow 四分支（已 steer 跳过 update、409 对账继续、已送达不 interrupt、正常 update→interrupt）；takeBack 在 cancel 之后读草稿（等待期间新输入不丢）；remove 失败保留；`engine-sync.test.ts`：收件箱事件到达 `sync.on` | fast / integration（engine-sync 假服务器） | 先读草稿则等待期间输入丢失；无转发则订阅者收不到 |
| AC-05 单下拉 | 组件运行时用例（随 `session-dock` 既有运行时，若无则新建 `composer.test.ts` 于 `design-system/rich/`）：1 条无标题、≥2 条有「清空」、每行一个 `⋯` 三项、steer 行显示「正在插入」 | fast | 旧条有说明标题与三个 hover 图标 |
| AC-03（拒绝快照半场） | `register-policy.test.ts`：用户在身份轴询问处拒绝后，错误 metadata 带 `codepuppyDisplay`（identity/technicalId/location） | integration（ext 真引擎宿主） | 快照在 confirm 后才存时为 undefined |
| AC-01（文案半场） | `i18n/locale-regression.test.ts` 去掉两项豁免后「locale values contain no self-branding」全绿 | fast | 任一值含 opencode 时该用例列出 |

### 偏离记录

- **可视冒烟延后（orchestrator ruling r1 第 3 条）**：本车道不开 Electron 窗口、不截屏。AC-04（440px 几何）、AC-05、AC-07 用单测、happy-dom 组件用例与 CSS/棘轮断言证明；打包 / 无头可视冒烟在整合分支上跑一次。`risk-tag.browser.scenario.test.ts` 与 `test-visual/{main,pages}.tsx` 已改到新卡的 DOM（`.ui-approval-h .ui-risk`、三键几何），本车道未运行。
- **工具身份记录也走双作用域（ruling r1 第 1 条）**：`toolPolicy.{inventory,setRecord,removeRecord,reset}` 加可选 `scope`；ext RPC 认 `{scope:"user"}` 包装形；git 项目里没有项目记录的工具读用户全局（`resolveToolPolicy` 的 `fallback`）。为此改了表外的 `ext/src/policy/{resolver.ts,rpc.ts,gate.ts}`。重置后要清的分区由 RPC 用 `store.partitionOf(scope)` 报给 main，`store.reset()` 的返回形状不变（`resolver.test.ts` 只动 `#1644` 一段）。
- **确认前拒绝保留显示快照（ruling r1 第 2 条）**：`displays.set` 提到 `confirm` / `hubInstallAsk` 之前，catch 里先 `withDisplay` 再删；改了表外的 `ext/src/policy/display.ts`。
- **命名**：表里的 `connectorOperationOf` 实为 `connectorAttemptOf` + `isConnectorAttemptLive`（只读、只认存活标记）；`network-egress-grants.ts` 的「隧道登记」落成 `userEgressLease` / `onUserEgressLeaseRevoked`（监听登记在模块上，代理可先于 main 配好批准）。
- **能力规则文件坏了**：表里写「读为空」；实现是 store 读回 `undefined`，设置页在表上方明说读不出来（`unreadable`），ext 侧仍按「无规则」处理（结果仍询问，不放宽）。
- **`inventory` 的规则条目是数组**：本分区一组，git 项目再加用户全局一组；设置表的「范围」列因此能混列两种范围。
- **`autofocus` 由宿主选择**：`ApprovalDockCard` 加 `autofocus` 开关，批准面板（PermissionDialog）传它；停靠区与联网卡不抢焦点。
- **every-time 不在 wire 上拦**：`allow_always` 对 every-time 请求不在协议层拒绝；界面对这类请求只画两键（ruling：不画置灰第三键）。
- **删掉的说明**：记住框、每次确认、找不到当前项目、委派说明、联网卡的发起方 / 范围说明句。**保留**：极高风险且外发的一句原因（#1314 已批的安全提示，正文第一行，对话框 `aria-describedby` 指向它）；对话框可读名称仍是「标题 + 风险档位」。联网放行记录保留首次 / 最近时间（新增两列表头键），「撤销」改用「移除」（`codepuppy.network.revoke` 退役）。
- **设置表不露原始动作名**：「已允许的文件夹与命令」里非文件夹 / 命令的规则写审批卡同一套人话动词（`PermissionDialog.tsx` 导出 `actionVerbKey`）。
- **`codepuppy.ext.packageSourceOpenCode`**：值改为「npm 插件包 / npm plugin package」；键名仍含 OpenCode 且被 `renderer/extensions/**`（本车道冻结）引用，所以 `locale-regression.test.ts` 保留键名豁免，并新增一条断言各语言的值不含上游品牌。
- **测试隔离**：非 git 位置改读用户全局分区后，`ext/src/plugin-host.test.ts` 的「I-10 a tool the user enabled in Settings」写下的类级启用会漏进同一数据根里后面的用例（实测使「待批请求的回复」超时）；该用例改为结束时移除这条记录。
- **表外改动的其它文件**：`codepuppy-ui/{PermissionDialog.test.ts,permission-test-runtime.ts,network-egress-card.test.ts,settings-tools.test.ts,risk-tag.browser.scenario.test.ts}`、`main/{network-egress-grants.test.ts,network-egress.engine.cases.ts,tool-policy-client.ts,tool-policy-client.test.ts}`、`test-component/{design-system,session-preview-surfaces}.cases.ts`、`renderer/subprocess-cases.test.ts`（设计系统用例数 25→26）、`ext/src/policy/{inventory,unattended-policy,tool-policy-rpc}.test.ts`、`scripts/frontend-design-ratchet.tsv`（PermissionDialog 不再有原生控件，删 `intrinsic-control` 一行，棘轮只减不增）、`docs/design/current/{conversation-timeline,settings}/components.md`。
- **真引擎场景**：`network-egress.engine.scenario.test.ts` 的用例已改（AC-07/AC-09/AC-14 的决策值与来源标签）；本机运行在场景自身的准备阶段失败（`network-egress.engine.cases.ts:220` `environmentFromMutableRoot(prepared.globalRoot)` 返回空），早于任何用例，涉及的代码本改动未触碰；留待整合分支。
- **Unit 2 · 收件箱事件类型**:转发要求 `EngineEventMap` 认得四类 `session.inbox.*`,所以改了表外的 `shared/engine-types.ts`(只加四个事件类型,`enqueued` 带引擎帧的 `created`);`features/session-dock/index.ts` 多导出 `inboxEventOf`(事件帧 → 排队栏事件)。
- **Unit 2 · 菜单文字不走 i18n**:「立即发送 / 退回编辑 / 移除」「正在插入」「清空」与同一停靠区的审批卡三键一样写在设计系统组件里(设计系统没有 i18n 依赖);i18n 只改占位:`codepuppy.composer.placeholderQueue` 换成新键 `placeholderContinue`(「继续输入… / Keep typing…」,原键只有 zh/en 两份,一并删除)。触发器的读屏名按样张写「排队消息操作」(design 写的是「操作」)。
- **Unit 2 · 图标**:「退回编辑」用样张新增的 `corner-up-left`,按样张 `<symbol>` 原样加进 `design-system/icon-paths.ts`。
- **Unit 2 · 在途行**:只把这一行菜单的三项置为禁用(原因「正在处理」),触发器仍可打开;`createInboxQueue` 同时忽略同一行的重复请求。
- **Unit 2 · 对账照旧**:除收件箱事件直接作用到排队栏外,动作做完与本会话状态 / 消息变化时仍各重读一次收件箱(在途只读一份),行只随引擎事件或重读结果移出。输入框没登记草稿口时「退回编辑」退回原 `requestEdit`(重挂输入框,只带原文)。
- **Unit 2 · 表外测试与登记**:`test-component/{design-system,session-preview-surfaces,session-mounted-slots}.cases.ts`(菜单交互;会话槽位新增「退回编辑与草稿合并」一条,`subprocess-cases.test.ts` 9→10,已实测:dock 不接草稿口时该条转红)、`docs/design/current/session-workspace/components.md`(排队消息一行)。

## Slice 4 · 外壳有界滚动与无顶栏全幅文档预览

- 依据：[SPEC v1](spec.md)（approved 2026-12-07）AC-07；[design.md](design.md) §4.7（含 §4.8 预览/几何行）@ `559559ab53`；样张 [`#shell-scroll-and-clean-preview`](../../design/2026-12-07-1994-ux-convergence/frames.html#shell-scroll-and-clean-preview)；Issue [`impharaon/alpha-code#1994`](https://github.com/impharaon/alpha-code/issues/1994) 项 1–8。
- 核对：3ee1271c3b · Orchestrator/gemini-4-carbon · 通过

### 改动

**Unit 3**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/renderer/design-system/components.css` | `.cs-body` 改纵向滚动；PageScaffold 设置版心模式下 `.page` 给内容滚动、工作台模式保持原列表唯一滚动；`.ui-sheet-b` 加 `min-height:0; overflow-y:auto`；高度链上缺 `min-height:0` 的 flex 中间层补齐（design §4.7 首段）；文件行 32px 紧凑修饰（单层 padding、右侧等宽字节列）。 |
| `packages/ui-mac/src/renderer/design-system/spatial/*`（PageScaffold 所在文件） | 只在需要区分两种滚动模式时加模式修饰类。 |
| `packages/ui-mac/src/renderer/design-system/primitives/tabs.tsx` | `Tabs` 头部加可选 `trailing` 动作位（页签列表右侧，不进 tablist 焦点序）。 |
| `packages/ui-mac/src/renderer/design-system/rich/frames.tsx` | `DocumentPreviewFrame` 去掉历史按钮、文件名与动作/缩放整行；`status`/`isolated` 只在提供时作为正文顶部紧凑状态条（保留下载/校验/失败状态与重试，ADR-058）。 |
| `packages/ui-mac/src/renderer/features/preview/preview-store.ts` | 加「当前查看器动作」登记：查看器注册 `{ zoom?, quickLook?, saveCopy?, reveal?, openExternal?, openWindow?, markdownMode? }`，卸载即注销；菜单读它与既有历史栈。 |
| `packages/ui-mac/src/renderer/features/preview/session-right-rail.tsx` | 同调用链必需：预览页签激活时把唯一 `⋯` `DropdownMenu` 挂到 `Tabs.trailing`，条目按 design §4.7 顺序与条件出现；无快捷键绑定。 |
| `packages/ui-mac/src/renderer/features/preview/preview-pane.tsx` | 删 `HistoryNav`；各来源向 store 注册动作（工作区文件：保存、访达中显示 `workspaceFile.reveal`、默认应用打开；产物：快速查看 `quickLook`、保存、外开；HTML 独立窗口；Markdown 源码/预览）；只注册现有 API 能做到的项，不新增 IPC。 |
| `packages/ui-mac/src/renderer/features/preview/native-document.tsx` | 删 `ZoomBar`，把适合宽度/原始大小/缩小/放大注册为动作，仍走 `RailPreviewZoom` 与既有步长校验；默认 `fit-width` 不变。 |
| `packages/ui-mac/src/renderer/features/preview/native-slot.tsx` | 除自身外再观察最近的外壳主工作区容器与窗口尺寸，按帧合并测量，只在边界变化时 `update`（覆盖左栏折叠/拖拽导致的纯平移）；零尺寸先 `release`，恢复后重新认领。 |
| `packages/ui-mac/src/renderer/features/preview/files-panel.tsx` | `DirectoryRow` 换成 design-system `Tree`（当前目录节点平铺，`meta` 为字节数）的 32px 行，↑/↓ 游走 `tabindex`；不加密度设置。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-rail/files/file-viewer-view.tsx` | 删重复文件名头；原头部动作改为注册到 preview store（经 `preview-pane.tsx` 传入的注册回调，组件不直接依赖 features 层）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-rail/files/session-rail-files.css` | `.a-fv-root` 由 `position:absolute; inset` 改为 flex 文档流 `flex:1; min-height:0; min-width:0; width:100%`；不覆盖 rail 的 1px 左边框。 |
| `docs/design/current/{session-workspace,settings,composer,shell-sidebar}/components.md` | 按 delivery-ux 交接规则 5 登记落地面：三键审批卡、工具与网络合并页、排队单下拉、32px 文件树、页签栏 `⋯` 预览菜单，链接 `2026-12-07-1994-ux-convergence` 样张锚点。 |

### 顺序

1. 预览动作登记：`preview-store.ts` + `Tabs.trailing` + 右栏 `⋯` 菜单，先写 `features/preview` 组件用例（菜单条目与历史/缩放回调、无三行头）看到红，再删 `HistoryNav` / `ZoomBar` / 重复文件名头与 `DocumentPreviewFrame` 横条。
2. 几何：`native-slot` 平移跟踪用例先红（尺寸不变、`left` 变化须触发 `update`；零尺寸释放后再认领），再改实现；`.a-fv-root` 进 flex 流。
3. 滚动与密度：`components.css` 滚动链、32px 文件行、`files-panel.tsx` 换 `Tree` 与 ↑/↓ 用例。
4. 跑 `features/preview` 相关测试、`session-rail-files.test.ts`、`file-viewer.test.ts`、`design-system.test.ts`、`ratchet-gate.test.ts` + typecheck；`docs/design/current` 登记；提交 Unit 3。
5. 一次性真机验证（见证明），返回前 `affected-tests --list`。

### 风险

- **双滚动**：只让真正的内容体滚动；内有独立列表的定制中心/自动化页保持原列表唯一滚动。由一次性真机滚动检查覆盖四处侧栏/设置与两张内含列表的页面。
- **原生视图贴合**：主工作区容器的 ResizeObserver 回调可能在过渡动画中频繁触发，按帧合并且只在边界变化时提交，避免 main 侧抖动；PDF/PPTX 既有代次与渐进切换不受影响（去工具条不重新加载）。
- **外壳 CSS 不在 design-system**：若高度链上缺 `min-height:0` 的中间层属于 `shell/**` 文件，按同调用链补并在偏离记录登记。
- **菜单项可用性**：某来源没有对应 API（例如无「访达中显示」）时该项不出现，不伪造。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-07 无三行头 + `⋯` 能力保留 | `features/preview` 组件用例（模块既有测试文件；无则 `preview-pane.test.ts`）：预览打开后页签下无「上一个预览」按钮、无重复文件名、无缩放工具条；`⋯` 含上一/下一文件（调历史栈）、适合宽度/原始大小/缩小/放大（调 `setZoom`）、保存/外开等按格式出现 | fast（组件运行时） | 旧结构查询到 `pv-history` / `pv-zoom`；菜单缺项 |
| AC-07 左栏平移跟踪 | `native-slot` 用例（无测试文件则新建 `native-slot.test.ts`）：自身尺寸不变、外层容器变化使 `left` 改变时调用 `claim.update`；零尺寸 `release`、恢复后再认领 | fast | 只观察自身尺寸时 `update` 不被调用 |
| AC-07 32px 文件树 | 文件面板用例：行为 `Tree` 节点、↑/↓ 移动焦点 | fast | `DirectoryRow` 无方向键游走 |
| AC-07 滚动链 / 竖线 / 全幅 | `design-system.test.ts`：`.cs-body`、`.ui-sheet-b`、设置版心 `.page` 的纵向滚动与 `min-height:0` 规则；`session-rail-files` 用例：`.a-fv-root` 不再是绝对定位 | fast | 规则回退即红 |
| AC-07 端到端 | 一次性：Electron 真机脚本，四处溢出列表滚到底并点击末项；右栏依次打开图片/HTML/DOCX/PDF/PPTX/XLSX 样本，拖窄拉宽右栏、折叠左栏、改窗口高度，截图确认竖线连续、查看器铺满到底、内部读到末页末行；记录命令与截图路径 | one-time | 截图可见留白、断线或无法到达末项 |

### 偏离记录

- **真机验证延后（编排器裁定 r1）**：本车道不开 Electron 窗口、不截屏。AC-07 由组件用例、单元测试与 CSS/棘轮断言证明；「证明」表最后一行（打包 / 无头真机滚动与右栏样本截图）在合并后的集成分支上跑一次。
- **字节列没有画**：工作区目录列表（`FileSystemEntry`）不带文件大小，`files-panel.tsx` 的 32px 行只有名字与图标，`Tree` 的 `meta` 留空；`.ui-filelist .ui-tree-row .meta` 的等宽列规则已备好，列表能拿到大小时直接生效。不为它新增 IPC。
- **滚动模式不需要修饰类**：`PageScaffold` 只有设置页在用，定制中心 / 自动化不用它，所以 `.page` 直接改为纵向滚动，`spatial/layout.tsx` 没改。高度链上补 `min-height:0` 的只有 `.main` 与 `.cs`，都在 `components.css`，`shell/**` 没动。
- **`Tree` 的两处增量**（`design-system/spatial/surfaces.tsx`）：加 `class` 属性（承载 `ui-filelist` 密度）；可见行改为 `createMemo` 并复用未变的行对象，目录刷新时 `<For>` 不重建行（#1938「行不重建」断言依赖它）。
- **`FileViewerView` 的头部按宿主保留**：生产预览经 `preview-pane.tsx` 传 `registerActions`，头部不画、动作进「⋯」；没传的宿主（旧 `SessionRailFiles` 与测试运行时）仍画原头部。`.a-fv-root` 进文档流后，`session-rail-files.css` 加 `.a-srf-stack:has(> .a-fv-root) > .a-srf-tree-layer { display:none }`，查看器打开时把下面的目录层藏起来（以前靠绝对定位盖住）。
- **「在访达中显示」只在 macOS 用访达字样**：其它平台沿用既有 `codepuppy.fileViewer.revealDir` 文案。
- **其它接口变化**：`DocumentPreviewFrame` 只剩 `title`（读屏区域名）、`isolated`、`status`、`children`，`PreviewHistory` 类型从 `frames.tsx` 移除；`native-document.tsx` 导出 `stepZoom` 给菜单算缩小 / 放大是否到头；`native-slot.tsx` 导出 `createBoundsTracker`，一开始就是零尺寸不认领。新增 i18n 键 `codepuppy.preview.menu.*`（11 个，中英）与 `scan` 图标（「原始大小」）。
- **表外测试改动**：`codepuppy-ui/session-rail/files/files-test-runtime.tsx`（`previewActions` 选项挂真 preview store）、`test-component/file-viewer.cases.ts`（happy-dom 无布局，给 `.pv-native-slot` 打桩矩形；缩放改经「⋯」菜单 4 条）、`test-component/home-right-panel.cases.ts`（文件行选择器改为树行）、`test-component/session-preview-surfaces.cases.ts`（三行头不在、「⋯」翻历史、树行 ↑ / ↓ / 回车）。
- **反向实测**：`native-slot` 的 `sameBounds` 不比 x / y ⇒ 平移用例转红；右栏「上一个文件」接成 `store.forward` ⇒ 「#1911 会话三块界面真组件」转红。两处都已改回。

**审计 R1 修复（Codex 独立审计 9 项，一次提交）**

- **#1 没带 metadata 的询问拿不到作用域**：引擎建请求时用的是发起方传进来的 metadata 对象（`core/src/permission.ts` 的 `request()` 读 `input.metadata`），`FileAccess.authorizeRead` 对工作区外的读不传，ext 的 evaluate 钩子没有对象可写；`core/src/file-access.ts` 不在接管面，不改。所以作用域改由审批卡宿主补：`permission-watcher.tsx` 按请求所属会话的 `projectID` 经共享的 `approvalScopeOfProject` 算（与 ext 的 `policyWorkspace` 同一条映射，`global` ⇒ 用户全局），作为 `PermissionDialog` 的 `fallbackScope`；请求自带作用域时仍以它为准。派单要的「register-policy 证明作用域进了待审请求」在不改引擎的前提下做不到，证据改在 `PermissionDialog.test.ts`（无作用域只有两键、有宿主作用域三键并记到那里，去掉回退即红）。这类请求的风险分类仍是「风险未知」（审计前已如此，同一原因）。
- **#2 git 项目里也看用户全局规则**：`loadCapabilityRules` 改为可读多个分区，顺序由共享的 `capabilityRuleWorkspaces` 给（项目分区、再用户全局）；deny 与每次确认在更前面判。测试 Location 是引擎的 `global` 项目，`register-policy.test.ts` 的 `setup` 加 `projectID` 选项，经原型包一层的插件上下文让 ext 看到 git 项目。
- **#3 拨号途中撤销租约**：拨号前把这次尝试挂在租约下（撤销即中止拨号），拿到 socket 后再判一次准入；租约没了就关掉上游、回 403（`lease-revoked`），不回 200。
- **#4 设置页实时刷新**：窗口内 `CustomEvent`（名字 `TOOL_POLICY_CHANGED_EVENT` 放在 `tool-policy-wire.ts`，不过 preload）；审批卡「始终允许」保存成功、设置页自己写入或重置成功都发，设置页打开时订阅，自己发的不重复读，没在看这一节时只作废缓存。
- **#5 撤回回 204 不等于撤回成功**：`InboxApi` 加 `delivered`（会话里有同 id 的消息即已送达，经 `session.message.get`），队列也记下收到过的 delivered 事件；已送达则「退回编辑」不交回原文。确认这一步本身失败时照样交回 —— 原文只在这里，宁可让用户看见再决定，不悄悄丢掉。
- **#6 退回编辑绑定发起会话**：撤回前定格发起会话的身份键；完成时仍在原会话就读写输入框并聚焦，已换走就接到窗口级草稿暂存（`sessionDraftStash`）里原会话的那份，回原会话时随草稿出现，不碰眼前会话、不抢焦点。
- **#7 「⋯」菜单让开原生视图**：菜单开着时经 `codepuppy-ui/modal-presence` 的 `enterModal` 上报（原生视图协调器已订阅它），关上或随页签栏卸掉即撤回；`modal-presence.ts` 文件头的生产者清单补上这一项（表外文件，只改注释）。
- **#8**：`PermissionDialog` 与窗口级出网宿主的 Portal 包层加 `ui-root`。**#9**：`Tree` 的 Tab 入口只从还在的行里取（焦点行 → 选中行 → 第一行）。
- **表外文件**：`codepuppy-ui/{permission-watcher.tsx,modal-presence.ts}`、`main/network-egress-proxy.ts`、`test-component/{session-mounted-slots,design-system}.cases.ts`（假引擎加「消息查不到」与可挂住的撤回；设计系统加 Tree 用例）、`renderer/subprocess-cases.test.ts`（设计系统 26→27、会话槽位 10→11）。
- **反向实测（逐项改回缺陷态再跑，均转红后复原）**：#1 去掉 `fallbackScope` 回退；#2 只读项目分区；#3 拨号不挂租约、不复核（回 200）；#4 不订阅；#5 不看送达；#6 不分辨发起会话（B 的输入框被写入）；#7 不上报；#9 旧的 Tab 入口算法。
