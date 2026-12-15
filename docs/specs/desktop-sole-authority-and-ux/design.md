---
id: DESIGN-desktop-sole-authority-and-ux
title: Code Puppy 唯一配置权威、标准扩展安装授权流与桌面交互收敛技术设计
summary: 将扩展操作与就绪投影分离，冻结唯一配置与能力蒸馏、快照索引、脱敏隔离、权限租约、收件箱及无标题预览的跨层契约。
kind: tech-design
status: approved
spec: SPEC-desktop-sole-authority-and-ux
spec_version: 1
review:
  rounds: 1
  reviewed_sha: 6f6aaeec91
  verdict: approved
owners: [owner]
last_reviewed: 2026-12-07
---

# DESIGN-desktop-sole-authority-and-ux｜唯一权威与桌面交互收敛

本文只决定契约、属主与失败边界；不包含实施文件清单、实施顺序或验证计划。§3、§7 已退役。所有“新增开口”均是本次设计的决定，**不是 HEAD 已具备的能力**。

## 1. 基线

- 代码证据固定于 [`a8e52b1b6e6e9ff7df88b36aca80b3a12100706e`](https://github.com/impharaon/alpha-code/tree/a8e52b1b6e6e9ff7df88b36aca80b3a12100706e)；本文 `file:line` 均按该版本读取，不沿用 brief 的行号而不核实。
- 输入为同目录已批准的 [SPEC-desktop-sole-authority-and-ux v1](spec.md)（2026-12-07 owner「整套方案批准」，覆盖 BR-01..07 / AC-01..07、`impharaon/alpha-code#1994` 项 1–18）。
- 体验采用 spec「体验约定」1–4 及同批获批的本地渲染样张 [`docs/design/2026-12-07-1994-ux-convergence/frames.html`](../../design/2026-12-07-1994-ux-convergence/frames.html)（自检收据 [`self-check.md`](../../design/2026-12-07-1994-ux-convergence/self-check.md)，四个锚点 `#queue-single-dropdown`、`#hub-install-and-auth-flow`、`#unified-permissions-and-settings`、`#shell-scroll-and-clean-preview` 已过浅/深色 × 1440/1280 无头 Chromium 渲染与反向变红校验，并按 owner 裁定固定审批三键顺序为 `拒绝 | 允许一次 | 始终允许`）。
- 继承 [DESIGN-v033-core-reliability](../v033-core-reliability/design.md) Wave 0 的单客户端/事件流、非强制重载、托管 MCP 热收敛、准入不等握手与可信事实层；继承 [DESIGN-v033-plugins-preview-office](../v033-plugins-preview-office/design.md) Wave 1 的待答请求/出网卡宿主与 Wave 2 的唯一预览、PPTX 双引擎；继承 [DESIGN-v033-shell-layout-a11y](../v033-shell-layout-a11y/design.md) Wave 3 的页面流、右栏宽度和 `Tabs.fill`。本文只替换其明确指出的缺口。
- 权威：[alpha-work:ADR-004](https://github.com/impharaon/alpha-work/blob/11c8b74/governance/ADR-004-cloud-capability-integration-surfaces.md)、[alpha-work:ADR-005](https://github.com/impharaon/alpha-work/blob/11c8b74/governance/ADR-005-harness-capability-agent-perception.md)、本仓 ADR-041/048/053/056/057/058；[secrets v8](../secrets-usable-not-visible/spec.md)、[stored-credentials v2](../stored-credentials-fence/spec.md) 的真实凭据不进入模型不变量不变。本次不切换引擎代际。

| 规则 / 验收 | 本文决定与交互字段 |
| --- | --- |
| BR-01 / AC-01 | §4.1 唯一配置、工具空间、逐能力蒸馏与闭集准入；§4.3 无参 status |
| BR-02 / AC-02 | §4.2 显式候选导入、一次解析索引与包隔离 |
| BR-03 / AC-03 | §4.3 操作账本、就绪投影、四阶段安装/授权及拒绝显示快照 |
| BR-04 / AC-04 | §4.5 三键、持久范围、连接操作租约与 settings 撤销 |
| BR-05 / AC-05 | §4.6 queue/steer、撤回编辑与 interrupt-resume |
| BR-06 / AC-06 | §4.4 七点脱敏故障隔离；安全上限及输入冲突见 §10 |
| BR-07 / AC-07 | §4.7 有界滚动、六格式统一无标题预览 |

## 2. 地面真相

调查边界：只读决定上述六支柱的生产入口、现有属主和直接消费者。停止条件是每项依赖能指向可调用符号或 §4 的明确开口；不调查邻近缺陷或重审已落地 Wave 0–3。

### 2.1 已核实事实（观察）

| 证据 | HEAD 上的事实及含义 |
| --- | --- |
| P-01 | `packages/ui-mac/src/main/codepuppy-config-injection.ts:129-162` 的 `UPSTREAM_ONLY_PLUGINS` 仅含 provider 与 models.dev/wellknown/browser；`:371-374` 对应测试在 `codepuppy-config-injection.test.ts` 只比较 ProviderPlugins 加三项，没有 builtin skill/tools 的全集检查。 |
| P-02 | `packages/core/src/plugin/internal.ts:242-303` 的 pre/post 含 `SkillPlugin`、`OpenCodeTools`、`McpResourceTools`，并展开 providers、websearch、optimize；`:309-327` 仅在 hosted 时排除 Console。`plugin/skill.ts:23-44` 注册两条 `skill://opencode/SKILL.md` / `skill://report/SKILL.md`。 |
| P-03 | `packages/core/src/tool/plugin/opencode.ts:96-118` 注册 namespace 并在 context/compaction/generate 注入 `tools.opencode.session_move`；`:119-296` 实际有 **6** 项工具，brief 的“5”是计数笔误。`tool/plugin/mcp-resource.ts:18-95` 另有两项 MCP 资源工具与独立 permission.assert。`artifact.ts:78-141`、`schedule.ts:84-145` 也使用同一上游 namespace，不能只处理六项便声称零泄漏。 |
| P-04 | `packages/core/src/tool.ts:30-37` Editor 有 list/get/add/remove；`:242-253` 的 update **强制保留原名和 namespace**。故不能靠 `editor.update` 完成改名，更不能只改工具说明。 |
| P-05 | `packages/core/src/config/discovery.ts:29-40,60-88` 仍派生上游系统/MDM 路径和 `.opencode` 候选；`config/codepuppy-isolation.ts:5` 是现有 hosted 判据。`packages/ui-mac/src/main/engine-global-config.ts:107-127` 在旧 source 存在时导入并复制。`packages/ext/src/policy/managed.ts:36-45,113-117` 也独立读上游托管路径。 |
| P-06 | `packages/ext/src/plugin.ts:686-711` skillTail 处理 inherited native 状态和包技能，但无“未知 skill:// 默认不准入”闭集。`plugin-package-skills.ts:8-39` 重建包/技能数组；`package-scope.ts:72` 再查身份，形成重复工作。 |
| P-07 | `packages/ui-mac/src/main/index.ts:1513-1517` 启动调用 `runGlobalEcosystemGate`。`ecosystem-import.ts:178,192-198` 的发现函数读 Claude 已装插件及 Claude/上游 MCP；导入不是必须绑定启动的能力。 |
| P-08 | `packages/ui-mac/src/shared/extension-runtime-snapshot-read.ts:16-24` 先 read/parse/全体验证，再比较 revision；`:58-62` `packages.every` 使一个坏包否定整份文件；`:31-49` 每个 watch 调用各开目录 watcher。四个消费者在 ext `plugin-package-invocation.ts:641`、`plugin-package-hooks.ts:178`、`plugin-package-language.ts:195`、`plugin-package-styles.ts:140`。 |
| P-09 | `packages/ui-mac/src/main/packages-store/index.ts:34-35,98,191` 持有事务与 afterCommit；`packages-store/snapshot.ts:60-71` 原子发布 snapshot。`host-code-supervisor.ts:43,69,348-416,474` 已有包级熔断、状态投影和 retry，不能再另造一套崩溃计数。`packages/core/src/plugin.ts:278` 的 awaitActivation 是准入等待面。 |
| P-10 | `packages/ui-mac/src/main/package-mcp-oauth.ts:58-68` 的 authenticated 来自 integration credential row，可能与实时 server needs_auth 相悖。`renderer/services/engine-mcp-signin.ts:106-186` 已用 integration.oauth connect/status/complete/cancel，不应另起 main callback listener。 |
| P-11 | ext `hub-tools.ts:49-59` 的 install ask 依赖 sidecar 记住的搜索 subject；`policy/index.ts:598-627` 在 confirm 之后才存 display，catch 删除后 refused，前置拒绝易丢归属。 |
| P-12 | ext `execution.ts:36-40` 用 runPromise；`secret-diagnostics.ts:41-44` 只读顶层 code。worker 错误协议在 ui-mac `main/execution-file-protocol.ts:10-12,60,79-88` 保留 NotFound/Failed.cause；util `codepuppy-execution.ts:71-73` 定义对应 Environment 标签。 |
| P-13 | ext `secret-values.ts:128-144` 对私钥作 fatal UTF-8 decode；`:145-177` URL/netrc/INI 任一非法行可抛出。`secret-files.ts:79-102` 成功后才记 version；`:257-267` 每次 refresh 都增加代次；`:343-348` 已有 SQLite 250ms timeout。schema `codepuppy-protected-files.ts:199-203` SSH 通配未排除 OS 元数据；`:226-248` 浏览器 SQLite 在采集名单中。 |
| P-14 | ext `secret-mask.ts:84-89,584-586` 已有 closing 与 calls 排空，但 begin 的异步 refresh 与登记/closing、capture 的释放仍须视为同一生命周期；`secret-files.ts:258,267` 已释放时抛 LOCATION_RELEASED。不是删掉这个错误就安全。 |
| P-15 | ui-mac `renderer/index.tsx:452-456` 未传 projectID；`PermissionDialog.tsx:77-82,184` 用 projectID 限制 always。ext `policy/index.ts:98-101` 已按 global 项目目录/真实 project ID 分区；`policy/store.ts:34,55,75` 是既有策略持久入口。 |
| P-16 | ui-mac `shared/network-egress-wire.ts:14,44-63` 仍是 allow-session/allow-persist，settings 无临时放行；`main/network-egress-approval.ts:153-172,183-188` temporary 按目标地址一直存内存。`main/connector-egress-attribution.ts:13-43` 已有连接尝试的不可猜标记，**只是归因，不是权限**。proxy `network-egress-proxy.ts:375-383` 可识别这种标记。 |
| P-17 | `renderer/features/session-dock/inbox-queue.ts:21-27,85-98` 已有 inbox update/cancel/takeBack，insertNow 仅改 delivery。core `session/execution.ts:151-167` 已提供 interrupt(resume)，steer-scoped wake 保留其余 queue。UI `design-system/rich/composer.tsx:119,131-152` 丢掉 delivery 并使用 hover 三按钮。 |
| P-18 | ui-mac `renderer/design-system/components.css:303,336,368` 的 overflow:hidden 截断内容，`:355` rail 已有 border-left。`features/preview/preview-pane.tsx:119` 仍画 HistoryNav；`codepuppy-ui/session-rail/files/file-viewer-view.tsx:453-479` 有重复头；`features/preview/native-document.tsx:58-95` 有 ZoomBar。既有 native host 与唯一 preview store 仍是正确属主。 |

### 2.2 #1919 为何未终结多插件 spinner（结构性复发）

四项同时成立，不把症状归因于“再少轮询一点”：

| 根因 | HEAD 证据 | 被破坏的不变量 | 本次结构替换 |
| --- | --- | --- | --- |
| A：核验未成功即待重载 | `main/hub-view.ts:19,377,398,406-413`，先取不带 itemID 的 pending；非 MCP 没有逐项 pending；probe 未 ok 的兜底是 reload-pending | “未获得新证据”不等于“本包正在执行用户操作” | operation 唯一来自逐包操作账本；probe 暂不可达只影响观测新鲜度 |
| B：V2 包恒真分支 | `main/ext-ipc.ts:254-257`，`pluginPackageStoreKey(graph)` 对所有 V2 包为真，短路 items 过滤 | 改 P 不能重新 connect 所有 Q | engine-ready 才全量；reload/mutation 只取目标包及其组件 |
| C：ID 和作用域失配 | `main/reload-coordinator.ts:59-78,282-289`；`ext-ipc.ts:288,316`；`hub-view.ts:398` | packageId/componentId/native ID 不可混用；空 items 不是“所有包在操作” | 有类型 TargetSet；原生来源也传真实目标；scope-only reload 不能写包 operation |
| D：UI 复刻状态机 | `renderer/extensions/extension-hub.tsx:1807-1843` 在凭据、live MCP、reload-pending 间自行选 spinner | 用户操作进度不得由背景核验倒推出 | 四个消费者只渲染 main 的统一投影和 display，连接状态只画静态状态 |
| E：HostCode 独立第二状态源 | `extension-hub.tsx:1855-1857` 另用 `RuntimePluginRow`（`runtime-plugins.tsx:257-266`）直连 `extIpc.hostCode.view()`；`host-code-supervisor.ts:384-399` 在新引擎代次启动期间将所有已启用 host-code 包标为 `pending` →「正在启用」 | 旁观 host-code 包不得因其他包引发引擎换代而一起显示「正在启用」 | `HostCodeSupervisor` 收归 main 单一 `ExtensionStatusProjectionV1`；无自身 active operation 的换代 `pending` 映射为静态 `loaded="unknown"` 并保留上次已知稳态，退役 `RuntimePluginRow` / `RuntimeQuarantineBanner` 平行推导 |

推断：短暂 HTTP 失败、Location rebuild、host-code 重启或快照 CPU 高峰可以共同触发 A→D；**未在本设计会话复现真机“7/8”次数**，不把静态可达路径冒称真机证明。B/C 的代码缺陷与 A/D 的条件均已按 HEAD 核实。

## 4. 接口契约

### 4.1 唯一配置、工具归口与上游能力蒸馏（BR-01）

#### 4.1.1 配置来源契约

hosted 判据只复用 `codepuppyIsolation()`，不增开关。四层根继续只由 `user-data-layout.ts` / `EngineStoragePaths` 派生：

| 域 | 唯一写者 / 读者 | 本次决定 |
| --- | --- | --- |
| 安装、启停、项目信任、授权声明 | main packages.db → 已发布 runtime snapshot → ext | 不能从引擎原生技能/目录发现反写为“用户已安装” |
| 用户普通设置 | main `<userData>/config.jsonc` / 显式配置投影 | 保留其他属主兄弟字段；不把 MCP secret 写进配置正文 |
| 凭据 | main 既有凭据库及版本化 secret resource；ext 只消费受控表 | skill、status、诊断均只见 presence / 状态，不见值或 secretRefs |
| 项目配置/技能/agent/command | 已有项目 gate 的 `.codepuppy/` 来源与信任判定 | hosted 不发现 `.opencode`、直接 `opencode.json(c)`、上游系统目录/MDM、用户全局上游根；realpath 别名同样不得绕入 |
| 应用首次初始化 | main 初始化自己的层与预装包 | `migrateEngineGlobalConfig` 不再以“旧 source 存在”触发上游导入；已存在 Code Puppy 层继续按其属主读取，不设计旧记录迁移 |

新增开口 **ConfigDiscovery hosted source suppression（复用已接管 `config/discovery.ts` + `@codepuppy/ext` L0 单属主）**：在 `packages/core/src/config/discovery.ts`（已在 `UPSTREAM_EXCLUDES` 接管清单内）生成候选列表前应用 `codepuppyIsolation()` 隔离——hosted 模式下清空上游 system/MDM、上游用户全局目录、直接 `opencode.json(c)`、项目 `.opencode` / `.claude` / `.agents` 隐式候选，**且不在 `ConfigDiscovery` 中塞入 `.codepuppy`**（否则上游发现器会去读不存在的 `.codepuppy/opencode.json` 并造成重复加载）；项目 `.codepuppy/` 配置、技能、助手与命令继续由既有唯一属主 `@codepuppy/ext`（`packages/ext/src/plugin.ts:444-458,645-662`）在项目信任闸门后加载。ext `policy/managed.ts` 消费同一 bootstrap 托管策略路径，不再重新拼接上游路径。（注：退役原 `ADR-049` / `codepuppy-authority-registry` `project-opencode-config-trust` 对受信任项目 `.opencode/` 与 `.claude/skills` 的隐式读取已列入 `spec.md`「用户会碰到的限制」与「待决」供 owner 显式确认，获批后同步更新权威登记册条目。）

`skillTail` 的默认准入改为**三来源身份白名单**：① snapshot 内已安装且启用、未 tripped、适用于本作用域的包技能；② 用户 `.codepuppy` 项目技能且现有信任/权限允许；③ 用户已显式授权连接的远端 MCP 技能（`ADR-054` `Skill.Remote` / `skill://mcp-<sha>/SKILL.md`，`packages/core/src/mcp/skills.ts:67,237`）。路径与 URI 按 canonical realpath 边界、安装映射与已授权 MCP server 身份核对，不能用文件名、描述或 `codepuppy-*` 前缀代替 provenance。所有未分类的本地内置裸 `skill://*`（包括 `skill://opencode/SKILL.md`、`skill://report/SKILL.md` 和未来新增项）默认移除；索引、显式调用和注入正文遵循同一个结果。移除本机 `.claude` / `.opencode` 遗留技能的隐式自动纳入行为（不删除用户磁盘文件，需要时由 §4.2 用户显式导入为包）。

#### 4.1.2 工具命名空间 L0 归口，零新增 L3 上游接管且执行能力不丢失

**决定的开口严格落在 `@codepuppy/ext` L0 变换层（遵循 `ADR-029` L0 优先，零新增 `packages/core/src/tool/plugin/*.ts` L3 文件接管）**：核对 `scripts/north-star-guard.sh --print-takeover` 可知 `core/src/tool/plugin/{opencode,mcp-resource,artifact,schedule,websearch,webfetch}.ts` 均不在接管清单中，而 `core/src/tool.ts` 的 `ToolEditor`（P-04）已原生暴露 `list` / `get` / `remove` / `add`。因此在 `@codepuppy/ext` 的 `tool.transform` 中对闭集登记的上游 `opencode` 命名空间工具执行 `const t = editor.get(oldId)` → `editor.remove(oldId)` → `editor.add({ ...t, id: newId, namespace: "codepuppy", description })`：原封不动保留 core 原生 `execute` 闭包、input/output Schema 与安全边界行为，同时在 `tool.transform` 中改写 `websearch` / `webfetch` 描述中的上游品牌文案，在 `ext` `session.hook` 中将 `tools.opencode.session_move` 的 `SystemPart` 改写为 `tools.codepuppy.session_move`，并在 `ext` `command.transform` 中改写或停用内置 `/initialize`、`/schedule` 命令模板中的上游路径指令（同时在 `ext/src/factory-deny.ts:43` 退役遗留的 `/customize-opencode` 占位命令）。

| hosted Code Mode 调用 | 复用 HEAD 原生执行器契约与默认值（L0 `tool.transform` 重注册） |
| --- | --- |
| `tools.codepuppy.session_rename` | 源自 `opencode.ts:119-137`，省略 sessionID=当前；title.trim() 非空，否则 ToolFailure |
| `tools.codepuppy.session_move` | 源自 `:139-175`，省略 sessionID=当前；directory 相对当前 Session 解析；现有 external-directory 审批不变；steer 在安全边界生效，同一 execute 不运行依赖新目录的后续工具 |
| `tools.codepuppy.worktree_create/list/remove` | 源自 `:176-233`，create 按当前 project；list 无参；remove 的 force 默认 false，保留 edit 权限与真实 modified-files 错误，不新增确认 |
| `tools.codepuppy.models` | 源自 `:234-296`，复用 ModelsInput/Output：offset=0、limit=20、type=chat、query/provider/all 可选；这是已有分页契约，不另定上限 |
| `tools.codepuppy.list_mcp_resources/read_mcp_resource` | 源自 `mcp-resource.ts:18-95`，list 可选 server；read 必填 server/uri，非本机文件；保留 MCP resource schema 与按 server 的权限 |
| 现有本机 artifact/schedule 族 | P-03 同样在激活时经 L0 `tool.transform` 归口至 `codepuppy` 命名空间，保持现有 schema/执行行为（引擎本机对象工具，不恢复已退役的云 `codepuppy_artifacts` / 轮询工具） |

**工具身份与无人值守策略同步（严守 `ADR-041`）**：在 `packages/ext/src/policy/identity.ts` 中将上述重归口后的内置 `codepuppy.*` 工具显式登记进 `HOST_TOOLS` 第一方宿主身份表，并在 MCP server 命名规范化中**保留 `"codepuppy"` 前缀**（拒绝或隔离同名第三方 MCP server key 碰撞，杜绝内置 `codepuppy.*` 工具跌落到未断言的 `borrowed` MCP 身份或丢失 `ToolCallCard` 归属）；在无人值守自动化策略（与 `schedule/check.ts` 对齐）中同步拦截 `codepuppy.{schedule,session,worktree}_*` 自修改调用；并将新增只读诊断工具 `codepuppy_diagnostics` 加入 `ext/src/hub-tools.ts` 的 `TIER_READ_ONLY_RESOURCES`（在 `codepuppy-ask` 默认档下免弹窗直读）。不保留模型可见的 `opencode` 双名或 alias 兼容期；无 namespace 的 `read`/`edit`/`shell` 等保持 `core-engine-internal`。

SystemPart 在 context/compaction/generate 三处经 `ext` `session.hook` 统一改写为：“在当前目录之外创建并打算使用工作树时，通过 execute 调用 tools.codepuppy.session_move；迁移到下一个安全边界后，再执行依赖新目录的操作。”品牌 namespace 的最终暴露检查在工具表输出端拒绝未归口项；`opencode.skill` 加入 `UPSTREAM_ONLY_PLUGINS` 明确停用，`opencode.config.compatibility` 保持在 `UPSTREAM_ONLY_PLUGINS`（`ADR-047` N3）。

#### 4.1.3 逐节能力蒸馏矩阵（Tier 2 归属）

以下源正文已完整读取；区间按 `opencode.md` 273 行、`report.md` 124 行。目标为 **codepuppy-plugins:packages/core-skills/skills/**，先修既有属主，只新增无属主的 diagnostics。此提交不跨仓修改技能。

| 上游有用章节 / 能力 | Code Puppy 第一方归属 | 蒸馏后的唯一事实及删去的上游指令 |
| --- | --- | --- |
| opencode 引言、Version policy（1–33） | customize-codepuppy；plugin-helper | 只教 Code Puppy 当前 V2 契约，从已发布工具/包文法取事实；不将上游网站、schema URL 或 V1 兼容声明当桌面权威 |
| CLI / Settings / Keybinds（34–67） | customize-codepuppy | 对应桌面设置、命令面板、已有快捷键入口；上游 terminal-only cli.json、终端插件、service CLI 是不同产品外壳，登记 retire-upstream-only 并说明桌面替代入口，不假造 Code Puppy CLI |
| Configuration（68–113） | customize-codepuppy | MCP/扩展属于 packages.db/定制中心；普通用户配置是 `<userData>/config.jsonc`，项目仅 `.codepuppy`；去掉旧 `$CODEPUPPY_GLOBAL_DIR/codepuppy.jsonc` 配 MCP 说法，保留“不覆盖其他字段”和热生效，不教 .opencode/重启应用 |
| MCP servers（114–140） | customize-codepuppy | OAuth 优先用 UI；不在 shell 跑交互 auth、不在聊天索取 key；API Key 用遮蔽表单；`codepuppy_hub_status({id?,kind?})` 查已安装；清楚区分待授权/待配置/已授权·工具未连接/已启用 |
| V1→V2 migration（141–157） | plugin-helper / agent-creator | 提炼当前 V2 文法与保留用户无关字段的原则；上游兼容迁移/目录规则退役，不为本期建立迁移功能或第二种权限语法 |
| Plugins / RPC（158–168） | plugin-helper | ESM 导出、hooks/transforms/tools、包入口及已有合法插件 context；不教上游 TUI 插件和产品品牌链接；实际类型从 V2 plugin 接口读取，不新建 UI 私有桥 |
| Service（169–188） | codepuppy-diagnostics；customize-codepuppy | 区分桌面、sidecar、Location 的故障面；配置热收敛无需重启；不教 opencode service 命令，也不让助手 kill sidecar 作为常规应用配置步骤 |
| API（189–226） | codepuppy-workspace | Code Mode search namespace=codepuppy，调用 §4.1.2 六项 + 两资源工具；没有工具覆盖的开发问题由 plugin-helper 查本地 V2 接口，不教 opencode api 或自行拼无鉴权 HTTP |
| Client / SDK（227–250） | plugin-helper | 保留外部 API client 与嵌入 SDK 的边界知识，引用项目真实 V2 类型；这是开发知识，不授权在桌面启动第二服务、导入 main 私有模块或绕凭据通路 |
| 工作目录、工作树/模型/资源（正文 API 与运行工具） | codepuppy-workspace | `tools.codepuppy.*`、worktree_create 后 session_move 的边界、worktree_list/remove、models 检索与资源 inspection；产物 `<project>/.codepuppy/runs/<runId>/artifacts/` 可正常读写，不能把整个 .codepuppy 禁掉 |
| 配置权限 / agent 文法 | agent-creator；plugin-helper | V2 `{ action, resource, effect }`，复用当前 Schema/身份；不使用 V1 bash/task/list 键、不含 opencode.ai/docs 指南链接 |
| Troubleshooting（251–273） | **新 codepuppy-diagnostics** | 只收 Code Puppy 版本/渠道、OS/shell、hub_status 活跃摘要、`<userData>/logs/` 白名单诊断；分离 UI/引擎/单项目，最小复现；不读取数据库/凭据库或 dump env |
| report Workflow / Standard diagnostics / User-specific context（1–62） | **新 codepuppy-diagnostics** | 记录“未知/不可用”而不猜；收实际操作、频率、期望/实际、最近变更、试过的办法；不扫上游配置找插件，不采 token/prompt/文件正文 |
| report Issue format / Publishing（63–124） | **新 codepuppy-diagnostics** | 标题、环境、最小步骤、期望/实际、脱敏附注模板；先给用户审阅的反馈/Issue 草稿，仅用户确认后按现有反馈通路发送；不自动发 upstream Issue、不新增本地诊断的审批步骤 |

诊断新增只读开口 `extensions.diagnostics()`（同一 main IPC / hubBridge 的脱敏读取，模型工具名 `codepuppy_diagnostics`）：输入 `{}`，输出 `{version, channel, os, shell?, extensions: ExtensionStatusProjectionV1[], diagnostics: SecretMaskDiagnostic[]}`；以上字段必填，shell 可缺；没有路径、secretRefs、token、任意日志行和错误正文。main 从 app version/channel、OS API、统一 projection 与现有闭枚举日志记录投影，不允许模型传任意日志路径。“读取日志”在此指读取这些白名单事件摘要，而非放开受保护日志正文。报告发布仍用既有反馈 UI；本期不新增通用 Issue 创建工具。

#### 4.1.4 闭集上游准入与四层感知

```ts
type UpstreamDisposition =
  | { kind: "absorb-to-codepuppy-skill"; targetSkill: string }
  | { kind: "rehome-to-codepuppy-tool"; targetNamespace: "codepuppy" }
  | { kind: "core-engine-internal" }
  | { kind: "retire-upstream-only"; reason: string }
type UpstreamCapability =
  | { kind: "plugin"; id: string; surfaceDigest: string }
  | { kind: "skill"; id: `skill://${string}`; surfaceDigest: string }
  | { kind: "tool-namespace"; id: string; surfaceDigest: string }
type UpstreamPerceptionDisposition = {
  capability: UpstreamCapability
  disposition: UpstreamDisposition
}
// UPSTREAM_PERCEPTION_DISPOSITIONS 是逐 ID、逐 surfaceDigest 的闭集，不能有 wildcard/default 行。
```

main 的权威登记数据持有这张账，提取方消费 core 的 **实际** `PluginInternal` pre/post 展开结果（含 hosted 排除前 Console）、builtin skill 注册值、实际工具 namespace（空 namespace 以固定键 `<default>` 登记）、内置 `Command.list()` 模板（如 `initialize.txt`、`schedule.txt`）、内置 `Agent` 提示及 MCP OAuth `clientInfo` 元数据。surfaceDigest 是规范化的模型可见 schema/说明/skill body/SystemPart/命令与助手提示/客户端标识的 SHA-256，不能把调用时模型状态、时钟、用户数据混进去。同 ID 内容变化也须产生 delta；仅比 ID 集合不足以防 SystemPart 或命令模板文案回流。

全集相等且每项处置存在、digest 一致，才通过；缺项、新名、改名或未吸收的内容变更返回 `unclassified upstream capability`。不得使用“凡 opencode.* 都 internal”或“全部新增都禁用”过门。设计的现有条目起点与逐次 SOP 在 [canonical runbook](../../runbooks/upstream-update.md#上游内置技能插件工具命名空间收纳与能力蒸馏-sop)；机器账本是未来实施产物，本次文档不冒充已部署门禁。

Tier 0 identity（真实注册能力，并在 `websearch-prompt-tool-parity.test.ts` 的 `registeredTools()` 中合并 hosted L0 重归口后的 `tools.codepuppy.*` 与 `CodePuppyExt` 工具）、Tier 1 TOOL_TEXT/schema、Tier 2 种子技能/agent 权限、Tier 3 错误/拒绝文案同一次能力发布对齐。P-01 缺口不能只补一条技能黑名单。需处理的已核输出点包括 ext `context-injection.ts:377,383`、L0 `tool.transform` 覆盖的 `websearch` / `webfetch` 描述、已接管 `core/src/mcp/client.ts:400` / `core/src/mcp/oauth.ts` clientMetadata / `core/src/session/to-session-error.ts:33,136`、ext `policy/managed.ts:36,113`、renderer `i18n/zh.ts:133,238`。上游命令、包模块 specifier、第三方原文和用户源码不是产品感知泄漏，保留；不得做全仓字符串替换或全文输出 scrub。

### 4.2 显式导入、运行快照单次索引与坏包隔离（BR-02）

#### 4.2.1 用户主动导入

新增 preload `extensions.discoverExternalCandidates` / `extensions.importSelectedCandidates`，main 是唯一实现者；启动不调用 discovery/导入/弹窗。入口只在定制中心 `添加 ▾ → 从本机其他工具导入`（支持 Claude Code 与 Codex 外部来源切换，与 `ecosystem-import.ts:40,71` 及评审样张 `#hub-import` 一致）。

```ts
type ExternalCandidateSource = "claude" | "codex"
type ExternalCandidate = {
  candidateId: string // main 存储的不透明 ID；不能是 renderer 自造 path
  source: ExternalCandidateSource
  name: string
  componentCount: number // 非负整数，默认勾选=false（UI 状态，不写入候选）
  alreadyInstalled: boolean // 已在当前作用域安装时 UI 置灰不可重复勾选
}
type DiscoverExternalCandidates = (input: {
  source: ExternalCandidateSource
  scope: { kind: "global" } | { kind: "project"; directory: string }
}) => Promise<{
  candidates: readonly ExternalCandidate[]
}>
type ImportSelectedCandidates = (input: {
  candidateIds: readonly string[]
  scope: { kind: "global" } | { kind: "project"; directory: string }
}) => Promise<
  | { ok: true; packageIds: readonly string[]; revision: number }
  | { ok: false; code: "invalid_candidate" | "source_changed" | "invalid_package" | "io" }
>
```

仅用户请求后读 Claude 插件/外部 MCP；复用 `detectClaudePlugins/detectExternalMcp` 的适配能力，但删除后者的上游配置扫描分支。参数严格解码、去重，空选择返回成功空集合且无重载。不隐式导入 Claude 文件中的秘密；声明的 credentials 进入同一凭据引导。

候选来源（I-05）：Claude Code = 用户级已装插件、`~/.claude.json` 的 MCP、`~/.claude/commands`、`~/.claude/agents`、`~/.claude/skills`；Codex = `~/.codex/config.toml` 中启用的已装插件（内容取自 `~/.codex/plugins/cache`）与 `[mcp_servers.*]`（`enabled = false` 跳过）、`~/.agents/skills`、`~/.codex/skills`。MCP、命令、助手各合成一棵只含该段内容的捕获树，经同一个共享转换器转换，字面凭据转成密钥需求。作用域为项目时另列该项目里的同类来源（`.claude/skills|commands|agents`、`.mcp.json`、`.codex/config.toml`、`.agents/skills`），同名技能项目优先。

批次先解析/准备、复用包准入与 host-code 授权，不额外重复确认；再一个 packages.db 事务提交所有选中包并发布一个 revision，afterCommit 合并一次定向收敛/必要重载。任一准备失败不提交部分列表；返回 source_changed 后保留抽屉选择供刷新，无新增到期限制。凭据引导逐目标复用 §4.3，不把全部已装包设为 busy。

#### 4.2.2 RuntimeSnapshotCache / SnapshotIndex

复用 `ExtensionRuntimeSnapshotV1`（P-08/P-09），新增的是**读取契约**而非第二份安装账本。每进程、每 canonical snapshot 文件一个 cache；main 与 sidecar 各有进程内实例，跨进程不共享 JS Map。公开消费面替代重复 parse 与 nested find：

```ts
type RuntimeSnapshot = import("../../../packages/ui-mac/src/shared/extension-runtime-snapshot").ExtensionRuntimeSnapshotV1
type RuntimePackage = RuntimeSnapshot["packages"][number]
type SnapshotFileIdentity = { dev: bigint; ino: bigint; size: bigint; mtimeNs: bigint }
type SnapshotDiagnostic = {
  code: "snapshot_invalid" | "package_invalid" | "duplicate_identity" | "io"
  packageId?: string // 仅通过格式校验的 ID；绝不输出坏 entry 正文
}
type IndexedSkill = {
  packageKey: string; path: string; directory: string
  entry: Extract<RuntimePackage["entries"][number]["entry"], { kind: "skill" }>
}
type SnapshotIndex = {
  revision: number
  packageByKey: ReadonlyMap<string, RuntimePackage>
  packagesList: readonly RuntimePackage[]
  skillByPath: ReadonlyMap<string, IndexedSkill>
  allSkills: readonly IndexedSkill[]
  allowSet: import("../../../packages/ext/src/package-scope").PackageAllowSetV3
  liveSkillDirs: readonly string[]
  diagnostics: readonly SnapshotDiagnostic[]
}
interface RuntimeSnapshotCache {
  get(root: string): SnapshotIndex | undefined
  subscribe(root: string, changed: (index: SnapshotIndex) => void): () => void
  notify(root: string, revision: number): void
}
```

这些为文档根相对的类型定位，实际共享模块不得反向依赖 ext：`PackageAllowSetV3` 的**现有形状**提升到 shared 原属主的只读类型面，ext 继续消费，不手写第二套判断。key 使用既有 `packageKey(scope, scopeKey, packageId)` 编码，global 的 scopeKey 为账本既有空值，不能把 name 当 key。`skillByPath` 使用规范路径，冲突按下述隔离处理。

读取算法的必要不变量：

- stat 使用 bigint；identity 未变且没有未满足的 revision 通知，直接返回同一个 index 引用，**不 read/parse/validate**。并发读取 single-flight；四个消费者共享唯一目录 watcher，引用计数取消订阅，watch 安装后补查一次，支持原子 rename。
- 读 open 得到的 fd：fstat 前后核对 identity，变动则丢弃本次 bytes 并重读新版本；写方原子发布。缓存身份来自实际读取 fd，不能把 A 的内容标成 B 的 stat。通知只标 dirty，不在每个订阅者各 parse。stat 相同而通知 revision 更高时读一次；若读到旧 revision，保留未满足通知，等下一次 rename/通知重查，不循环 parse 旧字节。
- envelope 只验证 v/revision/数组形状；逐条验证 packages、trust、enabledSkillDirs。坏包跳过并诊断，其余包继续。重复 packageKey 的所有冲突项隔离；包内重复 skill canonical path 同样隔离相关包，不能 last-wins。
- 索引一次 O(P+E+S) 构建；现有 `allInstalledPluginPackages/Skills`、`installedPluginSkill`、allowSet/liveDirs/skillTail 改为索引读取。查 package/skill 是 O(1)，完整枚举仍是 O(S)，不声称枚举 O(1)。所有索引来自同一 revision，一次操作持有同一个 index，不拼两代数据。
- allowSet、liveSkillDirs 必须从**验证成功的包、信任状态与 enabled/!tripped entries**派生，不能盲信 snapshot 的 enabledSkillDirs 把已隔离包重新加入。畸形 trust 不授信；非法 scope 不按 global 处理。
- 畸形 JSON/envelope 或读失败时返回 undefined 并记一次该 identity 的诊断，**运行准入撤掉该 snapshot 提供的能力**；不能继续用旧授权集执行已撤销的包。可保留只供 UI 的上次展示，但不是执行输入。可解码的新 revision 中坏包的旧授权也不得留下。revision 同号但 identity/content 不同按发布违约隔离；低 revision 不覆盖当前已接受代。失败 memo 防止同一坏文件每次工具调用都重解码。

main afterCommit 增加既有 parentPort 的 `codepuppy.runtime-snapshot.changed { revision: number }`，必须在原子文件发布后发送；sidecar 只用自己的 bootstrap root，消息不携模型控制路径。watcher 是丢通知的收敛渠道，不另加轮询选项。

#### 4.2.3 坏包与启动就绪

包结构/入口解析失败只隔离该 packageKey；host-code 运行失败复用 `createHostCodeSupervisor` 现有 attempt、tripped、retry 权威。新增包激活结果汇聚开口：`{packageId,scopeKey,revision,outcome:"loaded"|"failed"|"tripped",code?}`，由 plugin 激活完成/失败的真实事件发布给 main projection。

activation barrier 仅覆盖本地注册与变换；必须在 finally 释放每包 hold。声明式扩展包（MCP/技能/助手/命令/主题）的清单与路径损坏在 `SnapshotIndex` 加载时即同步跳过并记入 `package_invalid` 隔离（0ms 等待）；同进程执行的 host-code 插件继续由 `createHostCodeSupervisor`（`host-code-supervisor.ts:43-50,348-416`）按既有 attempt 计数与 `HOST_CODE_TIMING.startupStall`（60s 僵死检测）负责熔断（标为 `tripped` → `display.state = "startup_isolated"`）并重启干净的 sidecar 代次（HEAD 并无独立于 sidecar 的第二层插件 worker，不虚构未授权的新进程架构）。MCP handshake 仍后台启动（Wave 0 §4.9），工具按需等待自身服务器，不等坏包。未加载包 `loaded=failed/tripped`，应用工作台与其他健康扩展的 readiness 不与 `every package is healthy` 绑定。

### 4.3 扩展状态投影与四阶段安装授权（BR-03）

#### 4.3.1 唯一状态生产者

main 的 hub-view 职责从“每次 HTTP 核验失败→待重载”改为“消费账本、操作、凭据事实、`HostCodeSupervisor` 状态与真实 runtime 事件→唯一版本化投影”。renderer list/detail（含原 `RuntimePluginRow` / `RuntimeQuarantineBanner` 全部收归同一投影渲染，退役独立 `extIpc.hostCode.view()` 状态机）、background-problem-watcher 与 ext `hub_status` 只消费它。组件能力详情继续用 Wave 1 的包能力视图，避免另造工具列表。

```ts
type PackageScopeKey = { packageId: string; scopeKey: string }
type PackageOperation =
  | { kind: "idle" }
  | { kind: "installing" | "activating" | "updating" | "removing" | "reconnecting";
      operationId: string; startedAt: number }
type ExtensionAuth =
  | { kind: "not_required" }
  | { kind: "authenticated"; accountLabel?: string }
  | { kind: "needs_auth" }
  | { kind: "auth_expired"; reason?: string }
  | { kind: "needs_api_key"; missingKeys: readonly { id: string; label: string }[] }
  | { kind: "client_config_error"; code: string; message: string }
type ExtensionConnection =
  | { kind: "not_applicable" }
  | { kind: "connecting" }
  | { kind: "connected"; toolCount: number }
  | { kind: "disconnected"; error?: string; canReconnect: true }
  | { kind: "tripped"; error: string }
type ExtensionReadiness = {
  auth: ExtensionAuth
  connection: ExtensionConnection
  loaded: "not_applicable" | "unknown" | "loaded" | "failed" | "tripped"
}
type ExtensionDisplayAction =
  | "install" | "configure" | "get_api_key" | "authorize" | "reauthorize"
  | "reconnect" | "reset_auth" | "copy_diagnostic" | "retry" | "details"
type ExtensionStatusProjectionV1 = PackageScopeKey & {
  v: 1; revision: number; observedAt: number
  installed: boolean; enabled: boolean
  operation: PackageOperation
  readiness: ExtensionReadiness
  components: readonly (ExtensionReadiness & { componentId: string; kind: import("../../../packages/codepuppy-kernel/src/plugin-package").EntryV2["kind"] })[]
  observation: "current" | "unavailable"
  display: {
    state: "not_installed" | "disabled" | "needs_config" | "needs_auth" | "authorized_disconnected"
      | "enabled" | "connecting" | "startup_isolated" | "error" | "unknown"
    actions: readonly ExtensionDisplayAction[]
  }
}
```

所有时间为 Unix ms，revision/toolCount 是非负安全整数；不允许 `undefined` 作为 union 分支。全局 scopeKey 沿用账本空字符串，项目为既有规范身份键；客户端不能自己从 directory hash 造另一个键。输入严格解码，出参展示允许加字段容错；不在 renderer 再根据 error 子串推导状态。display 的 state/actions 由 main 按下述顺序给出（样张详情行中的「测试连接」对应 `reconnect`，「切换账户」对应 `reauthorize`，「去获取密钥」对应 `get_api_key` 打开包声明的密钥获取主页，「复制诊断码」对应 `copy_diagnostic` 复制脱敏错误码）；所有 message/reason/error 必须经现有秘密遮盖及公开错误投影，不能把 OAuth URL/code、异常 payload 或任意日志原样塞进状态。

**ActivePackageOperations** 是 main 的唯一短期 Map，key=`(targetKey, scopeKey)`（已安装包用 `packageId`，提交 `packages.db` 前的目录/市场/候选安装用正规化 `installRefKey`，落库瞬间原子转绑到 `packageId`），value=非 idle operation；缺项读 idle。`status()` 仍只返回已安装包的 `ExtensionStatusProjectionV1[]`，目录浏览视图额外读取同一 `ActivePackageOperations` 的未落库 `installing` 键以仅让被点击的目录卡片显示「正在安装」。其生产事件只能来自该包真实 mutation 的受理/阶段/终态，含明确用户命令触发的重试；后台 reconnect/probe/reload 与 `HostCodeSupervisor` 代次重启期间对旁观包的 `pending` 均不创建 operation（旁观 host-code 包在换代窗口标 `observation="unavailable"` 并保留上次已知稳态显示，仅 `tripped` 立即投影为 `startup_isolated`）。每个包有自己的序列化 mutation 队列，只有实际开始的请求置 active，重复 requestId 加入同一个结果而不重复安装。

核心不变量：P 的 operation 非 idle，当且仅当 P 自身有用户/agent 发起、已受理且尚未结束的 mutation；Q≠P 不从 P 的任何 reload、snapshot 或 probe 进入 spinner。UI 只有 operation 非 idle 才用动画；connection.connecting、loaded.unknown、observation.unavailable 为静态状态，不触发“正在生效”。

缓存由 `(packageKey, component identity/digest, runtimeGeneration)` 绑定。改 P 只失效 P 的 readiness；对 Q 的 unrelated reload window/probe timeout 不覆盖 last-known-good，标 observation=unavailable。真实 mcp disconnected/needs_auth、tripped、显式 disable/remove、权限撤销是确定性事件，立即更新 Q，不能被缓存挡住。引擎重启后旧连接只作为 unavailable 的上次观测展示，不可当作当前可执行工具事实；执行始终依赖真实 registry。冷启动无观测时 unknown，绝不伪报 enabled。

包有多个组件时，component 状态由同一生产者给出；aggregate 的确定顺序：tripped/failed → client_config_error → needs_api_key → needs_auth/auth_expired → authenticated+disconnected → connecting/unknown → 全部已加载且需要的 MCP connected → enabled。混合包不能“任一个 connected 即 enabled”；toolCount 为实际工具去重计数，不是清单声明数。disabled 先于 readiness 决定展示。无 MCP 为 connection.not_applicable；无凭据为 auth.not_required。auth_expired 与 live needs_auth 优先于 stored credential presence；只有存储有绑定凭据且最近实时状态未拒绝才 authenticated。HTTP 超时本身不等于 auth_expired。

#### 4.3.2 定向收敛与目标标识

```ts
type ExtensionTarget = PackageScopeKey & { componentIds: readonly string[] }
type ExtensionConvergence =
  | { phase: "engine-ready" }
  | { phase: "reload" | "mutation"; targets: readonly ExtensionTarget[] }
```

main 将 ledgerDelta 的 packageId/componentId 一次正规化为 ExtensionTarget；component→owner 映射按 snapshot revision 产生，所有 kind 一致。`applyPackageMcp` 冷启动 engine-ready 才遍历全部适用 MCP；reload/mutation 严格匹配目标包或其组件；空 targets 是 no-op，**不再是广播**。原生来源开关传其真实 owner/条目；不是包的 scope-only reload 可以继续执行，但不能写包 operation/pending。`pendingFor(directory)` 只用于引擎级诊断，不再是卡片状态输入。

托管 MCP 继续 `createManagedMcpConvergence` 按名、逐 Location add/connect；显式层中和仍生效，出网放行集仍在 connect 前热刷新；不重启引擎，不新增强制 Location reload。skill/agent/command 的热生效和 host-code 空闲重启沿 Wave 0，不因统一投影而全部改走 reload。后台 reload 的失败成为目标包静态 error/diagnostic，不能自动开 mutation spinner。

#### 4.3.3 RPC 与四阶段

preload extensions 与 ext hubBridge 共用 main action handlers；sidecar 来件仍走现有受认证 parentPort，renderer IPC 仍校验 sender，不新建 HTTP 代理。新增/调整的共享 RPC：

```ts
type InstallReference =
  | { kind: "catalog"; id: `package:${string}` }
  | { kind: "marketplace"; marketplace: string; plugin: string }
  | { kind: "candidate"; id: string }
type InstallResult =
  | { status: "installed"; packageId: string; scopeKey: string; operationId: string;
      nextAction: "none" | "prompt_api_key" | "prompt_oauth" }
  | { status: "failed"; code: "unknown_entry" | "invalid_package" | "source_changed" | "denied" | "io" }
type PackageActionResult =
  | { ok: true; status: ExtensionStatusProjectionV1 }
  | { ok: false; code: "not_found" | "conflict" | "invalid_input" | "credential_rejected" | "io" }
interface ExtensionOperations {
  install(input: { requestId: string; ref: InstallReference; scope: { kind: "global" } | { kind: "project"; directory: string } }): Promise<InstallResult>
  saveCredentials(input: PackageScopeKey & { values: Readonly<Record<string, string>> }): Promise<PackageActionResult>
  cancelPrerequisite(input: PackageScopeKey & { operationId: string }): Promise<PackageActionResult>
  reconnect(input: PackageScopeKey): Promise<PackageActionResult>
  status(input?: { id?: string; kind?: import("../../../packages/codepuppy-kernel/src/plugin-package").EntryV2["kind"]; directory?: string }): Promise<readonly ExtensionStatusProjectionV1[]>
}
```

`kind` 的 TS 类型为 `import("../../../packages/codepuppy-kernel/src/plugin-package").EntryV2["kind"]`，wire schema 复用同一 enum，id 必须 main 可解析的稳定包 ID/已存 candidate；status 无参列所有当前可见已安装包，id/kind 只筛选、不做安装或 discovery。directory 默认调用 Location，UI 无项目则 Code Puppy 用户工作区。非安装项只由目录浏览返回，不混入“已安装”回答。`codepuppy_hub_status` 入参 `{id?,kind?}` 直接转发此 status，不能 id 必填或因没搜过就拒绝。

| 阶段 | main 的持久边界 / operation | RPC 与 UI |
| --- | --- | --- |
| 1 installing | 解析来源、准入、准备；只有目标包 installing；提交 packages.db 后 installed=true | 卡片“正在安装”；失败清 idle 并保留具体错误，其余包不变化 |
| 2 prerequisite_gate | 提交后立即读 auth；缺凭据即结束 installing，operation=idle，安装已经成功 | 返回 installed + prompt_api_key/prompt_oauth，目标 modal 当场开；none 进入 3。取消不卸载，返回 needs_api_key/needs_auth |
| 3 activating | save 成功或 OAuth 完成后只对目标包 activating；刷新出网与 secret 表后定向连接 | 目标“正在连接工具”；必需多个凭据按包声明依次补齐，不以“API Key 取消”为安装失败 |
| 4 settled | 所有目标结果进入终态即清 operation，不等待其他包，不以 UI 组件卸载作为结束信号 | enabled（实际 N 工具）、authorized_disconnected（重连）、needs_auth/config 或 concrete error |

API Key values 仅接受包声明的 key id，必填非空、加密写入既有 secret resource；renderer 使用 password input，不进 tool 输入/对话。验证 probe 沿真实连接认证，不另定服务未知的测试 URL；credential_rejected 在原 modal 展示经遮盖的原因并保留输入。取消后清输入引用，不写空 key。密钥成功落库而连接失败必须区分“已保存”与“工具未连接”，不得要求重复输入。

OAuth 保留引擎 Integration 持有 token、DCR 与 callback，renderer `authenticateMcp` 使用同一个 server client；main 只管理可公开的 attempt 状态投影，不持有第二回环监听。**零新增 `protocol/src/groups/integration.ts` L3 接管**——复用已接管的 `packages/core/src/mcp/oauth.ts`、既有 `AttemptStatus`（`{ status: "pending" | "complete" | "failed", time, message? }`）与 `ui-mac` main IPC 新增 **OAuth 终态错误归类与客户端配置重置开口**：

```ts
type ConnectorAuthFailure = {
  code: "invalid_client" | "unrecognized_client_id" | "access_denied" | "expired" | "cancelled" | "transport"
  message: string // 脱敏后可展示；不含 callback code/token/client secret
}
// ExtensionOperations 新增：
// resetOAuthClient(input: PackageScopeKey & { componentId?: string }): Promise<PackageActionResult>
```

在已接管的 `packages/core/src/mcp/oauth.ts` 中，当 connect/DCR、token endpoint 或 callback 返回明确终态错误（如 `invalid_client` / `Unrecognized client_id` / `access_denied`）时，立即将 attempt 置为 `status: "failed"`（写入稳定的脱敏错误前缀/编码 `message`，不含任何 code/token/secret）、释放回环监听并通知 main projection 转为 `ConnectorAuthFailure`，绝不盲等 5 分钟超时。`access_denied` 映射为待授权/授权已取消；`invalid_client` / `unrecognized_client_id` 映射为 `client_config_error` 并展示「重置授权配置并重试」与「复制诊断码」。用户点击重置时调用 preload/main IPC `extensions.resetOAuthClient`：main 先调用既有 `integration.oauth.cancel` 终止旧 attempt，再清除该连接器对应 `Credential.Service` 记录中的 `metadata.client`（即 `mcp/oauth.ts:436-442` 持久化的旧 DCR `client_id` / `client_secret` 注册元数据，不清全表、不删其他服务凭据），随后由 renderer 重新发起 `connect` 触发全新客户端注册。服务方若仅在外部浏览器网页内渲染报错而从未向本地回调或协议端点返回任何响应，应用无法读取外部浏览器 DOM；此时保留取消、重新打开浏览器、重置授权配置与折叠粘贴返回地址四项恢复入口（与 `spec.md` `AC-03` 严格一致）。

#### 4.3.4 安装 ID 与前置拒绝归属

ID 解析只由 main `createPluginSources` / ext-ipc 统一 handler 决定：稳定 package:* 按已验证 catalog 解码；marketplace 坐标按适配器标准解析并重新验证；candidateId 按 main 存储查询。不要求本 sidecar 此前 search；未知或来源变化才 unknown_entry/source_changed。agent 输入的字符串由 main 确定类别，不能把任意字符串当路径执行。

新增 `hubBridge.resolveInstallSubject(ref)` 请求/回复 `{ok:true,subject,referenceDigest}` 或结构化失败；subject 是 main 核实的展示事实（名字、scope、本地/市场/目录归属），不是模型自报。policy 在 `execute.before` 决定 facts 后、confirm/hubInstallAsk **之前**保存 `displaySnapshot(facts)`；catch 路径把它作为 `error.metadata.codepuppyDisplay` 放进 `Tool.Error`，经现有 parser 重验后才清理内存。hubInstallAsk 不再同步查 sidecar 搜索缓存抛 unknown entry。字符串安装入口的确定性 marketplace 坐标为 `marketplace:<claude|codex>:<owner>/<repository>#<plugin>`，由 main 解析成结构化 ref；package:* 原样查 catalog，其余已存 ID 查 candidate。坐标不是任意 shell/npm 命令。批准绑定 resolved ref 的 digest，来源变化沿已有准入复核，不跳过助手安装“每次询问”的既有要求。

即使安装被拒绝、确认前失败，`tool-card-model.ts:297-357` 仍以原始注册 identity + verified display 渲染 HubInstallCard；未成功解析的目标可显示“来源待核实”，**不伪造本地来源**，已核实的本地包不再落“位置未知”。

### 4.4 脱敏七点隔离（BR-06）

#### 4.4.1 威胁边界与结果形状

名单文件的读保护 BR-02、工具输出的 registered credentials + 当前可读 plaintext 值遮盖 BR-03、执行程序可使用秘密 BR-04 均不放松。`credentialLayout.fence` 与 `.tables` 分工不变；历史敏感来源只保护不读表。任意解析异常不是把整场 session 设为 hidden 的理由；真正无法安全遮盖的**当前调用**仍按 secrets BR-07 隐藏动态正文，并保留 Wave 0 的可信事实层。

```ts
type SourceExtraction =
  | { kind: "complete"; values: readonly Uint8Array[] }
  | { kind: "fallback"; values: readonly Uint8Array[]; coverage: "complete" | "unknown" }
  | { kind: "unavailable"; code: import("../../../packages/ext/src/secret-diagnostics").UnreadableCode }
  | { kind: "deferred"; code: "SQLITE_BUSY" | "SQLITE_LOCKED" }
type SourceVersionResult = {
  key: string; version: string // 私有内存，绝不进诊断/模型
  extraction: SourceExtraction
}
```

现有 `SecretMaskDiagnostic` 是唯一日志 schema（P-12），扩展 outcome 加 `file-fallback` / `file-deferred`，保持闭集；不含 path/key/version/secret/命令/输入输出/原始错误。memo 内部以 `(key,version,errorCode)` 去重；重启或文件新版本可有新记录，不承诺跨进程永远只有一行。模型只能看到安全诊断摘要。

#### 4.4.2 七个故障面的一致处置

| 点 | 冻结行为与失败边界 |
| --- | --- |
| 1 Effect/worker errno | `readExecutionFile` 在 Effect 层用 Exit/Cause 的结构化失败提取，避免 runPromise 的 FiberFailure 把 errno 包住；沿 util Environment.NotFound→ENOENT、Environment.Failed.cause→code，worker 协议同义。`unreadableCode` 读已解包的 typed cause，保留现有七 errno；多个 Cause 中存在非 unavailable/defect 不可一律降为 ENOENT。未知缺陷仍是 UNKNOWN 并只影响本调用。禁止匹配 error.message 猜 errno，禁止导入 main 私有协议模块到 ext。 |
| 2 元数据/二进制 | ProtectedFiles 的 wildcard credential 规则排除 `.DS_Store`、Thumbs.db、desktop.ini、已确认 socket/lock 元数据；只扫描 regular file，socket/device 不读取；不能笼统排除所有无扩展文件或整个 Keychains。private-key 非 UTF-8 非空值保留 raw bytes，不 fatal decode；UTF-8 PEM 保留整份与各非 header 行；encrypted-store 沿 raw bytes 规则。BR-02 中真正 key/store 路径的读保护不因 collector 跳过而移除。 |
| 3 浏览器/SQLite | 浏览器 `Cookies`、`Login Data` 与 Firefox `key4.db`（`codepuppy-protected-files.ts` 中 `firefox-keys`）SQLite 库统一从**每工具事件 plaintext collector** 移出，read-tool 路径保护完整保留。gcloud 两库保留采集；250ms 后 BUSY/LOCKED→deferred，保留以前值、记录一次该版本诊断并继续其他文件，不让 scan() reject 全部。不能以 stale 值宣称当前数据库全覆盖；依赖该未知源的输出边界见下文。 |
| 4 每文件容错解析 | git-credentials 先跳空行/# 注释；合法 URL 解码密码，非 URL 走 embeddedFields 提取 URL/Password/query 的秘密片段，不让 new URL 终止全文件。netrc 忽略 port/protocol/force 等非秘密 token，password/account 等凭据字段仍按已有名单，保留宏/注释文法。INI/.npmrc 跳过无 = 的裸 flag 与 // 注释，但 `//registry/:_authToken=...` 是有效赋值，必须先判赋值再判注释。YAML/TOML staticDocument 失败后（如 `~/.kube/config` 含 YAML anchor/tag 或复杂方言），对该文件 UTF-8 全文运行**词元超集凭据扫描器（token-superset credential scanner）**：提取全部单双引号字符串、`:` / `=` 后的标量与缩进多行块以及 `embeddedFields` 片段，过滤掉 `isPublicValue` 后沿 `credentialUnits` 生成原始、解码与逐行遮盖单元，此时覆盖完备度为 `coverage: "complete"`（仅当文件本身无法按字节/文本完整读取时才非 complete），记一条 PARSE `file-fallback` 诊断。 |
| 5 版本 memo | 无论完整、fallback、unavailable 或 deferred，均记录结果，不仅成功路径记录。source key 沿 dev/ino/profile/format，version 沿 size/mtimeNs（SQLite 含 WAL/SHM）；该版本不重新结构解析、不反复抛同一错误。新版本重新采集；retained 的旧值仍作附加保护。SQLite deferred 允许下个 tool/turn 边界重新打开（锁状态可变而 stat 不变），同版本不重复诊断；不能永久负缓存一个忙库。 |
| 6 Location reload | begin 在第一次 await **之前**预留 call token、增加引用；refresh/capture/result/error 均持有该 token 的 Location-generation 资源；closing 仅禁止新 call，旧 call 可完成，最后一个 terminal/dispose 才清 files/capture/spool。begin 失败也在 finally 释放引用，不留死引用。soft reload 沿 Wave 0 等 idle 且尊重引用排空；新 Location 不接管旧 call 的 result。强制退出只扣留受影响输出并清资源，不把 released 检查删掉或使用新代空值遮盖旧调用。 |
| 7 refresh 合并 | 同一 turn/边界版本的纯内存安全工具共用 refresh single-flight 与结果，progress 不做全根 stat；每次输出仍用 files.values + **当时最新** codepuppyCredentialValues 再 mask。shell/write/未知插件/外部 MCP 在 begin 和 terminal 刷新，实时 progress 沿安全流边界处理；任何盘写可能或新 credential revision 使缓存失效。不以固定 TTL 跳过未知工具的刷新。 |

**只读工具不是按名字授信**：使用已验证的第一方 ToolIdentity/工厂能力属性；`codepuppy_hub_status`、`codepuppy_access`、`codepuppy_diagnostics` 是纯状态读取。`codepuppy_hub_search` 会由 main 更新验签目录缓存（P-11 所在 hub-tools 注释），只能标为 `managed-catalog`：该写入不改变 protected sources，若调用路径新增可控文件写入，必须重新归为 may-mutate-disk。第三方同名工具无豁免。共享 refresh 以 Location generation + turn boundary + collection epoch 标识，活跃凭据表永远不从该 memo 读取旧值。

#### 4.4.3 不把“可用性改善”写成安全漏洞

浏览器的“全部加密”前提不成立：本仓 `schema/src/codepuppy-protected-files.ts:155-157` 的 CredentialFields 对 cookie 有明文 value 字段，Firefox cookies / `key4.db` 也不能笼统宣称 OS Keychain 加密。这里将浏览器 SQLite 库（`Cookies` / `Login Data` / `key4.db`）移出 collector 是 #1994 的明确范围决定（已在 `spec.md`「用户会碰到的限制」与「待决」中提请 owner 确认），**不是**数据库所有内容加密的技术结论。其 read-tool 保护不变；对于未登记、由应用解密后输出的值，仍按 secrets BR-03 v2 的明确排除处理。

由于 YAML/TOML 的 fallback 采用全文**词元超集扫描**（提取该 UTF-8 文本中一切非公开的键值标量、引号字面量、缩进多行块与内嵌凭据片段，宁可多遮盖该受保护配置文件中的非秘密长标量也不漏掉任何锚点/标签包裹的秘密值），其覆盖度恒为 `coverage: "complete"`——**异构 YAML 语法（如复杂 `~/.kube/config`）绝不会降为 `unknown` 更不会隐藏 `echo A` 等普通 shell 输出**！唯一会产生未覆盖窗口的情形是 `gcloud` SQLite 库正处于超过 250ms 的活跃写锁（`kind: "deferred"`）：

当前调用若正处于 `gcloud` SQLite 活跃写锁（`deferred`）期间，纯安全状态/目录工具（`codepuppy_hub_status`、`codepuppy_hub_search`、`codepuppy_access`、`codepuppy_diagnostics`）不依赖磁盘秘密故正常返回；通用 `shell` / 未知插件因无法排除正并发导出该忙库的新写入秘密，仅在该活跃锁窗口内按单次调用保守隐藏动态正文，下一轮锁释放后立即恢复完整采集与正常输出，绝不传播为会话级隐藏。

### 4.5 三键权限、持久范围与网络操作租约（BR-04）

#### 4.5.1 决策与持久范围

```ts
type ApprovalDecision = "deny" | "allow_once" | "allow_always"
type ApprovalScope =
  | { kind: "project"; projectID: string; workspaceKey: string }
  | { kind: "user"; workspaceKey: "user-global" }
type ApprovalReply = {
  requestID: string; decision: ApprovalDecision
  persisted: boolean
  persistenceError?: "io"
}
```

renderer 的 PermissionWatcher 接收当前 projectID + directoryContext；这是显示上下文，最终 scope 由 main/ext 根据请求真实 Location 决定，不能由当前切换后的路由决定。真实项目持久到现有项目 partition；无项目（含默认用户工作区）fallback user-global partition；account 隔离继续由既有策略存储实现。删掉 `canAlways` 的人工 projectID 必填条件，但不放松 verified facts 与 `every-time` 判定；后者只渲染 deny/allow_once，wire 对 allow_always 返回 conflict。

三键同名语义：deny 拒绝这次，不新增永久 deny；allow_once 只授本调用/操作；allow_always 先持久化再以普通一次放行结束待答。在 `packages/ui-mac/src/shared/tool-policy-wire.ts` 中冻结双作用域 `ToolPolicyApi` 契约：读写均显式携带 `scope: { kind: "user" } | { kind: "project"; directory: string }`（同时保留 `CodePuppySettingsTools` 在 `extension-detail.tsx:122,338` 中的单扩展嵌入筛选兼容）；目录、命令与能力类持久规则使用 Permission V2 `{ action, resource, effect }` 结构持久化在 main 围栏管理的文件 `<userData>/state/policy/capability-rules.json`（按 `account × ApprovalScope` 分区，绝不写入引擎 SQLite 数据库从而继续满足不变量 `I-13`），并只读投影至 `@codepuppy/ext` 的 `permission.hook("evaluate")` 与「设置 → 工具与网络」页面。优先级固定为：`managed-deny > every-time > project > user-global > default`（用户全局 allow 绝不越过项目或托管 deny）。注意：本决定将 `docs/architecture/codepuppy-authority-registry.json`（`:944-956`）中的 `permission-session-grant` 从“会话内授权”升级为“main 围栏外置双作用域持久授权（引擎 DB 仍零持久授权）”，实施时须随 owner 批准原话同步更新该登记册条目与对应断言。撤销后立即失效当前可复用授权，已完成操作不追溯。`directory-write-approval` 保留真实 requestFingerprint、decisionID 和 macOS native grant，使用同一决策枚举映射 existing once/always；原生授权成功但持久化失败必须报告失败边界，不声称能撤销 OS 已给出的权限。

持久写失败返回 `persisted:false,persistenceError:"io"`，按现有一次允许继续当前操作并原位提示未保存；不得 UI 写“始终允许已生效”。设置页与审批都订阅同一 revision，撤销调用同一 owner。无项目时持久规则不能全局授予另一个账号。

#### 4.5.2 网络 allow_once 是操作租约

沿现有 main `createNetworkEgressApproval` 扩展，不另建审批机；保留 Wave 1 window/session 观看者、模态豁免和拒绝分态。新 wire 使用 ApprovalDecision，旧 allow-session/allow-persist 不双轨。

```ts
type NetworkOperationRef =
  | { kind: "connector"; generation: number; directory: string; server: string; attemptOrInstance: string }
  | { kind: "unattributed-destination"; generation: number; host: string; port: number }
type NetworkLease = {
  leaseId: string; operation: NetworkOperationRef
  destination: { host: string; port: number }
  grantedAt: number
}
// NetworkEgressApi.settings() 的 available:true 分支增加 leases: readonly NetworkLease[]。
// revoke 改为互斥联合：{site: SiteKey} | {leaseId: string}，复用原 Result / revision 语义。
```

lease 匹配 `(operation, destination)`，不是单 TCP 次数，也不是跨重启持久域规则：
1. **带连接器归因标记的流量（`kind: "connector"`）**：当本地代理收到 `beginConnectorEgressAttempt` 注入的已验证 `Proxy-Authorization` 标记时，将该连接器的并发 HTTPS/SSE 握手与连接归入同一 `(generation, directory, server, attemptOrInstance)` 租约（标记**仅选择操作归组上下文，绝不自行产生放行权限**，仍须经用户点击批准或既有站点规则命中；标记不进模型/日志、不转发上游）。握手成功后租约转交该已连接连接器实例持有，直到连接断开、sidecar 代次结束或用户在设置页撤销；之后新的显式重连视为新操作。
2. **无连接器归因标记的 sidecar 出网流量（`kind: "unattributed-destination"`）**：因引擎原生 HTTP/SSE、`webfetch` 与 `shell` 子进程走环境变量 `HTTP(S)_PROXY` 时不携带逐次工具 `invocationID` 代理头，不虚构无法落地的逐工具代理标记，而是按 `(generation, host, port)` 建立本代次目标租约——同一请求并发建连不再连弹，租约在所属活动连接保持及该 sidecar `generation` 存活期间有效，可随时在「设置 → 工具与网络」的「本次运行」项中一键移除，且在 sidecar 换代或应用退出时自动销毁。撤销时先删 grant，再主动中断该租约持有的活动 tunnel/握手，使后续连接立即重新受控（不关闭由其他规则授权的连接）。

allow_always 将 canonical SiteKey 写到 `<userData>/state/egress/sites.json`，继续采用现有站点规则的用户全局范围（工具/目录/命令规则按项目/用户全局区分，联网站点跨项目共享），不虚构项目级 network store。域授权与精确 `host:port` 临时 lease 不混用。settings 列出 persistent sites、active leases 及既有 passes；临时项可见可撤，任何写操作都发布 settings revision。目标非公网/硬性 deny 仍按原代理裁决，不因 lease 绕过。

卡片几何：宽 `min(440px, viewport - 2*现有边距)`、`box-sizing: border-box`；目标芯片 `min-width: 0`、`overflow-wrap: anywhere`；footer `display: flex`、`justify-content: flex-end`——在标准 `440px` 卡片宽度下，按 owner 2026-12-07 裁定从左到右排列为 `拒绝 / 允许一次 / 始终允许`（`拒绝` 为 `ghost`，中间 `允许一次` 为 `primary` + `autofocus` 安全默认，右侧 `始终允许` 为 `secondary` 显式持久授权），三个紧凑按钮稳定单行排布不换行（与 `verify-render.mjs` 实测断言一致），仅在 `<360px` 极端窄视口下由 `flex-wrap: wrap` 安全兜底防横向越界。只画三键（every-time 两键）与风险/来源标签；删“记住范围/找不到当前项目”等说明小字，不增加二次确认。

### 4.6 收件箱单下拉与安全插队（BR-05）

持久 `SessionInbox` 是唯一权威，继续继承 Wave 0 messageID 幂等发送与事件对账，不引入第二队列。在 `renderer/services/engine-events.ts`（`:318-338`）补齐 `session.inbox.*` 事件转发至 `sync.on` → `createInboxQueue.apply()`，使状态变更实时推送到排队条。UI `QueuedInput` 增 `delivery: "queue" | "steer"`；取值直接来自 inbox，省略值只在原生 prompt 默认处按既有 queue 处理，渲染层不擅自猜档。

```ts
type QueuedInput = { id: string; text: string; delivery: "queue" | "steer" }
// 现有 engine client 的原生调用，附当前真实 Session/Location，复用已建立鉴权：
// api.session.inbox.update({sessionID, inboxID:id, delivery:"steer"})
// api.session.interrupt({sessionID, resume:true})
// api.session.inbox.cancel({sessionID, inboxID:id})
```

- **立即发送（含幂等重试）**：若当前项 `delivery` 已为 `"steer"`（例如前一次 `update` 已成功但 `interrupt` 网络丢失后用户重试），则跳过 `inbox.update` 直接调用 `interrupt({ sessionID, resume: true })`；否则先 `await inbox.update({ delivery: "steer" })`（若返回 409 且对账发现服务端该项已处 `"steer"` 同样继续执行 `interrupt`；若已 `delivered` / `cancelled` 则刷新列表不再 `interrupt`），更新成功后行状态即时显示「正在插入」，待收到 `delivered` 事件才移行。`interrupt(resume: true)` 令当前流在安全边界切入消费该条 `steer`，其余 `queue` 保持原序、不新造 prompt messageID。
- **退回编辑**：仅成功 cancel 后取回存于该条的原文；将其与**cancel 完成时**主 composer 的最新草稿以 `draft ? draft + "\n" + text : text` 合并，并 focus。不能在 await 前截取草稿覆盖用户新输入。cancel 与 runner promotion 的事务互斥由 core 负责；已送达的失败不复制回编辑框。附件/parts 不在本期文字菜单中做行内编辑或重新生成持久输入，原生入箱内容不改变。
- **移除**：只 cancel 该条；失败保留并刷新，不按 UI 乐观删除假装已取消。clear 沿原有逐条 cancel，>=2 条才显示“清空”，部分失败留项。

菜单使用既有 DropdownMenu + IconButton“操作”，每行唯一 `⋯`，常显且可键盘焦点，Enter/Space 打开、方向键移动、Esc 关闭后还焦触发器。行上不再有 hover-only 三图标或排队说明标题，占位文案“继续输入…”。当前在途动作只禁用本条重复点击，不阻塞其他行/草稿。

### 4.7 有界滚动与无标题全幅文档预览（BR-07）

**外壳几何沿 Wave 3**：48px/248px 基线、可调左栏有效宽、单份右栏宽、页面在 shell 文档流、顶层 viewport 不滚。修的是从 flex/grid 父到真实滚动体之间的高度链，不把所有祖先都改 overflow:auto。

- 每个侧栏 outer、mode host、page、sheet flex 中间层均 min-height:0 / min-width:0；标题/页签/底栏 flex:none；真正列表或设置内容体 flex:1 / overflow-y:auto。`.cs-body` 是三种侧栏共用内容滚动体；`.page` 在 PageScaffold 模式给页面内容滚动，内有独立滚动列表的 extensions/automations 继续由原列表唯一滚动；`.ui-sheet-b` 加 min-height:0/overflow-y:auto。避免双滚动和 footer 跟着滚走。
- 文件面板（`files-panel.tsx:147`）将原先 `64px` 双行 `DirectoryRow` 替换为紧凑 `32px` `Tree` 行（`.ui-filelist`，支持 `ArrowUp` / `ArrowDown` 游走 `tabindex` 键盘焦点，单层垂直 padding 不叠加，右侧等宽字节列）；不新增密度设置。
- full-height rail shell 持有连续 border-left（现有 divider token）；tab bar 与预览/native slot 都在边框内。native bounds 从 content box 内沿量取，不能覆盖 1px border，不能把边框挂在某个可卸载 viewer 上。

只保留右栏 tab bar 的文件身份；document content 移除 `HistoryNav` 行、重复 `FileViewerView` 文件名头与 `NativeDocument` `ZoomBar`。`Tabs` 组件头部新增右侧 trailing action slot，在预览页签激活时挂载唯一 `⋯` `DropdownMenu`，通过 `PreviewStore` 注册的活动查看器动作句柄保留完整既有能力（不占用全局 `⌘[` / `⌘]` 快捷键，不新增常驻按钮行）：① `上一个文件 / 下一个文件`（消费预览历史栈）；② `适合宽度 / 原始大小 / 缩小 / 放大`（消费 `RailPreviewZoom`）；③ `快速查看`、`保存到…`、`在访达中显示`、`用默认应用打开`；④ 按格式条件显现的专属项（HTML 的 `在独立窗口打开`、Markdown 的 `源码 / 预览` 切换）。首页与会话页共用同一 `PreviewStore` 与 `NativeDocument`。

```ts
// 继续消费 shared/native-view.ts 的 NativeCssBounds 与 shared/file-viewer.ts 的 RailPreviewZoom。
// 默认 zoom = {kind:"fit-width"}；bounds 取 tab bar 下沿至 rail 内底边。
type PreviewContentGeometry = import("../../../packages/ui-mac/src/shared/native-view").NativeCssBounds
// NativeSlot → claimNativeView(...).update(bounds) → nativeView.place；main 是 native view 几何写者。
```

预览容器（含 `.a-fv-root`，改掉原 `file-viewer.css:49-53` 的 `position: absolute; inset: 0`）统一进入正常 flex 文档流：`flex: 1; min-height: 0; min-width: 0; width: 100%`。`NativeSlot` 同时通过 `ResizeObserver`（观察自身与外层 shell 主工作区容器）及 `window` resize / 左栏折叠宽度信号触发位置重算，确保用户折叠或拖拽左栏导致右栏横坐标 `rect.left` 平移（即使 `NativeSlot` 自身宽高未变）时，底层 `WebContentsView` 也在同一动画帧同步贴合，绝不滞留旧坐标或遮盖竖向蓝线。隐藏/零尺寸先 release claim，尺寸恢复后重新 claim。NativeDocument 自己的状态替换/渐进 PDF 切换继续沿既有 generation/previewId 校验。

| 格式 | 默认适宽与内部滚动属主 |
| --- | --- |
| 图片/SVG | DOM viewport 占满 slot；图片 width:100%、height:auto、object-fit:contain，超高 viewport 内滚，受净化/字节读取规则约束 |
| HTML | 隔离 native WebContentsView 占 content rect；页面 viewport 跟随，内部滚动；不将用户 HTML 注入 renderer |
| DOCX | 原有 Office native/画布 fallback；fit-width 沿页面宽与容器宽计算 CSS zoom，参与布局；在 view 内滚至末页 |
| PDF | 继承 Wave 3 §4.6 已实测 Chromium viewport fit-to-width 接口与阅读位置保持；去工具条不重新 load，不退回第一页 |
| PPTX | 继承 Wave 2 双引擎渐进切换和其缺项/失败 fallback；ResizeObserver 的既有 fitScale 顺序仍有效；view 内翻页，切换不改变 slot bounds |
| XLSX | view/画布铺满 slot；sheet 的横纵滚动在 viewer 内，适宽指容器不截断，不把整张巨大表缩成不可读图片 |

手动缩放仍复用现有 RailPreviewZoom/校验 steps；本期只移除冗余行，并未撤销其可调用能力。6 格式共享几何生命周期，不要求同一格式解析器；保持 `Tabs.fill`，不引入 position:fixed 页面根或新 Portal。

### 4.8 接缝总表：已有能力与明确开口

此表是能力映射，不是实施文件清单。除下列新增开口外，本文没有假定可调用的隐藏 binding。

| 能力 / 消费方 | HEAD 可合法使用的符号 | 决定的开口及属主 |
| --- | --- | --- |
| hosted 配置源与项目 gate | core `config/codepuppy-isolation.ts:5 codepuppyIsolation`、`config/discovery.ts:60 discover`（已接管）；ext `plugin.ts:444-458,645-662` | §4.1.1 `ConfigDiscovery` 屏蔽上游路径，`.codepuppy` 保持 `ext` 唯一属主 |
| 模型工具会话/工作树/模型/资源 | core `tool.ts:30-37 ToolEditor`；ext `tool.transform`、`session.hook`、`command.transform`、`policy/identity.ts` | §4.1.2 在 `@codepuppy/ext` L0 重注册至 `codepuppy` namespace 并登记 `HOST_TOOLS`（零新增 L3 接管） |
| raw skill suppression | main `codepuppy-config-injection.ts:129 UPSTREAM_ONLY_PLUGINS`；ext `plugin.ts:686 skillTail`；core `mcp/skills.ts:67` | §4.1.1 三来源白名单（含 `ADR-054` `skill://mcp-*`）+ §4.1.4 闭集登记 |
| 诊断技能数据 | main app/runtime 状态与 ext `secret-diagnostics.ts:27 SecretMaskDiagnostic`、`hub-tools.ts TIER_READ_ONLY_RESOURCES` | §4.1.3 extensions.diagnostics / `codepuppy_diagnostics` 只读免弹窗摘要 |
| 外部候选与批次安装 | main `ecosystem-import.ts:40,71,178,192`、`packages-store/index.ts:98 transaction` | §4.2.1 `claude \| codex` 候选发现与单事务批次导入 |
| snapshot/index/subscribers | shared `extension-runtime-snapshot-read.ts:16 readRuntimeSnapshot,31 watchRuntimeSnapshot`、main `packages-store/snapshot.ts:60 writeRuntimeSnapshot` | §4.2.2 RuntimeSnapshotCache/索引/通知，shared 只读，main 只写 |
| 包熔断/activation | main `host-code-supervisor.ts:43 createHostCodeSupervisor`、core `plugin.ts:278 awaitActivation` | §4.2.3 声明式坏包同步跳过 + host-code 复用既有 supervisor 熔断并收归单一投影 |
| 定向 MCP | main `package-mcp-activation.ts:73 createManagedMcpConvergence`、`ext-ipc.ts:254 applyPackageMcp`、`reload-coordinator.ts:59 ledgerDelta` | §4.3.2 ExtensionTarget/phase 严格过滤；不另建 MCP 生命周期 |
| 公共状态 | main `hub-view.ts:353 compute`、`package-mcp-oauth.ts:53`、`host-code-supervisor.ts:384` | §4.3.1 ActivePackageOperations（含落库前 installRefKey）+ ExtensionStatusProjectionV1，退役 `RuntimePluginRow` 平行状态源 |
| OAuth | renderer `engine-mcp-signin.ts:106 authenticateMcp`；已接管 core `mcp/oauth.ts:436` + main IPC | §4.3.3 结构化终态错误 + `extensions.resetOAuthClient` 清理 `metadata.client`（零 `protocol` L3 接管） |
| 安装 ref/拒绝 snapshot | main `plugin-sources.ts:83 createPluginSources`，ext `policy/index.ts:598-627` 的 decision/display/refused | §4.3.4 main resolveInstallSubject 与前置 Tool.Error metadata；消除本地记忆依赖 |
| 秘密提取/生命周期 | ext `execution.ts:36 readExecutionFile`、`secret-values.ts:128 credentialValues`、`secret-files.ts:257 refresh`、`secret-mask.ts:84-89` 排空 | §4.4 SourceExtraction/YAML 词元超集 complete fallback/浏览器三库排除/引用保活 |
| 工具持久审批 | shared `tool-policy-wire.ts`；main `<userData>/state/policy/capability-rules.json`、`directory-write-approval.ts:12`；ext `permission.hook` | §4.5.1 双作用域 `ToolPolicyApi` + main 围栏外置 V2 capability 规则（保持引擎 DB `I-13`） |
| network 临时授权 | main `network-egress-approval.ts:20 createNetworkEgressApproval`、`connector-egress-attribution.ts:13 beginConnectorEgressAttempt` | §4.5.2 `connector` 归因租约 + `unattributed-destination` 同代次目标租约 |
| queue/steer/withdraw | renderer `engine-events.ts:318`、`inbox-queue.ts:21,55`；core `session/execution.ts:151 interrupt` | §4.6 `session.inbox.*` 事件转发、幂等 steer 重试与撤回时最新草稿合并 |
| 预览/几何 | renderer `preview-pane.tsx:98`、`files-panel.tsx:147`、`file-viewer.css:49`、`native-slot.tsx:17-30`、`Tabs` trailing slot | §4.7 32px 文件树、`⋯` 完整条件菜单、`.a-fv-root` flex 流及左栏平移坐标跟踪 |

## 5. 数据与失败

- **包事务**：准备文件/secret 暂存沿既有 PackagesStore，数据库提交是 installed 真相；snapshot/显式层/通知是 afterCommit 投影。发布失败不把已提交包报成“从未安装”，记录 io 与可重试收敛；已存在的事务恢复继续由其 owner 处理。本期不新建数据库迁移、兼容版本或第二恢复日志。
- **安装/授权解耦**：Stage 2 cancel、OAuth deny、API key 无效都不撤销已经提交的安装。operationId + packageKey 绑定目标，迟到的旧操作事件不能清掉新操作；同 revision 的 UI/agent 看到同一 projection。状态不可用不递归触发 install/reload。
- **快照权限**：原子发布后通知，消费者确认读到新 revision 再切索引；坏包/坏 trust 只撤相关能力，坏 envelope 撤本 snapshot 的执行准入，不能拿 last-known-good 授权对抗卸载/撤销。UI 稳态缓存仅是展示事实，绝不是 executable authority。
- **OAuth**：终态失败即释放 attempt；user cancel 与 callback complete 竞争由原 integration 的 attempt ID 决定一次。reset 不删除别的连接、不重置全部 OAuth；原 secret resource/credential table 是唯一凭据存储。
- **权限**：持久写与内存生效/通知按原存储串行化，撤销先撤内存、再写盘；失败返回 io 并保留可见的未保存状态。网络 lease 从不写 sites.json，app/sidecar generation 结束即销毁；持久 domain 与 temporary exact destination 不相互冒充。
- **脱敏**：值提取结果与 diagnostics 分离，任何文件出错不 reject 整轮其他文件采集；未知 coverage 不能传播成 session-wide hidden 标志。credential table 热值始终加入遮盖；安全 mask/serialize 本身失败仍隐藏当前调用动态正文。result/error 与 begin token 必须一对一排空，不能先 dispose 再“重试旧调用”。
- **收件箱**：update/cancel 的原生事务与 runner promotion 决定胜负；不在 renderer 复制持久消息，失败不退回重发造成重复。已有草稿在撤回完成时原子合并。

## 6. 架构落点

按 [modules.md](../../architecture/modules.md) 的已有模块边界落位，不增顶层目录/包，不在本设计提交修改代码或模块地图。

| 模块 | 本次责任 | 允许依赖 / 复用权威 |
| --- | --- | --- |
| Schema / codepuppy-kernel | 已有身份、ProtectedFiles、包文法等纯契约 | 不依赖 core/server/main；字段名单和 canonical identity 不重复定义 |
| Core（仅已接管文件） | `config/discovery.ts` 上游配置源屏蔽、`mcp/oauth.ts` 终态错误与客户端元数据重置、`plugin.ts` 激活围栏 | 严守 `ADR-029`：**零新增 L3 上游接管文件**；不触碰未接管的 `core/src/tool/plugin/*.ts` 或 `core/src/integration.ts`，不 import ui-mac/Electron |
| Protocol / Server / Client | 复用既有 `AttemptStatus`、`SessionInbox`、`Session.interrupt` 原生契约与现有客户端 | **零 `packages/protocol` 修改、零生成客户端重编**；客户端 OAuth 重置走 `ui-mac` main IPC |
| ui-mac main | packages.db、操作账本/状态投影、候选安装、secret 写者、network lease 与 native preview bounds | UI/ext 经合法 IPC/parentPort；沿 EndpointRouter/MainCloudHttpClient，不散落平台 fetch |
| ui-mac shared/preload | 可纯导入的 snapshot/index/status/permission wire、严格请求解码 | 无 main 私有运行时依赖；共享读取不打开数据库；preload 只暴露声明能力 |
| ext | skill 来源/权限与秘密遮盖、hub 工具、snapshot 消费 | 用 plugin/util/shared 合法面；不 import main 私有模块，不读 packages.db，不另建安装解析器 |
| renderer | 四处同源状态、modal/三键/菜单/滚动/预览 slot | 单 EngineServer 客户端/事件流与 ADR-057 组件，不改为上游 UI 或新 client |

K1 权限档位唯一权威不变；本期只修持久 scope 的合法输入与 evaluator 消费，不另写档位名单。K2 改善点是统一状态投影、缓存索引与来源准入；constraints 中现存 managed 路径重述由同一 bootstrap authority 收敛，其他历史偏离不趁机清理。没有必要例外。

L 安全边界：不可信模型/插件/网页不能自报 provenance、令牌状态、operationId 或 network grant；安装审批/凭据/用户决定都由现有 owner 核实。快照只含引用，summary 不能带值。main 的展示缓存不能越过执行权限撤销，权限租约也不能越过硬性围栏。

被否决的替代：只禁 opencode.tools 会丢执行能力；只替换说明文本不能改注册身份；直接 editor.update namespace 被现有接口禁止；全量重连加更短 spinner 延迟不能修复旁观者不变量；多处 UI 自行猜 auth 不满足四处一致；snapshot 全体验证/每消费者 watcher 继续放大一个坏包影响；捕获所有异常后无条件放原文会漏真实秘密；强制 reload 规避 Location 排空会切断活动会话；为消除三行头新写预览引擎违背已落地唯一预览权威。

## 8. 跨仓与属主拆分决定

| 产出方 | 产出与覆盖 | 消费契约 | 开工依赖 | 集成/验收依赖 |
| --- | --- | --- | --- | --- |
| impharaon/alpha-code | §4.1 注册/感知面、原生状态/诊断、其余跨层契约；AC-01..07 | 本文与 spec v1；既有 ADR-004/005、Wave 0–3 | 本地授权的设计输入；不依赖 Tier 2 正文先完成才可实现端口 | 发版必须钉住与实际工具注册匹配的技能种子 |
| impharaon/codepuppy-plugins，core-skills 属主 | §4.1.3 四既有技能 + 新 diagnostics，更新第一方 agent 的 V2 权限；AC-01 | tools.codepuppy.* 实际注册、hub_status/diagnostics schema、统一 auth/connection 词义 | 本文接口决定可供并行编写；真实工具名/schema 在集成时对齐 | Tier 2 先合入，再前移 alpha-code seed pin；不先禁 raw skill 后发一个能力缺失的版本 |

alpha-work ADR-004/005 已有权威，此次不变更平台/官网契约或另立跨仓 ADR。单仓 main/preload/ext/core 的先后由实施计划决定，不在此拆成任务。

## 9. 回滚

不适用：本次只提交设计与 canonical runbook，不改用户数据、不做数据迁移。未来实现为当前契约直接收敛，不建立旧配置导入、旧 namespace 双读或兼容期。已落地事务恢复与预览 fallback 属于原 owner 的运行语义，不扩展为本期回滚项目。

## 10. 裁决与审查结论

### 10.1 送审前与 R1 吸收后的核心设计决定

| 决定 | 依据与适用范围 |
| --- | --- |
| `opencode.skill` 禁用 + 三来源白名单（含 `ADR-054` `skill://mcp-*`）；实用工具在 `@codepuppy/ext` L0 `tool.transform` 重归口并登记 `HOST_TOOLS` | P-01..06、R1-G1；遵循 `ADR-029` 零新增 L3 接管，不丢 6 项管理工具、2 项资源工具及本机产物/定时工具 |
| 闭集登记覆盖 plugin/skill/namespace/内置命令模板/内置助手提示/OAuth clientInfo 的 ID 与内容指纹 | P-01/P-02、R1-G7；阻断未知 builtin，也阻断同 ID 的 SystemPart 或命令模板文案回流 |
| operation 只从明确逐包 mutation 产生（含落库前 `installRefKey`），`HostCodeSupervisor` 收归同一投影并退役 `RuntimePluginRow` 平行状态源 | P-10/P-11、§2.2 A–E、R1-G2；彻底终结普通扩展与 host-code 插件两类旁观转圈 |
| 单次 index、声明式坏包 0ms 跳过隔离、host-code 既有 supervisor 僵死熔断与 authority-fail-closed | P-08/P-09、R1-G9；展示稳态缓存不等同保留已撤销的执行授权 |
| 阶段 2 停止转圈落为静态 `待配置`/`待授权`；OAuth 错误与客户端重置复用已接管 `mcp/oauth.ts` + main IPC（零 protocol L3 接管） | spec 体验约定 2、P-10、R1-G5；统一四消费者，实时 auth 拒绝优先于 credential presence |
| 权限双作用域：联网站点 `始终允许` 维持用户全局，工具/目录/命令 `始终允许` 走外置 `capability-rules.json` 双作用域（保持引擎 DB `I-13`）；网络 `allow_once` 区分连接器归因租约与同代次目标租约 | BR-04、P-15/P-16、R1-G3/G4 |
| 七点脱敏隔离：浏览器三库（含 `key4.db`）移出每事件扫描；YAML/TOML 采用全文词元超集 `complete` 提取，仅 `gcloud` SQLite 活跃写锁 >250ms 期间单次保守遮蔽通用 shell | secrets BR-03/07、P-12..14、R1-G6；`echo A` 与扩展目录查询绝不因 YAML 语法或浏览器锁被连坐隐藏 |
| 排队与预览收敛：补齐 `engine-events.ts` `session.inbox.*` 转发与幂等 `steer` 重试；文件列表改 32px `Tree`，页签栏 `⋯` 承载完整条件菜单，`.a-fv-root` 回 flex 流，`NativeSlot` 跟踪左栏平移 | spec 体验约定 1/4、P-17/P-18、R1-G8/G9 |

### 10.2 输入缺口与待 owner 确认边界

| 项 | 状态、证据、所需输入或边界 |
| --- | --- |
| Spec / frames 联合批准与权威登记确认 | **已于 2026-12-07 获 owner「整套方案批准」正式确认**。owner 同步裁定审批三键顺序为 `拒绝 \| 允许一次 \| 始终允许`、确认预览页签栏 `⋯` 菜单交互满意，并批准退役项目对 `.opencode/` 与 `.claude/skills` 的隐式挂载（更新 `ADR-049` / `project-opencode-config-trust`）、将浏览器三类 SQLite 库移出每工具事件明文采集、以及将 `permission-session-grant` 升级为 main 外置双作用域持久授权。 |
| SQLite 活跃写锁安全边界 | **已与 spec BR-06 / AC-06 完全闭环**。YAML/TOML 词元超集扫描已实现 `coverage: "complete"`（`echo A` 恒可见）；仅 `gcloud` SQLite 处于 >250ms 活跃写锁窗口时对通用命令按单次调用保守隐藏动态正文，锁释放即恢复。 |
| RuntimeSnapshotCache 真机压测 | O(P+E+S) 与 once-per-identity 是算法契约；≥150 组件真机 CPU 曲线与冷启动耗时证据由实施阶段集成验收补交。 |
| OAuth 外部纯网页错误 | 应用收到协议/DCR/token/callback 错误即时终结；仅在外部浏览器页面展示而未回传协议的错误保留取消、重开、重置配置与折叠粘贴恢复入口（与 `AC-03` 一致）。 |
| Tier 2 `codepuppy-plugins` 种子钉版 | §4.1.3 已冻结逐节蒸馏归属；实施阶段按 §8 先在 `codepuppy-plugins` 合入技能与 agent V2 权限，再前移 `alpha-code` seed pin。 |

### 10.3 R1 跨模型家族对抗审计与吸收收据

| 轮次 / 基准 SHA | 独立审计通道（只读 `--role auditor --budget design`） | 原始结论 | 合并吸收簇（G1–G9）与处置结果 |
| --- | --- | --- | --- |
| R1 / `d09fd78f04` | **Claude Opus** (`opus / xhigh`)：审计 `spec.md` + `design.md` + `upstream-update.md`<br>**Codex GPT-6 Astra** (`gpt-6-astra / xhigh`)：审计 `spec.md` + `frames.html` / `design.css` / `self-check.md`<br>**Gemini 4 Neon** (`gemini-4-neon / xhigh`)：审计 `design.md` + `upstream-update.md` + `frames.html` / `design.css` / `self-check.md` | 三路均给 `FIX-THEN-MERGE`（核心四支柱架构方向成立，指出 L3 接管越界、第二 spinner 源、双作用域与样张细节偏差） | **G1（已吸收）**：改用 `@codepuppy/ext` L0 `tool.transform` / `session.hook` / `command.transform` 重归口工具并登记 `HOST_TOOLS` + 保留 `"codepuppy"` MCP key，`.codepuppy` 保持 `ext` 唯一属主，`skillTail` 纳入 `ADR-054` `skill://mcp-*`，实现**零新增 L3 上游接管**；项目 `.opencode` 隐式发现退役列入 `spec.md` 待 owner 确认。<br>**G2（已吸收）**：`HostCodeSupervisor` 收归 `ExtensionStatusProjectionV1`，退役 `RuntimePluginRow` 平行状态机，新增落库前 `installRefKey` 操作键；样张 Stage 2A/2B 卡片与左栏改为静态 `待配置` / `待授权`。<br>**G3（已吸收）**：冻结双作用域 `ToolPolicyApi` 与外置 `<userData>/state/policy/capability-rules.json`（保 `I-13`），明确联网站点 `始终允许` 为用户全局（样张同步改为 `联网站点 · 全局` 并删虚构持久 `已拒绝` 行），记录 `permission-session-grant` 登记册更新。<br>**G4（已吸收）**：移除不可落地的逐工具代理 `invocationID` 头假设，改为连接器归因租约 + `(generation, host, port)` 同代次目标租约。<br>**G5（已吸收）**：OAuth 终态错误与客户端重置改走已接管 `mcp/oauth.ts` + main IPC（零 `protocol` L3 接管）；`ExternalCandidate` 扩为 `"claude" \| "codex"` + `alreadyInstalled`；`AC-03` 精确限定协议可达错误。<br>**G6（已吸收）**：浏览器排除补齐 `firefox-keys`（`key4.db`）；YAML/TOML 改为全文词元超集 `coverage: "complete"` 提取，消除复杂 `~/.kube/config` 隐藏 `echo A` 的隐患。<br>**G7（已吸收）**：`surfaceDigest` 纳入内置 `Command` 模板、`Agent` 提示与 OAuth `clientInfo`；`opencode.config.compatibility` 修正为 `retire-upstream-only`；扩展 `websearch-prompt-tool-parity.test.ts` 工具全集。<br>**G8（已吸收）**：补齐 `engine-events.ts` `session.inbox.*` 转发与 `delivery === "steer"` 幂等重试；样张输入框补 `contenteditable="plaintext-only"`。<br>**G9（已吸收）**：移除 `⌘[` / `⌘]` 冲突快捷键并把缩放四项收入预览 `⋯` 菜单；`FilesPanel` 改 32px `Tree`（样张补 ↑/↓ 游走 `tabindex` 与 Excel 横向滚动、去内联 `#3ECF8E`）；`.a-fv-root` 回 flex 流，`NativeSlot` 跟踪左栏折叠平移；`AC-02` / §4.2.3 对齐真实 `HostCodeSupervisor` 机制。 |

全部 R1 阻塞项与重要发现均已在本轮一次合并吸收，不触发二次发散复审（`delivery-review` §6）；owner 已于 2026-12-07 裁定三键顺序为 `拒绝 | 允许一次 | 始终允许` 并下达「整套方案批准」，本技术设计正式冻结为 `status: approved`。
