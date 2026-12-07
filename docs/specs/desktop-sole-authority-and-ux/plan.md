---
id: PLAN-desktop-sole-authority-and-ux
title: Code Puppy 唯一配置权威、标准扩展安装授权流与桌面交互收敛实施计划
summary: 覆盖 impharaon/alpha-code#1994 的分段实施；Slice 1（Lane A）交付唯一权威与上游感知闭集、运行快照单次索引与声明式坏包隔离、输出脱敏七点故障隔离。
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
