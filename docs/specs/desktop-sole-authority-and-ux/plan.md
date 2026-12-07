---
id: PLAN-desktop-sole-authority-and-ux
title: Code Puppy 唯一配置权威、标准扩展安装授权流与桌面交互收敛实施计划
summary: 覆盖 impharaon/alpha-code#1994 的分段实施：Slice 1 唯一权威与上游感知闭集、运行快照单次索引与脱敏七点隔离；Slice 2 定制中心单一状态投影、零旁观转圈与四阶段安装授权流。
kind: plan
status: active
spec: SPEC-desktop-sole-authority-and-ux
design: DESIGN-desktop-sole-authority-and-ux
owners: [owner]
last_reviewed: 2026-12-07
---

# PLAN-desktop-sole-authority-and-ux｜Code Puppy 唯一配置权威、标准扩展安装授权流与桌面交互收敛实施计划

每个交付段一节；由实施会话在计划阶段写、编排器核对后由同一会话实施。设计决定只链接不复述，偏离与改动同一提交更新本节。

## Slice 1 · 唯一权威、运行快照单次索引与脱敏七点隔离

- 依据：[SPEC v1](spec.md)（2026-12-07 approved）AC-01（本段份额）、AC-02（快照与声明式坏包份额）、AC-06（全部）；[DESIGN](design.md) @ `559559ab53` §4.1.1–§4.1.4、§4.2.2、§4.2.3（快照侧）、§4.4.1–§4.4.3、§5「快照权限 / 脱敏」、§6；Issue `impharaon/alpha-code#1994` 项 14、17a、18。
- 本段不交付（兄弟车道 / 跨仓）：AC-01 的 `codepuppy_hub_status` 无参列表与 `codepuppy_diagnostics`（Lane B，`hub-tools.ts`）、`core/src/mcp/oauth.ts` clientMetadata（Lane B）、renderer `i18n/zh.ts:133,238`（Lane C）、Tier 2 技能正文与种子钉版（`codepuppy-plugins`，集成时）、`codepuppy-authority-registry.json` 条目与 ADR-049 修订（Integrator）；AC-02 的启动不弹导入框（Lane B `ecosystem-gate.ts` / `index.ts`）与 `HostCodeSupervisor` 熔断收归投影（Lane B）。
- 核对：c6ab331ca4 · Orchestrator/gemini-4-carbon · 通过（全部三个单元与同调用链文件均已核准）。

### 改动

**单元 1 · RuntimeSnapshotCache / SnapshotIndex（§4.2.2、§4.2.3 快照侧）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/extension-runtime-snapshot-read.ts` | 进程级 `RuntimeSnapshotCache` 挂在 `globalThis` 注册符号上（ext bundle 每个 Location 各求值一次，`ext/src/plugin.ts:74-80`，模块级 Map 不是进程级）。每个 canonical 快照文件一个条目：bigint stat 身份未变且无未满足通知 ⇒ 直接返回同一 `SnapshotIndex` 引用；读取前后 bigint stat 核对同一身份（实施偏离：设计写“读 fd 并前后 fstat”，但 sidecar 写盘点闸 `process-fence-write-sites` 把所有 `openSync` 记为写入且无只读类别；唯一写方 main 每版都以新文件原子改名发布，路径前后同身份即读到的就是该版本字节；读取期间仍在替换 ⇒ 不对任何身份下结论，下次再读）；包在两个作用域链接同一源目录时共享技能文件不算冲突，路径查找取快照顺序第一个（同原线性查找）；envelope 只验 v/revision/数组，逐包、逐 trust、逐 `enabledSkillDirs` 验证，坏包 / 重复 packageKey / 包内重复技能路径隔离并记 `SnapshotDiagnostic`；按 identity 记失败 memo；一次 O(P+E+S) 构建 `packageByKey / packagesList / skillByPath / allSkills / allowSet / liveSkillDirs`（`allowSet`、`liveSkillDirs` 只从通过验证且 enabled∧!tripped 的条目与合法 trust 派生）；单目录 watcher 引用计数 + 订阅后补查；revision 通知只标 dirty，读到旧 revision 保留未满足通知。`readRuntimeSnapshot` 改为返回同一身份缓存的已验证视图（坏包已剔除），`watchRuntimeSnapshot` 改为 `subscribe` 的薄封装；`PackageAllowSetV3` 类型从 `ext/src/package-scope.ts` 上提至此（形状不变）；导出 `notifyRuntimeSnapshot(revision)`（sidecar 只用自身 bootstrap root）与技能投影叶名函数（写方与读方共用一份命名规则）。 |
| `packages/ui-mac/src/main/packages-store/snapshot.ts` | `skillProjectionDirectory` 改用共享叶名；`writeRuntimeSnapshot` 在原子发布之后通知本进程缓存，并经新导出的写后监听集交给 server。`packages-store/index.ts:284-288` 的 afterCommit 次序已满足“发布后通知”，预计不改。 |
| `packages/ui-mac/src/main/codepuppy-sidecar-messages.ts`（清单外，同调用链） | 增 `{ type: "codepuppy.runtime-snapshot.changed"; revision: number }` 及严格解析。 |
| `packages/ui-mac/src/main/server.ts`（清单外，同调用链） | 子进程存活期间订阅写后监听 → `child.postMessage`，子进程退出即取消。 |
| `packages/ext/src/hub-bridge.ts`（清单外，同调用链） | parentPort 唯一监听增一个分支：解析通过即 `notifyRuntimeSnapshot(revision)`，畸形记一行；不再落入“no pending request ignored”。 |
| `packages/ext/src/plugin-package-skills.ts`、`gen-skill-paths.ts`、`package-scope.ts` | 改读索引：包 / 技能查找走 `packageByKey` / `skillByPath`，`readPackageAllowSet`、`skillGenerationLiveDirs` 直接取 `index.allowSet` / `liveSkillDirs`，`managedSkillIdentity` 用 `skillByPath`。 |
| `packages/ext/src/plugin.ts`（mcp.transform、skillTail 段） | 一次操作持有同一个 index；`skillAllowed` 不再逐技能重建包表与允许集。 |
| `packages/ext/src/plugin-package-{invocation,hooks,language,styles}.ts` | `watchRuntimeSnapshot` 改为共享缓存订阅（四个消费者共用一个目录 watcher）。 |
| `packages/ui-mac/src/shared/extension-runtime-snapshot-read.test.ts`（新，该共享模块自己的测试文件） | 见“证明”。 |

**单元 2 · 脱敏七点隔离（§4.4）**

| 文件 | 改什么 |
| --- | --- |
| `packages/schema/src/codepuppy-protected-files.ts` | 通配凭据规则（`ssh-private-key` 的 `**` 及其余 `**` 规则）排除 `.DS_Store`、`Thumbs.db`、`desktop.ini`；规则增“只做读保护、不采集”标记并随 `match` 结果带出，标在 `chromium-cookies`、`chromium-logins`、`firefox-keys`（BR-02 读工具路径保护不变）。 |
| `packages/ext/src/execution.ts`（点 1） | `readExecutionFile` 在 Effect 层按 Exit/Cause 取结构化失败：`Environment.NotFound`→`ENOENT`，`Environment.Failed.cause`→其 `code`，抛出带 `code` 的错误；未知缺陷仍为 UNKNOWN；不读 message。 |
| `packages/ext/src/secret-diagnostics.ts` | outcome 闭集加 `file-fallback` / `file-deferred`；schema 其余不变。 |
| `packages/ext/src/secret-values.ts`（点 2、4） | 私钥非 UTF-8 非空保留原始字节；credential-url 跳空行与 `#` 注释，`new URL` 失败走 `embeddedFields`；netrc 忽略 port/protocol/force 等非秘密 token；INI/npmrc 先判赋值（`//registry/:_authToken=` 是赋值）再判注释，裸 flag 跳过；YAML/TOML `staticDocument` 失败 ⇒ 全文词元超集扫描（引号串、`:`/`=` 后标量、缩进多行块、`embeddedFields` 片段，滤 `isPublicValue` 后经 `credentialUnits`），结果为 `fallback` + `coverage: "complete"`。 |
| `packages/ext/src/secret-files.ts`（点 3、5、7） | `capture` 产出 `SourceVersionResult`；版本 memo 记录全部结局（complete / fallback / unavailable / deferred），同版本不重解析、不重报；带“不采集”标记的文件不打开；SQLite 250ms 后 BUSY/LOCKED ⇒ `deferred`：保留旧值、该版本诊断一次、继续其余文件，下个 tool/turn 边界可重开；单文件解析 / IO 异常不再 reject 整轮 scan；`refresh` 报告本轮是否存在活跃 deferred 源，并支持按收集纪元复用；`dispose` 受引用计数约束。 |
| `packages/ext/src/secret-mask.ts`（点 6、7） | 每调用 token：begin 同步登记并持引用，result / error / release / capture 各持引用；`closing` 只拒新调用，最后一个终态才 `files.dispose`，已开始的 capture 等其 end/release；包装后的 execute 记 `state.facts`。refresh 合并：`state-read` / `managed-catalog` 在同一 turn 边界与收集纪元内复用已完成刷新，progress 不做全根 stat；`may-mutate-disk` / 未知 / 外部 MCP 在 begin 与终态刷新并推进纪元；活跃 deferred 期间只对 `may-mutate-disk` / 未知调用按单次隐藏动态正文。每次遮盖仍用 `files.values()` + 当时最新凭据表。 |
| `packages/ext/src/policy/identity.ts`（单元 2 部分） | 导出刷新类别判定：仅当工具为已验证 `codepuppy-bundled` 第一方且名在闭集时，`codepuppy_hub_status` / `codepuppy_access` / `codepuppy_diagnostics` 为 `state-read`、`codepuppy_hub_search` 为 `managed-catalog`；其余（含第三方同名）为 `may-mutate-disk`。 |

**单元 3 · 唯一权威、L0 工具归口与闭集感知（§4.1）**

| 文件 | 改什么 |
| --- | --- |
| `packages/core/src/config/discovery.ts`（已接管） | `codepuppyIsolation()` 在场时：不发现 system 目录与 MDM preferences；项目上溯不产出 `opencode.json(c)` / `.opencode` / `.claude` / `.agents`；全局 `~/.claude` / `~/.agents` 不入；`global`（Code Puppy 自有引擎根）与 `explicit` 保留；不塞 `.codepuppy`。非 hosted 不变。 |
| `packages/core/src/mcp/client.ts:400`（已接管） | hosted 时缺省 clientInfo 名为 Code Puppy 产品标识。 |
| `packages/core/src/session/to-session-error.ts:33,136`（已接管） | hosted 时两条上游额度文案换为不带上游品牌的中性文案；非 hosted 原文不变。 |
| `packages/ui-mac/src/main/upstream-perception-dispositions.ts`（新） | 纯数据闭集 `UPSTREAM_PERCEPTION_DISPOSITIONS`（§4.1.4 类型，逐 ID + surfaceDigest，无通配 / 缺省行）与分类函数（缺项、新名、digest 变化 ⇒ `unclassified upstream capability`）；不引 Electron，供 ext 读取 rehome 条目（单一权威）。 |
| `packages/ui-mac/src/main/codepuppy-config-injection.ts` | `UPSTREAM_ONLY_PLUGINS` 加 `opencode.skill`；自动化档 agent 规则拒绝重归口后的自修改工具（`session_*`、`worktree_*`、`schedule_*`，对齐 core `schedule/check.ts:31-40`）。 |
| `packages/ui-mac/src/main/engine-global-config.ts` | 删除“standalone 源存在即导入并复制”分支（`:107-127`），首启只写空 imported 层；已存在的 Code Puppy 层照旧。 |
| `packages/ext/src/upstream-rehome.ts`（新） | 按账本 rehome 条目：`tool.transform` 中 `get → remove → add`（namespace 改 `codepuppy`，保留原 execute / schema）并注册 `codepuppy` namespace 说明；改写 `websearch` / `webfetch` 描述中的上游品牌；`session.hook` context / compaction / generate 把 `tools.opencode.session_move` SystemPart 改为 §4.1.2 文案；`command.transform` 改写 `/initialize`、`/schedule` 模板中的上游路径指令。 |
| `packages/ext/src/plugin.ts` | 在 `registerPolicy` 之后装配 rehome（保持 I3 次序）；`skillTail` 改为三来源白名单（① 索引中启用、未熔断、适用本作用域的包技能；② 本 Location 项目 `.codepuppy/skills` realpath 内技能；③ `skill://mcp-<hex>/SKILL.md`），其余裸 `skill://*` 与 `.claude` / `.agents` 继承技能移除，继承技能上报随之退役。 |
| `packages/ext/src/factory-deny.ts:38-48` | 退役 `customize-opencode` 占位命令。 |
| `packages/ext/src/context-injection.ts:377,383`、`context-injection-inventory.snapshot.txt` | `codepuppy_reload` / `codepuppy_echo` 说明去上游品牌；库存快照同步。 |
| `packages/ext/src/policy/managed.ts` | hosted 时（同一 `codepuppyIsolation` 判据）不再拼上游 system/MDM 路径，返回 ok 空集。 |
| `packages/ext/src/policy/identity.ts`（单元 3 部分） | 重归口 `codepuppy_*` 仅当账本映射回的上游 id 在 `early` 中时得 `source: "host"` 身份（`HOST_TOOLS` 改为账本派生）；第三方同名插件仍 not-asserted；规范化为 `codepuppy` 的 MCP server 不匹配为 MCP 身份（隔离，不新增拒绝）。 |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | `registeredTools()` 合并 hosted L0 重归口工具；加四层零 `opencode` 泄漏断言与有毒夹具反向变红。 |
| `packages/ui-mac/src/main/upstream-perception-dispositions.test.ts`（新，该模块自己的测试文件） | 见“证明”。 |

### 顺序

1. **单元 1**：共享缓存与索引、写方通知、三处管道、ext 消费者一起提交。相关测试：新 `extension-runtime-snapshot-read.test.ts`、`ext/src/gen-skill-paths.test.ts`、`ui-mac/src/main/codepuppy-sidecar-messages.test.ts`、`ext/src/hub-bridge.test.ts`、`ui-mac/src/main/packages-store/service.test.ts`，再 grep 引用 `readRuntimeSnapshot` / `watchRuntimeSnapshot` / `allInstalledPluginSkills` 的测试跑一次；ext、ui-mac typecheck。
2. **单元 2**：红先（点 1–5 先写失败用例：今日 scan reject ⇒ 整次调用被替换为遮盖失败文案），再改 schema → execution → values → files → mask → identity 刷新类别。相关测试：`ext/src/secret-values.test.ts`、`secret-files.test.ts`、`secret-mask.test.ts`、`secret-read.test.ts`、`policy/identity.test.ts`，再 grep 引用 `createSecretFiles` / `ProtectedFiles.match` 的测试跑一次；schema、ext typecheck。
3. **单元 3**：core 三个已接管文件 → 账本与测试 → config-injection / engine-global-config → ext rehome / skillTail / identity / managed / 品牌文案 → parity 测试。相关测试：`core/test/codepuppy-discovery-sovereignty.test.ts`、`codepuppy-net-failure-settle.test.ts`、`codepuppy-mcp-runtime.test.ts`、新 `upstream-perception-dispositions.test.ts`、`codepuppy-config-injection.test.ts`、`config-injection-throat.test.ts`、`engine-global-config.test.ts`、`ext/src/plugin-host.test.ts`、`policy/identity.test.ts`、`policy/resolver.test.ts`、`context-injection.test.ts`、`websearch-prompt-tool-parity.test.ts`；`scripts/north-star-guard.sh`（零新增 L3）；core、ext、ui-mac typecheck。断言旧行为（hosted 下项目 `.opencode` 被信任加载、上游托管策略 cap、继承技能上报、`customize-opencode`）的测试在同一提交改写。

### 风险

- **跨 Location 缓存**：不放在 `globalThis` 就做不到“每进程每版本解析 1 次”；测试用两份不同 query 的模块实例证明共享一次解析。
- **清单外三文件**：`server.ts`、`codepuppy-sidecar-messages.ts`、`hub-bridge.ts` 是 main→sidecar 通知的唯一通路；Lane B 的诊断 RPC 可能改同文件，各处只加一个分支以压低冲突。
- **L0 归口往返**：promise 适配器 `get` 用 `promiseExecutor`、`add` 用 `executePromiseTool`（`plugin/src/promise/adapter.ts:521-530`），与现有 `secrets.wrap` / `wrapForDisplay` 的 `update` 同一往返；rehome 排在 `registerPolicy` 之后，重新加入时带上策略 / 显示 / 遮盖包装。core Editor 无 namespace 删除，但 Code Mode 目录按工具路径分组（`core/src/codemode/catalog.ts:56`），空 `opencode` namespace 不渲染；用真 core 宿主证明可执行与目录无 `opencode`。
- **brief 路径笔误**：`packages/ext/src/schedule/check.ts` 不存在；对齐对象是 core `schedule/check.ts:31-40` 的 `FORBIDDEN_CODE_TOOLS`（非接管文件，改它等于新增 L3）。桌面 `ENGINE_EXPERIMENTAL_FLAGS.schedules = false`（`codepuppy-config-injection.ts:171`），schedule check 不运行；ext 侧改为在自动化档 agent 规则中拒绝重归口的自修改工具；上游哪天开启 schedules，闭集账本的 digest 变化会拦红。
- **已批准的行为退役触及现有测试与登记**：hosted 不再读上游 system/MDM、`.opencode`、`.claude` / `.agents`（spec「用户会碰到的限制」与「待决」已获 owner 批准）。受影响：ADR-049 `project-opencode-config-trust` 的 engine cases（`project-config-view.engine.cases.ts`、`engine-plugin-policy.engine.cases.ts` 等）、`tool-policy-managed-cap`（`resolver.test.ts` M1–M4 的 hosted 情形）、D6/R-n 继承技能同步。旧行为断言同提交改写；登记册与 ADR-049 修订交 Integrator。若需改写的 engine case 文件超过 5 个，先回报编排器再继续。
- **YAML 词元超集**：可能多遮盖受保护配置文件里的非秘密长标量（§4.4.3 已接受），不会少遮盖；只有整份文件无法按 UTF-8 文本读取时 coverage 才非 complete。
- **刷新复用**：may-mutate 调用写入新秘密后安全工具复用旧集合的窗口，由“may-mutate begin/终态与凭据表 revision 变化推进纪元”关闭，并有对应用例。
- **begin 之前的窗口（车道外）**：`secrets.begin` 在 Lane C 的 `policy/index.ts:618` 经多个 await 后才调用；在 closing 之前已进入 `execute.before`、却在 closing 之后才到 begin 的调用会被当作新调用扣留。本段只在 `secret-mask.ts` 内闭合 token 生命周期，此窗口作为交接观察（`execute.before` 首行预留 token）。
- **规模**：三单元实际估计约 4–5 小时，明显超过 brief 的 45 分钟；每单元单独提交，便于分批核对。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 | `upstream-perception-dispositions.test.ts`：实际上游内置插件 / builtin skill / 工具 namespace / 命令模板 / 助手提示 / MCP clientInfo 与闭集逐项相等；合成新 `skill://new/SKILL.md`、同 ID 改 SystemPart 文案 ⇒ `unclassified upstream capability` | fast：受影响 PR 与夜间 | 去掉闭集比较或放行缺省行 ⇒ 未登记项通过，反向用例不红 |
| AC-01 | `core/test/codepuppy-discovery-sovereignty.test.ts`：hosted 下无 system/MDM、`opencode.json(c)`、`.opencode`、`.claude`、`.agents`、`~/.config/opencode` 来源；非 hosted 不变 | fast：受影响 PR 与夜间 | 撤掉隔离分支 ⇒ 注入的 `.opencode` 与 `~/.config/opencode` 文档出现在来源中 |
| AC-01 | `ui-mac/src/main/engine-global-config.test.ts`：存在 standalone 源时 imported 层为空、无复制 | fast | 恢复导入分支 ⇒ 上游用户配置被拷进 Code Puppy |
| AC-01 | `ext/src/plugin-host.test.ts`（真 core 宿主）「上游工具 L0 归口」：8 项管理 / 资源工具在 `codepuppy` namespace 下执行原 executor、工具表与 Code Mode 目录无 `opencode`；SystemPart 与 `/initialize` 无上游指令；「技能三来源白名单」：`skill://opencode`、`skill://report`、继承技能移除，包技能、项目 `.codepuppy` 技能、`skill://mcp-*` 保留；反向臂：不装 ext ⇒ `OpenCode` 技能与 `opencode_*` 工具在场 | integration：受影响 PR 与夜间 | 不做 rehome ⇒ id 仍为 `opencode_*`；白名单缺省放行 ⇒ `OpenCode` 技能留在上下文 |
| AC-01 | `ext/src/policy/identity.test.ts`：重归口 id 得 host 身份；同名第三方插件 not-asserted；`codepuppy` MCP server 不冒领 | fast | 未登记 ⇒ 跌为 plugin not-asserted 并触发审批 |
| AC-01 | `codepuppy-config-injection.test.ts`：`UPSTREAM_ONLY_PLUGINS` 含 `opencode.skill` 并与 core 插件 id 对齐；自动化档拒绝重归口自修改工具；`websearch-prompt-tool-parity.test.ts`：四层（identity / 工具说明与 schema / 种子技能 / 错误拒绝文案）零 `opencode`，有毒夹具变红；`core/test/codepuppy-net-failure-settle.test.ts`、`codepuppy-mcp-runtime.test.ts`：hosted 文案与 clientInfo 无上游品牌 | fast | 停用条目缺失 ⇒ 原始技能注册；泄漏检查缺失 ⇒ 有毒夹具不红 |
| AC-02 | 新 `extension-runtime-snapshot-read.test.ts`：16 包 / ≥150 组件 + 1 坏包 ⇒ 坏包同步跳过并记 `package_invalid`，其余可用；同一身份 100 次读取 + 四个消费者 ⇒ `JSON.parse` 恰 1 次且返回同一引用；两份模块实例共享一次解析；坏 envelope ⇒ 撤执行准入；被隔离包的技能目录不进 `liveSkillDirs`；通知在 stat 相同时只读一次、读到旧 revision 不循环；单目录 watcher 引用计数 | fast：受影响 PR 与夜间 | 去掉身份缓存 ⇒ 解析计数 > 1；恢复 `packages.every` ⇒ 整份快照不可用 |
| AC-02 | `ext/src/gen-skill-paths.test.ts`（改写 `packages: [null]` 用例为“信封有效、坏包隔离”）、`codepuppy-sidecar-messages.test.ts`、`hub-bridge.test.ts`、`packages-store/service.test.ts`：原子发布后才发 `codepuppy.runtime-snapshot.changed`，sidecar 收到即重读 | fast | 先通知后发布 ⇒ 读到旧 revision；分支缺失 ⇒ 消息被丢 |
| AC-06 | `secret-files.test.ts`（红先）：执行宿主以 `Environment.Failed{cause:{code:"EPERM"}}` / `NotFound` 失败 ⇒ `file-unavailable` 且 scan 完成；`~/.ssh/.DS_Store` 不采集而私钥仍采集，非 UTF-8 私钥按原始字节采集；`Cookies` / `Login Data` / `key4.db` 在持锁时从不被打开；gcloud 库持写锁 > 250ms ⇒ deferred、旧值保留、该版本只一条 `file-deferred`、其余文件照采；同版本失败文件只解析一次、只报一次，新版本重采 | fast：受影响 PR 与夜间 | 今日 FiberFailure 包住 errno ⇒ UNKNOWN ⇒ scan reject；`.DS_Store` fatal decode 抛错；SQLite BUSY 使 scan reject |
| AC-06 | `secret-values.test.ts`（红先）：含注释与非 URL 行的 `.git-credentials`、含 port/protocol/force 的 `.netrc`、含 `//registry/:_authToken=`、裸 flag 与 `//` 注释的 `.npmrc`、含 anchor/tag 的 kube YAML ⇒ 秘密被提取且不抛错，fallback coverage 为 complete | fast | 今日 `new URL`、netrc、INI、`staticDocument` 抛错 |
| AC-06 | `secret-mask.test.ts`：真实 `.env` 秘密 + 凭据表 + 上述全部异常文件 ⇒ 打印秘密的输出被遮盖，`echo A` 与 `codepuppy_hub_search` 原样返回，后续调用不被隐藏，诊断不含路径；soft reload 中途 dispose ⇒ 在途调用与 capture 完成遮盖、最后终态后才清；终态事件先于 `execute.after` 不丢 token；安全工具在同一纪元复用刷新（scan 计数），may-mutate 推进纪元；deferred 窗口只隐藏当次 shell / 未知调用，下一次恢复 | fast：受影响 PR 与夜间 | 任一文件异常即整轮 reject ⇒ 每次调用都替换为遮盖失败文案；dispose 立即销毁 capture ⇒ 在途 shell 输出被扣留 |
| AC-06 | `policy/identity.test.ts`：刷新类别只给已验证第一方，第三方同名为 `may-mutate-disk` | fast | 按名字授信 ⇒ 第三方同名工具跳过刷新 |

### 偏离记录

- 单元 1（§4.2.2 稳定读取）：设计写“读 fd 并前后 fstat 核对”，实施为同一路径读取前后 bigint stat 核对同一身份。原因：sidecar 写盘点闸 `process-fence-write-sites` 把所有 `openSync` 记为写入、无只读类别，登记为可写根会误述围栏。等价依据：唯一写方 main 每版以新文件原子改名发布，前后同身份即读到该版本字节；读取期间仍在替换 ⇒ 不对任何身份下结论，下次读取重试（有用例）。
- 单元 1（§4.2.2 重复技能路径）：按设计“包内”重复隔离；同一链接源在全局与项目两个作用域安装时跨包共享技能文件是合法状态，不隔离，路径查找取快照顺序第一个（同原线性查找）。首版误把跨包共享也隔离，被 `install-from-source.test.ts` 的链接重装用例拦下后改正。
- 单元 2（点 2 元数据）：`.DS_Store` / `Thumbs.db` / `desktop.ini` 在 `ProtectedFiles.match` 按文件名统一排除，而非逐条通配规则各写一次；无精确规则指向这些名字，效果相同且只有一处。
- 单元 2（点 4 词元超集）：超集扫描对凭据键名（password 等）下的值不限长度，其余标量只取长度 ≥ 8，避免把 `true`、端口号等短值当秘密遮盖；JSON 格式文件解析失败仍按原文法严格处理（设计只对 YAML/TOML 降级）。
- 单元 2（点 5 版本 memo）：~~意外失败（`failed`）同样按版本记录，只隐藏首次遇到它的那次刷新所服务的输出。~~ R1 改为：固定版本的提取失败（坏文档、坏库）按版本记录、不重复解析与报告，但该版本在位期间每次刷新都报“覆盖未知”；读失败（EIO 等）不记录，下次刷新重读。见下方 R1 条目。`register-policy.test.ts` 的 pin/子调用用例仍在权限预览之后才写坏文件，由第一个子调用删除。
- 单元 2（点 6 在途 capture）：Location 释放后，capture 只在仍有调用待完成时继续；最后一个调用终态时，仍开着的 capture（输出超过其调用存活的 shell）关闭 spool 并扣留后续阶段。原因：插件 cleanup 先于其钩子注销执行，之后 Core 不再送来该 capture 的 end，继续保留会泄漏 spool 文件句柄（`register-policy.test.ts` 整文件跑出 3 个 GC 关闭的句柄）；有用例覆盖。
- 单元 3（§4.1.2 worktree 提示）：不另挂 `session.hook`，改为 `ext/src/prompt-rebrand.ts` 的 `worktree-hint` 整句规则，由共用的请求组装回调改写。原因：该机制已有 ③b system 咽喉（输出 = 输入 + 登记替换）和上游原文漂移锁，另挂钩子要再开一条咽喉。代价：`CODEPUPPY_PROMPT_REBRAND_DISABLE=1` 时这一句保持上游原文。
- 单元 3（§4.1.2 命令）：未加 `command.transform`。`/init` 已是 Code Puppy 出厂命令（L5 显式文件，`applyPromptTakeover`），覆盖上游同名；`/schedule` 只在定时实验开关打开时注册，Code Puppy 固定关闭。账本已登记 `opencode.command` 与定时插件的 surface digest，上游一变即红（R1 起账本在全部实验开关打开时取摘要，定时命令的提示词与工具定义才真正入账，见下方 R1 条目）。
- 单元 3（§4.1.2 websearch / webfetch）：两者交给模型的说明不含上游品牌，无需改写。上游 webfetch 发给网站的 User-Agent 与无默认供应商时的选择表单仍带 OpenCode：前者不进模型感知，后者在 ext 设默认供应商（exa）后不可达。
- 单元 3（§4.1.4 账本）：账本只收 plugin / skill / tool-namespace 三类；MCP clientInfo 不入账本，由 `core/test/codepuppy-mcp-runtime.test.ts` 的 hosted / 非 hosted 两臂证明。
- 单元 3（`customize-opencode`）：占位命令与登记簿里它的两段文字一起退役；`context-injection.test.ts` 的 ③′ / ④ / 模板用例改用仍在登记簿里的模板，`visible-brand-copy.test.ts` 两行计数改为 0。
- 单元 3（skillTail 来源 ②）：路径按字面落在本 Location `.codepuppy/skills` 内，或 realpath 落在该目录的 realpath 内，即属来源 ②。用户放进项目技能目录的软链照收（引擎本就跟随软链）。~~来源 ③ 要求 URI 段与技能 id 都是 `mcp-<64 位 hex>`。~~ R1 改为：来源 ③ 不经本地注册表（引擎经绑定的 remote 提供），本地条目自称 `skill://mcp-*` 也移除。
- 单元 3（托管 cap 用例）：M1–M6 仍是非 hosted 读取器用例（显式传路径），标题不改；新增 M7 证明 hosted 不读上游 system / MDM 来源。
- 单元 3（工具身份）：早期登记的 `opencode` namespace 工具一律给 host 身份（原 `HOST_TOOLS` 只有两项）；归口后的工具凭 rehome 模块铸的标记，加上游 id 在 early 中，得 host 身份（R1 起标记绑定移入后的工具名、id 与 `codepuppy` namespace，抄到别的工具上无效）。已存的按旧 id 写的工具策略记录不再匹配，不做兼容。
- 单元 3（计划文件表之外）：`ext/src/prompt-rebrand.ts`（见上）、`ext/src/factory-deny.test.ts`、`ui-mac/src/main/visible-brand-copy.test.ts`；`ext/src/plugin-host.test.ts` 的 `installed plugin skill bindings stay package-local` 用例把原生技能改放项目 `.codepuppy/skills`，保留撞 key 时不覆盖的原意。
- R1（Codex 审计 8 条）：
  - 秘密遮盖：新增诊断结果 `file-uncovered`（设计 §4.4 的闭集原只扩 `file-fallback` / `file-deferred`）。一个受保护文件读不出或解析不出时记一条，按（版本，错误类）去重；该文件覆盖未知期间，`state-read` / `managed-catalog` 只读工具照常，其余可能打印文件的调用（含 shell 捕获与写入预览）隐藏。同一次扫描里多个来源命中同一文件时只读一次。`secret-mask.test.ts` 删除 `breakAgain` 辅助函数。
  - 词元超集：解析 YAML 锚点与别名（别名按引用它的键名归类）、流式映射与序列（内层按各自键名，序列项取父键单数形式判断凭据名）；带锚点的标量不设长度下限。流式集合格式不对时按原样逐行读取。
  - 快照读取：作废（读不出、格式坏、同修订号内容冲突、文件消失）时订阅者收到一次 `undefined`，下一个被接受的修订再通知；同修订号内容冲突改为作废而非保留旧版。`gen-skill-paths.test.ts` 的同修订号用例按新语义改写（计划文件表内）。
  - 被隔离的包：快照索引新增 `withheldMcp` / `withheldUnnamed`，ext 把这些 MCP 强制停用；条目读不出时退回本进程见过的包 MCP 名。项目自己的 MCP 与被接受包拥有的 MCP 不受影响。
  - 感知账本：抽取时 `OPENCODE_FLAGS=all`，`opencode.tool.schedule`、`<default>`、`opencode` 三行摘要随之更新；处置不变。
- 单元 3（留给集成）：`docs/architecture/codepuppy-authority-registry.json` 的 `engine-data-config-sovereignty` 仍引用已退役的 G4 导入测试名，集成更新前 `authority-registry.test.ts` 为红。断言已退役行为的引擎用例超过 5 个文件，按 r1 裁决未改写，清单在交付回报里。

## Slice 2 · 定制中心单一状态投影、零旁观转圈与四阶段安装授权流

- 依据：[SPEC v1](spec.md)（approved 2026-12-07）`AC-03` 全部；`AC-02` 中「启动不弹外部导入框」与「host-code 熔断显示为启动异常（已隔离）」两半；`AC-01` 中 `codepuppy_hub_status` 无参列出与 `codepuppy_diagnostics` 脱敏诊断两半。[DESIGN](design.md) @ `559559ab53` 的 §2.2（A–E）、§4.1.3 末段（`extensions.diagnostics`）、§4.2.1、§4.3.1–§4.3.4、§5、§10；样张 [`frames.html#hub-install-and-auth-flow`](../../design/2026-12-07-1994-ux-convergence/frames.html#hub-install-and-auth-flow)（`#hub-stage-install` / `#hub-stage-api-key` / `#hub-stage-oauth` / `#hub-stage-status` / `#hub-import` / `#hub-in-chat`）及 [`self-check.md`](../../design/2026-12-07-1994-ux-convergence/self-check.md) §4–§5。Issue [`impharaon/alpha-code#1994`](https://github.com/impharaon/alpha-code/issues/1994) 第 9–12、14（导入入口）、17b 项。
- 核对：2607f65647 · Orchestrator/gemini-4-carbon · 通过

本段不碰：`shared/extension-runtime-snapshot-read.ts`、ext `plugin.ts` / `secret-*.ts` / `policy/{identity,managed,index,store}.ts`、core `config/discovery.ts`（Slice 1 / Lane A）；renderer `design-system/`、`features/`、`stores/`、`i18n/`、`codepuppy-ui/{PermissionDialog.tsx,network-egress-*,settings*}`（Lane C）；`packages/protocol/**`、`packages/core/src/integration.ts`（零新增 L3）。新增界面文案直接写在 `renderer/extensions/package-copy.ts`（既有扩展文案助手），不进 `i18n/zh.ts`。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/extension-status-projection.ts`（新） | 只放共享契约与纯函数：设计 §4.3.1 的 `PackageScopeKey`、`PackageOperation`、`ExtensionAuth`、`ExtensionConnection`、`ExtensionReadiness`、`ExtensionDisplayAction`、`ExtensionStatusProjectionV1`；§4.3.2 的 `ExtensionTarget` / `ExtensionConvergence`；§4.3.3 的 `InstallReference`、`InstallResult`、`PackageActionResult`、`ConnectorAuthFailure`；§4.2.1 的 `ExternalCandidate` 及两个导入 RPC 的入参/出参。`projectExtensionDisplay(readiness, enabled, installed, operation)` 按 §4.3.1 的固定顺序（tripped/failed → client_config_error → needs_api_key → needs_auth/auth_expired → authenticated+disconnected → connecting/unknown → enabled；disabled 先于 readiness）给出 `display.state/actions`；renderer→main 入参的严格解码器（未知键拒绝、`values` 只收字符串）。不依赖 main / ext 私有模块。 |
| `packages/schema/src/codepuppy-net-failure.ts`（同一调用链，必要） | 在既有闭集 `CodepuppyFailureCode` 中登记 OAuth 终态码 `invalid_client`、`unrecognized_client_id`、`access_denied`、`expired`、`cancelled`（`transport` 已有），供 core 写前缀、main/renderer 用同一个 `parseFailureCode` 读回；不另造第二种前缀格式。 |
| `packages/ui-mac/src/main/hub-view.ts` | ① 新增 `createActivePackageOperations()`：key=`(targetKey, scopeKey)`，已装包用 `packageId`，落库前用正规化 `installRefKey`，提交瞬间原子改绑到 `packageId`；每包串行队列、重复 `requestId` 加入同一结果；`run(target, kind, fn)` 只在真正开始时置非 idle、终态（含抛错）在 finally 清 idle；变化即广播。② 删掉 §2.2-A：`compute` 里不带 itemID 的 `pendingFor(directory)`（`:377`）与 `connectorPending`（`:389`）以及「核验未过 ⇒ reload-pending」兜底（`:398`）——核验未过只给 `installed` + 原因并标 `observation:"unavailable"`；`HubViewRow.state === "reload-pending"` 只在该包自身 operation 非 idle 时出现。③ 新增 `status(input?)` 生产 `ExtensionStatusProjectionV1[]`：账本（`readPackageLedgerStateV1`）× operations × 包授权（`readPackageAuthorizationV1`：缺必填密钥 ⇒ `needs_api_key`）× OAuth 实时（`PackageMcpOauthEngineV1.read`，实时 `needs_auth` 优先于存储的凭据）× MCP 实时（`verifyInstalledMcp`）× `HostCodeSupervisor.view`（自身无 operation 的 `pending` ⇒ `loaded:"unknown"` + `observation:"unavailable"` 并沿用上次已知稳态；`quarantined` ⇒ `tripped` ⇒ `startup_isolated`）；last-known-good 缓存键 `(packageKey, 组件 digest, runtimeGeneration)`，真实 disconnected/needs_auth/tripped/停用/卸载事件立即覆盖；冷启动无观测为 `unknown`。④ 主机侧 parentPort 分发新增 `codepuppy.hub.status`、`codepuppy.hub.diagnostics`、`codepuppy.hub.install-subject` 三条只读请求，`viewForAgent` 的技能 `agentNote` 作为附加输出字段保留在 status 应答上。 |
| `packages/ui-mac/src/main/codepuppy-sidecar-messages.ts`（同一调用链，必要） | 上述三条请求/应答的构造与严格解析（与现有 `hub.view` 同形）；`install-subject` 应答为 `{ok:true, subject, referenceDigest}` 或结构化失败码。 |
| `packages/ui-mac/src/main/reload-coordinator.ts` | `applyPackageMcp` 改收 `ExtensionConvergence`：`engine-ready` 才全量；`reload`/`mutation` 只带 `ExtensionTarget[]`，空 targets 为 no-op（§2.2-C）。`ledgerDelta` 额外返回按包归并的 `ExtensionTarget[]`（component→owner 按同一份账本映射）。`pendingFor` 保留为引擎级诊断，不再是卡片状态输入。 |
| `packages/ui-mac/src/main/package-mcp-activation.ts` | 新增纯函数 `packageMcpNamesFor(graphs, convergence)`：engine-ready 取全部适用 MCP，其余只取目标包/组件的 MCP。替代 `ext-ipc.ts:254-257` 的内联过滤。`createManagedMcpConvergence` 不变。 |
| `packages/ui-mac/src/main/ext-ipc.ts` | ① 删 §2.2-B 恒真分支 `pluginPackageStoreKey(graph) \|\|`，改调 `packageMcpNamesFor`；`setPackagesReload` 把 `ledgerDelta` 的 targets 传下去；`nativeSources.requestReload` 传真实 owner 而非 `items: []`。② 每个变更入口（目录安装、`installFromSource`、`installPackage`、`setPackageState`、`savePackageSecrets`、卸载、重连）经 `operations.run(target, kind, …)`；MCP 激活只收敛目标包。③ 注册 `extensions-*` IPC（校验 sender）：`status`、`install`（解析 `InstallReference`；提交后立即读授权，缺凭据即结束 installing 并回 `nextAction: prompt_api_key \| prompt_oauth`）、`saveCredentials`（只收包声明的 key、非空、加密写既有 secret resource；连接失败与「已保存」分开报）、`cancelPrerequisite`（不卸载、落 `needs_api_key/needs_auth`）、`reconnect`、`resetOAuthClient`、`discoverExternalCandidates`、`importSelectedCandidates`、`diagnostics`，以及 `extensions-status-changed` 推送。④ 卡片不再调用 `ext-host-code-view`（host-code 状态只经 projection）；该 handler 与 preload `hostCode.view` 若再无读者则一并删除。 |
| `packages/ui-mac/src/main/package-mcp-oauth.ts` | `read()` 同时返回 `integrationID`，projection 据此判 auth；新增 `resetClient(name)`：先 `integration.oauth.cancel` 结束进行中的尝试，再只删除**该集成**的 OAuth 凭据行（从 `integration.get(integrationID).connections` 取 credentialID，走既有 `credential.remove`），不碰其他服务。见偏离 D-2。 |
| `packages/ui-mac/src/main/host-code-supervisor.ts` | 状态行变化（attempt / trip / recover / 代次 ready）时调用注入的 `onChange`，让 projection 广播；`view()` 形状不变，`pending` 的映射在 projection 侧做（§2.2-E）。 |
| `packages/ui-mac/src/main/plugin-sources.ts` | `resolveInstallSource` 增加确定性市场坐标 `marketplace:<claude\|codex>:<owner>/<repository>#<plugin>` 的解析（解析成结构化 ref → 按适配器拉取该市场并重新验证 → 发 candidateId）；`package:*` 照旧查已验 catalog，不要求本 sidecar 先搜过；新增 `installSubjectFor(ref)` 给出 main 核实的名字/作用域/来源归属与 `referenceDigest`。 |
| `packages/ui-mac/src/main/ecosystem-import.ts` | 新增 `discoverExternalCandidates({source, scope})`：`claude` = `detectClaudePlugins` + `~/.claude.json` 的 MCP（删除 `detectExternalMcp` 读 `~/.config/opencode` 的分支）+ `~/.claude/skills`；`codex` = `~/.agents/skills`（复用 `detectExternal`）；每个候选经 `pluginSources.prepareCapture` 发不透明 `candidateId`，`componentCount` 取转换后包的组件数，`alreadyInstalled` 按 `installedPackageIdentity` 判。新增纯编排 `importSelectedCandidates(deps)`：解码去重 → 全部先准备（任一失败不提交、回 `invalid_candidate/source_changed/invalid_package`）→ 逐个提交 → 整批只做一次定向收敛；空选择回成功空集且不重载。见偏离 D-3。 |
| `packages/ui-mac/src/main/ecosystem-gate.ts` | 删除（`runGlobalEcosystemGate` 与 `ecosystem-gate.cases.ts` 的唯一调用点随启动弹窗一起退役）；`GLOBAL_GATE_VERSION` / marker 读写若无其他读者一并删除。 |
| `packages/ui-mac/src/main/index.ts` | 只做两件：删除 `:1513-1517` 的启动导入弹窗；把 `extensions` IPC 所需的依赖（projection 广播、`onStderr` 处登记 `[@codepuppy/ext] {"event":"secret-mask.failed"…}` 行到 diagnostics 有界环，闭集字段解码、只收设计允许的字段）接上。 |
| `packages/ui-mac/src/preload/{index.ts,types.ts}` | 新增 `ElectronAPI.extensions` 命名空间（上表 IPC 一一对应 + `onStatusChanged`），类型直接复用 shared 契约；不改 `toolPolicy` / `networkEgress` 段。 |
| `packages/core/src/mcp/oauth.ts`（已接管） | ① 回调 `error` / 令牌交换 / 注册（DCR）失败按 OAuth 结构化错误字段（回调 `error` 参数、SDK OAuthError 的 `errorCode`；`invalid_request` 只在描述为 provider 实际返回的 client_id 形式时归 `unrecognized_client_id`）归类，`message` 写成 `withFailureCode(code, 去敏短文本)`，不含 code/token/client secret；回调失败仍经既有 `Deferred.fail` 立即让 attempt 落 `failed`（`integration.ts` 不改）。② `:510` 握手 `clientInfo` 名称改为 Code Puppy。 |
| `packages/ext/src/hub-tools.ts` | ① `codepuppy_hub_status` 入参改 `{id?, kind?}`（均可选），读 main 的 projection，无参列出当前作用域全部已装包；`kind` 用 `EntryV2["kind"]` 枚举。② 新增 `codepuppy_diagnostics`（入参 `{}`，只读、`codemode:false`），并加入 `HUB_READ_ACTIONS` → `TIER_READ_ONLY_RESOURCES` / `isTierReadOnlyTool`。③ `submit` 用 `await bridge.resolveInstallSubject(ref)` 取 main 核实的主题写进 progress metadata，解析失败给 `undefined`（卡片显示「来源待核实」），不再依赖搜索缓存；安装后的状态句改读 projection 的 `display.state`。④ `hubInstallAsk` 不再因搜索缓存里没有而抛 `unknown entry`（未知 ⇒ `{}`）；另导出异步 `resolveHubInstallAsk(call, verified, resolve)` 供 Lane C 在 `policy/index.ts` 里替换同步调用（见风险 R-4）。 |
| `packages/ext/src/hub-bridge.ts`（同一调用链，必要） | 新增 `resolveInstallSubject(ref)`、`status(input)`、`diagnostics()` 三个 parentPort 请求；删除 `remember()` 搜索主题缓存与同步 `installSubject`（Lane C 切换后）。 |
| `packages/ui-mac/src/renderer/services/engine-mcp-signin.ts` | `authenticateMcp` 遇 `oauth.connect` 抛错（DCR/发现失败）或 `status === "failed"` 立即结束，不再轮询；用 `parseFailureCode` 把 message 映射为 `ConnectorAuthFailure` 随结果返回；`cancelled` 单列。 |
| `packages/ui-mac/src/renderer/extensions/ext-ipc.ts` | 增加 `extensions` 命名空间的唯一 renderer 入口（与 `extIpc` 同一咽喉）。 |
| `packages/ui-mac/src/renderer/extensions/use-extensions.ts` | store 增 `projections`（订阅 `extensions.onStatusChanged` 后整份替换），卡片/详情只读它；`hubRows` 只留目录浏览用途。 |
| `packages/ui-mac/src/renderer/extensions/extension-hub.tsx` | 删 §2.2-D：`:1790-1843` 的本地 spinner 推导整体换成读 projection 的 `display.state` 与 `operation`（只有 operation 非 idle 才转圈）；删 `:1855-1857` 的 `RuntimePluginRow` 分支（§2.2-E），host-code 包与声明式包同一行组件；目录卡片的「正在安装」只看 operations 的 `installRefKey`；「添加 ▾」菜单加「从本机其他工具导入」，打开标准 `Sheet` 抽屉（来源 Segmented：全部/Claude Code/Codex，表格列 名称/来自/组件，默认全不选，`alreadyInstalled` 置灰，组件数 `tabular-nums`）。 |
| `packages/ui-mac/src/renderer/extensions/extension-detail.tsx` | 「账户」×「工具」两行分开显示（`#hub-stage-status`），按 `display.actions` 渲染按钮；安装返回 `prompt_api_key` 时当场开密钥 Dialog（password 输入、主按钮「保存并启用」、`credential_rejected` 原位提示并保留输入、取消 ⇒ `cancelPrerequisite`）；`prompt_oauth` 时开授权 Dialog（「去授权」→ 等待态「等待浏览器完成授权」，含「重新打开浏览器」「取消」，回调地址粘贴收进单行折叠；`ConnectorAuthFailure` 到达即换失败态：原因 + 「重置授权配置并重试」/「重试」/「复制诊断码」）。 |
| `packages/ui-mac/src/renderer/extensions/package-account-dialog.tsx` | 复用为 API Key 对话框的壳（若字段不够则在本文件内扩，不新造第二个密钥框）。 |
| `packages/ui-mac/src/renderer/extensions/runtime-plugins.tsx` | 退役 `useRuntimePlugins` 驱动的 `RuntimePluginRow` / `RuntimeQuarantineBanner` 状态推导；保留 `HostCodeConsentDialog` 与停用/重新启用动作，状态读 projection。 |
| `packages/ui-mac/src/renderer/extensions/package-copy.ts` | 新增状态词与对话框文案（待配置 / 待授权 / 已授权 · 工具未连接 / 已启用 / 启动异常（已隔离） / 正在安装 / 正在连接工具 / 授权失败原因）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/background-problem-watcher.tsx` | 包连接器的问题条目改由 `extensions.status()` 的 `display.state`（needs_auth / needs_config / authorized_disconnected / startup_isolated / error）产生，`enabled` 即 `resolveProblem`；`mcp.list` 直读分支删除；连接器启动准备快照只留给不在 projection 里的保留服务（文档运行时），同一连接器不出两条。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/cards/tool-card-model.ts` | `hubToolActionOf` 在快照缺席但持久化 identity 为随包 `codepuppy_hub_install` / `codepuppy_hub_create` 时仍认作安装卡；安装主题未核实时来源行为「来源待核实」，不落「位置未知」、不伪造本地来源。 |

### 顺序

1. **单元 1 — 投影契约与 main 唯一生产者（§2.2 A/B/C/E）。** 落 `extension-status-projection.ts`、`hub-view.ts`（operations + 删 reload-pending 兜底 + `status`）、`reload-coordinator.ts`、`package-mcp-activation.ts`、`ext-ipc.ts`（恒真分支、操作包裹、`extensions.status` 与推送）、`host-code-supervisor.ts`（onChange）、`package-mcp-oauth.ts`（`read` 带 integrationID）、preload `extensions.status/onStatusChanged`。红先行：先在 `hub-view.test.ts`、`reload-coordinator.test.ts`、`package-mcp-activation.test.ts` 写旁观包用例并看它们红，再改实现；同一提交改写 `hub-view.test.ts` 里编码旧行为的两条（`:220` 在途 ⇒ reload-waiting、`:431` 核不了 = 待重载）。跑：上述三文件 + `extension-status-projection.fast.test.ts` + `host-code-supervisor.test.ts` + `ext-ipc.test.ts`，ui-mac typecheck。
2. **单元 2 — 授权终态、重置、导入入口与助手工具。** 落 `codepuppy-net-failure.ts` 码登记、core `mcp/oauth.ts`、`package-mcp-oauth.ts` `resetClient`、`ext-ipc.ts` 其余 `extensions.*`（install / saveCredentials / cancelPrerequisite / reconnect / resetOAuthClient / discover / import / diagnostics）、`plugin-sources.ts`、`ecosystem-import.ts`、删 `ecosystem-gate.ts` 与 `index.ts` 启动调用（同提交改 `boot-dangling-onboarding-wiring.test.ts:85`）、`index.ts` diagnostics 环、`codepuppy-sidecar-messages.ts`、ext `hub-bridge.ts` / `hub-tools.ts`。红先行：`mcp-oauth.test.ts` 回调 `invalid_client` 用例、`package-mcp-oauth.wiring.test.ts` 重置用例、`hub-tools.test.ts` 未搜过的 `package:*` 用例。跑：`packages/core/test/mcp-oauth.test.ts`、`package-mcp-oauth.wiring.test.ts`、`plugin-sources.test.ts`、`ecosystem-import.test.ts`、`boot-dangling-onboarding-wiring.test.ts`、`packages/ext/src/hub-tools.test.ts`、`hub-view.test.ts`（sidecar 分发段），core / ext / ui-mac typecheck。
3. **单元 3 — renderer 四阶段与四处同源。** 落 `engine-mcp-signin.ts`、`renderer/extensions/{ext-ipc.ts,use-extensions.ts,extension-hub.tsx,extension-detail.tsx,package-account-dialog.tsx,runtime-plugins.tsx,package-copy.ts}`、`background-problem-watcher.tsx`、`tool-card-model.ts`。跑：`engine-mcp-signin.test.ts`（新，模块名）、`extension-hub.browser.test.ts`、`runtime-plugins.test.ts`、`background-problem-watcher.test.ts`、`tool-card-model.test.ts`、`ext-ipc-chokepoint.test.ts`、`use-extensions-ipc.test.ts`，ui-mac typecheck；返回前跑一次更宽的相关集（mock 了 `hub-view` / `reload-coordinator` / `ext-ipc` / `hub-bridge` 导出的测试，用 grep 找出并列出），并用 `affected-tests --list` 给出范围行。

### 风险

- **R-1 旧状态消费者遗漏。** `HubViewRow.state === "reload-pending"` 与 `ext-host-code-view` 还有其他读者（`hub-install-card.tsx`、`native-sources` 的 pending 判据、自动化宿主的 `automationSidecar`）。单元 1 用 `grep -rn 'reload-pending\|hostCode.view\|pendingFor'` 列全读者，逐一改读 projection 或确认它读的是引擎级诊断；`hub-view.test.ts` 的 I4（定制中心与 agent 同档）用例保持绿。
- **R-2 last-known-good 冒充当前执行事实。** 展示缓存只给 `observation:"unavailable"` 的上次观测，执行始终走真实 registry；projection 测试含「引擎换代后旧 connected 只作 unavailable 展示」与「真实 needs_auth 立即覆盖缓存」两条。
- **R-3 OAuth 失败归类过宽。** 只按结构化 OAuth 错误字段归类，未识别的一律 `transport`/原样、不猜；`mcp-oauth.test.ts` 断言 message 不含回调 code、token、client secret。外部浏览器网页内的报错应用读不到，授权框保留取消 / 重新打开浏览器 / 重置授权配置 / 折叠粘贴四个入口（AC-03 原文）。
- **R-4 与 Lane C 的接缝。** 审批卡上的主题由 `policy/index.ts:600` 的同步 `hubInstallAsk` 取得，该文件归 Lane C。本段保持 `hubInstallAsk` 同步签名不变（只去掉未知即抛），另导出异步 `resolveHubInstallAsk`；Lane C 在其 `execute.before` 改动里改为 `await resolveHubInstallAsk(...)` 并在确认前保存显示快照。两段合并后由后落地者删掉同步版本与 `hub-bridge.ts` 的 `installSubject`。若 Lane C 先落地而未调用异步版本，审批卡对未搜过的 ID 显示「来源待核实」而不是报错——行为安全，非阻断。
- **R-5 首启导入入口退役的连带。** 旧弹窗还会一次性导入全局 `~/.claude/CLAUDE.md`；样张 `#hub-import` 只列插件包，本段抽屉不提供指令文件导入。记为遗留观察，不在本段补。
- **R-6 体量。** 三个单元合计约 25 个文件；若单元 1 超过预期时间一倍，按规则提交已完成部分并返回。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-03 仅目标包转圈 | `packages/ui-mac/src/main/hub-view.test.ts` 新增「安装 P 期间：在途 reload-waiting、Q 的 MCP 核验超时、host-code 代次 pending 三种情况下 Q 的 operation 恒为 idle、HubViewRow 不为 reload-pending」 | integration：受影响 PR 与夜间 | 恢复 `:377/:398` 的 `pendingFor` 兜底后 Q 落 reload-pending，用例红（单元 1 先红后绿） |
| AC-03 单包定向收敛 | `packages/ui-mac/src/main/package-mcp-activation.test.ts`「reload 带 [P] 只返回 P 的 MCP 名；空 targets 返回空；engine-ready 返回全部」；`reload-coordinator.test.ts`「报告 reloaded 时 applyPackageMcp 收到该代的 targets，空 items 不广播」 | integration：受影响 PR 与夜间 | 恢复 `pluginPackageStoreKey(graph) \|\|` 后所有 V2 包都被选中，断言红 |
| AC-03 host-code 旁观包与启动隔离 | `packages/ui-mac/src/shared/extension-status-projection.fast.test.ts` 表驱动：无自身 operation 的 host-code `pending` ⇒ operation idle、display 非 connecting；`quarantined` ⇒ `startup_isolated` + actions `details/retry`；`host-code-supervisor.test.ts` 新增 trip/recover 调用 onChange | fast；integration | 映射回旧「pending ⇒ 正在启用」或不广播时断言红 |
| AC-03 四处同源与状态顺序 | `extension-status-projection.fast.test.ts` 顺序表：实时 needs_auth 盖过存储凭据 ⇒ `needs_auth`；已授权 + disconnected ⇒ `authorized_disconnected` + `reconnect`；缺必填 key ⇒ `needs_config` + `configure`；混合包任一组件未连上不判 enabled；`background-problem-watcher.test.ts` 用同一份 projection 夹具断言问题条目与列表同一状态词、`enabled` 时移除 | fast；integration | 改顺序或让 watcher 自读 `mcp.list` 时同一连接器两处状态不一致，断言红 |
| AC-03 缺凭据当场弹窗、取消落待配置/待授权 | `packages/ui-mac/src/renderer/extensions/extension-hub.browser.test.ts` 新增：`install` 回 `prompt_api_key` ⇒ 密钥对话框打开、卡片不转圈；取消 ⇒ 卡片「待配置」+「填写密钥」；`prompt_oauth` 取消 ⇒「待授权」+「去授权」；`saveCredentials` 回 `credential_rejected` ⇒ 原位提示且输入保留 | integration（browser）：受影响 PR 与夜间 | 不按 `nextAction` 开窗或取消后仍转圈时断言红 |
| AC-03 协议报错立即结束 + 重置 | `packages/core/test/mcp-oauth.test.ts` 在「reports a rejected token exchange」旁加：回调 `error=invalid_client` ⇒ attempt 立即 `failed`、message 以 `[codepuppy:invalid_client]` 开头且不含 code/token；`engine-mcp-signin.test.ts`（新，模块名）：`status=failed` 首次轮询即返回 `ConnectorAuthFailure`、connect 抛错不进入轮询；`package-mcp-oauth.wiring.test.ts`：`resetClient` 先 cancel、只删该集成的 OAuth 凭据行、其他集成行不变 | integration（core 用 `core+mcp-oauth` 运行器）；fast | 去掉前缀或继续轮询时首轮断言红；删全表或不 cancel 时重置断言红 |
| AC-03 `codepuppy_hub_install` 稳定 ID 与卡片归属 | `packages/ext/src/hub-tools.test.ts`：未调用过搜索的 `package:*` ID 安装不抛 `unknown entry`、progress metadata 带 main 核实的 `install` 主题；解析失败时无主题且不抛；`plugin-sources.test.ts`：`marketplace:claude:<owner>/<repo>#<plugin>` 解析为结构化 ref、非法坐标返回 undefined；`tool-card-model.test.ts`：无快照的随包安装调用仍为安装卡，未核实主题显示「来源待核实」而非「位置未知」 | integration；integration；integration | 恢复搜索缓存依赖后未搜 ID 抛 unknown entry；恢复快照必需判定后落通用卡与「位置未知」，各自断言红 |
| AC-02 启动不弹导入框；显式导入 | `packages/ui-mac/src/main/boot-dangling-onboarding-wiring.test.ts`（改 `:85` 处）：启动接线不再出现 `runGlobalEcosystemGate`；`ecosystem-import.test.ts`：`discoverExternalCandidates({source:"claude"})` 不读 `~/.config/opencode`、`alreadyInstalled` 正确、默认无勾选状态不入候选；`importSelectedCandidates` 任一准备失败零提交、N 个选中只调用一次收敛、空选择不收敛 | integration：受影响 PR 与夜间 | 恢复启动调用或 opencode 分支、或逐包收敛时断言红 |
| AC-02 host-code 熔断显示 | 同「host-code 旁观包与启动隔离」一行；真机冷启动（≥150 组件 + 坏 host-code 包）的启动耗时与工作台可用记一次性命令与输出，归 Slice 整合验收 | fast；one-time：记录命令 | 见上 |
| AC-01 `codepuppy_hub_status` 无参列出 / `codepuppy_diagnostics` | `packages/ext/src/hub-tools.test.ts`：`codepuppy_hub_status({})` 返回桥上全部已装 projection、`{kind:"mcp"}` 只留 MCP、未知 id 只答无匹配；`codepuppy_diagnostics({})` 输出只含 `version/channel/os/shell?/extensions/diagnostics`，夹具里注入的路径、secretRefs、token 不出现在输出；`TIER_READ_ONLY_RESOURCES` 含 `plugin:*:codepuppy_diagnostics` 且 `isTierReadOnlyTool` 为真 | integration：受影响 PR 与夜间 | 入参仍要求 id、或诊断透传原始字段、或未入只读档时断言红 |
| 全部 | `bun run --cwd packages/ui-mac typecheck`、`bun run --cwd packages/ext typecheck`、`bun run --cwd packages/core typecheck`；`affected-tests --list` 范围行 | one-time：记录命令与输出 | — |

### 偏离记录

- 2026-12-07 · **D-1（需编排器裁定，接缝增补）** · §4.3.3 冻结的 `ExtensionOperations` 没有让 main 得知 renderer 发起的 OAuth 尝试结果的通道，而 §4.3.1 的 `client_config_error` 要由 main projection 产出（四处同源）。计划增补一个窄 RPC `extensions.trackOAuthAttempt(PackageScopeKey & { componentId; integrationID; attemptID })`：renderer 只交尝试身份，main 自己用 `integration.oauth.status` 读到终态再写 projection（renderer 不自报令牌状态）。替代方案：不增补，`ConnectorAuthFailure` 只活在授权对话框里，projection 对该连接器显示 `needs_auth`（`client_config_error` 分支暂无生产者）。推荐前者。· 本计划提交。· **裁定：批准**（续派 r1）：增补 `extensions.trackOAuthAttempt`，renderer 只交尝试身份，main 自己读 `integration.oauth.status` 并投影 `client_config_error` 与终态授权。
- 2026-12-07 · **D-2（机制差异，接口不变）** · §4.3.3 写「清除 `Credential.Service` 记录中的 `metadata.client`」；引擎公开面 `credential.update` 只收 `label`（`packages/protocol/src/groups/credential.ts:33-36`），不改 protocol 就无法只清子字段。计划改为删除**该集成**的 OAuth 凭据行（`credential.remove`，`:61`）：同样丢弃旧 DCR 客户端，下一次授权重新注册；代价是该连接器的旧令牌一并删除（重置后紧接着就重新授权）。其他服务凭据不动。· 本计划提交。· **裁定：批准**（续派 r1）：先 `integration.oauth.cancel`，再只 `credential.remove` 该集成的 OAuth 凭据行。
- 2026-12-07 · **D-3（需编排器裁定，文件范围）** · §4.2.1 要求选中包「一个 packages.db 事务提交、发布一个 revision」；多包单事务需要改 `install-from-source.ts` 与 `packages-store/`，不在本段文件清单内。计划按清单内能做到的最小形态：全部先准备、准备失败零提交、逐包提交、整批只收敛一次；中途 I/O 失败会留下已提交的前几个包（各自状态如实可见）。若要严格单事务，需授权上述两个文件。· 本计划提交。· **裁定：批准最小形态**（续派 r1）：`packages-store/` 不动；全部先准备并校验，任一准备失败零提交；再逐个提交，整批至多一次定向收敛；`install-from-source.ts` 授权可选的窄 `deferConvergence`。
- 2026-12-07 · **R-4 裁定：批准**（续派 r1）· 同步 `hubInstallAsk` 保留、未缓存 ID 不抛；`ext/src/hub-tools.ts` + `ext/src/hub-bridge.ts` 导出异步 `resolveHubInstallAsk`，由编排器交给 Lane C。
- 2026-12-07 · **U1-a（实现比计划少改一个文件）** · `host-code-supervisor.ts` 不改：`main/index.ts` 构造它时已注入 `changed()`，状态行变化时已发 `ext-hub-view-changed`。`extensions.onStatusChanged` 复用这条既有推送（与 `ext.onHubViewChanged` 同一频道），不另开第二条广播。projection 推送由 `ActivePackageOperations.onChange` → 既有 `notifyHubViewChanged` 发出。· 单元 1 提交。
- 2026-12-07 · **U1-b（测试桩登记）** · preload 新增顶层能力 `extensions` 后，`component-stub-parity.typecheck.ts` 要求共享桩表态；在 `test-component/preload-stub.ts` 的「刻意不提供」③ 类登记 `extensions`（Hub / 问题提醒的 cases 自己注入）。该文件不在原清单，仅登记一行键名。· 单元 1 提交。
- 2026-12-07 · **U1-c（测试替身补字段）** · `HubViewService` 新增 `status()` 后，`unattended-run.engine.cases.ts` 的手写 view 替身补 `status: async () => []`（仅类型满足，不改用例）。该 cases 文件需要真引擎，本轮只以 ui-mac typecheck 覆盖。· 单元 1 提交。
- 2026-12-07 · **U2-a（文件范围，同一调用链）** · 新工具 `codepuppy_diagnostics` 的说明文字与 `codepuppy_hub_status` 的可选参数写在 `packages/ext/src/context-injection.ts` 的 `TOOL_TEXT`（工具文字的唯一真源，随包工具清单 `bundled-tools.json` 也由它派生），并用 `--write` 重生 `context-injection-inventory.snapshot.txt`；`HUB_READ_ACTIONS` 多一项后，`bootstrap-launch-parity.record.json` 里只读档规则按同一顺序机械补 7 处（该 engine cases 需真引擎，本轮未跑）。这三个文件不在原清单。· 单元 2 提交。
- 2026-12-07 · **U2-b（实现形态）** · `ecosystem-gate.ts` 与 `ecosystem-gate.cases.ts` 删除，`subprocess-cases.test.ts` 与 `.gate-tests` 去掉对应条目。`detectExternalMcp` 的 OpenCode 分支保留在函数里（其既有用例照旧），导入抽屉只取 `ecosystem === "claude"`，OpenCode 全局配置不再作为导入来源。全局 marker 读写（`GLOBAL_GATE_VERSION` 等）随弹窗一并删除。· 单元 2 提交。
- 2026-12-07 · **U2-c（D-3 落地）** · `install-from-source.ts` 只加可选 `deferConvergence(request)`：批量导入里每个安装跳过各自的连接器收敛（技能内容重载不受影响），整批提交后 `importSelectedCandidates` 只做一次定向收敛；准备 / 校验任一失败零提交。· 单元 2 提交。
- 2026-12-07 · **U2-d（接口细节）** · `InstallReference` 的 `marketplace` 字段取 `<claude|codex>:<owner>/<repository>`，与 `plugin` 合成坐标 `marketplace:<…>#<plugin>`，只认两个官方市场。密钥遮盖诊断的解码器放在 `codepuppy-sidecar-messages.ts`（纯模块，可单测），`index.ts` 只在两处 sidecar `onStderr` 登记。· 单元 2 提交。
- 2026-12-07 · **U2-e（观察，未改）** · core `mcp/oauth.ts` 的 `CLIENT_METADATA_URL` 仍指向 opencode.ai（CIMD 客户端元数据文档）；本段只改了握手 `clientInfo` 名称。是否换成 Code Puppy 自己发布的元数据文档是独立决定，交回意图。· 单元 2 提交。
- 2026-12-07 · **U3-a（单元 3 部分交付）** · 本轮落地：renderer 经 `extensionsIpc()`（与 `extIpc` 同一咽喉文件）读 main 投影；`use-extensions` 的 store 加 `projections`，随既有 `ext-hub-view-changed` 推送整份替换；`extension-hub` 包行状态先读投影 —— 只有本包自己的 operation 非 idle 才转圈，`connecting` 是静态文字，`authorized_disconnected` / `needs_config` / `needs_auth` / `startup_isolated` 各有中文状态词（`package-copy.ts` 的 `EXTENSION_STATE_COPY`）；没有投影的宿主回到旧推导，但删掉「连接器 pending ⇒ 正在生效」这一支（§2.2-D）。`engine-mcp-signin` 在尝试终态立即结束并带登记码，尝试身份经 `onAttempt` 交给调用方转 `trackOAuthAttempt`。`hub-three-pages.cases.ts` 加旁观包用例（旧 renderer 下红），`subprocess-cases.test.ts` 期望数 61→62。**未落地、交回续派**：导入抽屉 `Sheet` 与「添加 ▾ → 从本机其他工具导入」菜单项、详情页「账户 × 工具」两行与 API Key / OAuth 四阶段对话框（含 `trackOAuthAttempt` 调用点）、`RuntimePluginRow` 分支退役、`background-problem-watcher` 改读投影、`tool-card-model` 的「来源待核实」兜底。· 单元 3 提交。
- 2026-12-07 · **U3-b（单元 3 补齐）** · 导入抽屉 `external-import-sheet.tsx`（「添加 ▾ → 从本机其他工具导入」才读本机候选，打开时不勾、已安装不可选、只交候选编号）；详情页两行状态 `package-stage.tsx` 与 `PackageApiKeyDialog` / `PackageOAuthDialog`（尝试身份经 `trackOAuthAttempt`，终态立即停转，取消调 `cancelPrerequisite`）；`RuntimePluginRow` 与会话隔离横幅只读投影（`runtimePluginState`；横幅改读 `extensions.status()`）；问题入口改读投影、已装包的连接器不再按 `mcp.list` 推第二遍；时间线安装调用无快照时画「来源待核实」卡且不读其安装元数据。**偏离两条**：① 目录包安装仍走带门控的 `ext-install-package`（已有生命周期判据），装完的下一步读同一份投影（`stageNextAction`，与 `InstallResult.nextAction` 同一组事实）而不是改走 `extensions.install`；② 问题入口的「去授权 / 填写密钥」经 `openPackageManagement(…, stage)` 带到管理页再开对话框，不在入口里另起一套授权框。期望数：`hub-three-pages` 62→64、`package-account-dialog` 14→17。· 单元 3 续派提交。
