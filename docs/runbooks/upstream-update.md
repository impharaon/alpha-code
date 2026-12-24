---
id: RUNBOOK-upstream-update
summary: 上游更新按权威登记与闭集能力准入保持 Code Puppy 唯一权威，包含内置技能、插件、工具命名空间的收纳蒸馏与项目配置复核 SOP
title: Upstream update — keep Code Puppy authority
kind: runbook
status: active
owners:
  - Code Puppy maintainers
last_reviewed: 2026-12-07
review_after: 2027-11-09
---

# 上游更新 runbook:Code Puppy 权威一项不丢

规则在 [ADR-048](../../docs/decisions/ADR-048-upstream-updates-never-regress-codepuppy-authority.md):
三层权威怎么划、已拿回的权威为什么只许换接法、谁能退役。本文只写每次上游更新前、中、后要做的事。
同步机制本身(信任域、接管清单、合并形状)见 [upstream-integration.md](../architecture/upstream-integration.md)
与 [ci.md](ci.md) §4。

## 什么时候用

| 场景 | 谁做 | 本 runbook 用到哪段 |
| --- | --- | --- |
| 每日同步(`sync-upstream.yml`)自动跑 | 机器 | 只靠登记册测试拦(ADR-048 决定 4);它红了 → 按「中」一段人工处理 |
| 受审上游集成(同步报 `takeover upgrade review required`) | 人 | 前 / 中 / 后 全部 |
| 上游版本或依赖升级 | 人 | 前 / 中 / 后 全部 |
| 引擎换代(ADR-037) | 人 | 前 / 中 / 后 全部,另加 ADR-037 的能力清点 |
| 前端钉版前移(ADR-034 月更 bump) | 人 | 前 / 中 / 后 全部;界面一项是重点 |

登记册(`docs/architecture/codepuppy-authority-registry.*`,`#1666` 交付)落地之前,下文「拉出登记册」一步改为人工汇总三处:
接管清单(`bash scripts/north-star-guard.sh --print-takeover`)、ADR-033 / 035 / 038 / 041 / 042 / 043 各自拿回的决定、
`packages/ext` 与 `packages/ui-mac` 主进程握住的决定。

## 前:列出这次会碰到哪些权威

1. 定本次上游 SHA,算出上游这次改了什么:

   ```bash
   UP=<本次上游 SHA>
   BASE=$(git merge-base origin/alpha "${UP}")
   git diff --name-only --no-renames "${BASE}" "${UP}" -- $(bash scripts/north-star-guard.sh --print-takeover)
   ```

   第二条命令的输出 = 上游改到的接管路径(与同步的 `Takeover intake check` 同一套 pathspec 语义)。空输出不等于没碰到权威:
   L0 握住的权威(插件钩子、配置注入、主进程决定)不在接管清单里,要按下一步逐条对。

2. 拉出登记册,逐条判这次上游改动是否触及它的握法(钩子签名变了、接口改名、文件删除、默认值变了、新开关会绕过它)。
   每条触及的权威写进「权威保持表」(格式见「后」一段),先填前三列。

3. 列出上游这次的新增能力:新工具、新实验开关、新接口、新界面。每项先标记 ADR-048 决定 2 第三层的交界动作(见「中」第 4 步)。

## 中:每一项权威在新上游上怎么握住

1. **逐项写握法。** 权威保持表的每一行都要写「在新上游上怎么握住」和守它的测试名;测试必须带反向臂 —— 拿掉 Code Puppy 的机制、
   让上游默认接管,测试必须红。先跑一次反向臂确认它会红,再跑正向。

2. **只许换接法。** 可以沿 ADR-029 阶梯降到更轻的接缝(L3 → L0),不许交回上游默认。上游删了承载它的文件,就在新上游的对应位置重新拿回。

3. **界面保持当前正式版。**
   - 界面只有 `packages/ui-mac/src/renderer` 一份(ADR-056);上游 `packages/{app,ui,session-ui}` 前进不改界面长相,
     renderer 也不 import 它们。
   - 打包后各界面截图,与当前正式版同一界面逐张比对;差异只允许 owner 裁定过的项(写明裁定出处)。

4. **新增能力按交界动作逐项标注。** 每项写清落在哪一类,没有动作的写「无」:

   | 新增能力 | 要在界面出现? → 用 Code Puppy 界面 | 新工具? → 工具身份账本(ADR-041)登记 | 花钱或用凭据? → 经 Code Puppy 平台 | 实验开关? → 保持关,开哪项由 owner 定 |
   | --- | --- | --- | --- | --- |

   上游新界面不直接进;新工具未登记就让它对用户可用,按 ADR-041 是未知身份。
   内置插件、`skill://*`、工具 namespace、内置命令模板（`Command.list()`）、内置助手提示与 SystemPart 必须同时按本文「上游内置技能、插件、工具命名空间收纳与能力蒸馏 SOP」盘点，不能只核 provider 黑名单。

5. **界面数据约定在新引擎上重新核一遍。** renderer 经原生 `@opencode/client` 直接读引擎(`packages/ui-mac/src/renderer/services/`
   的 engine-client / engine-events / engine-shapes / engine-approvals / engine-mcp-signin,ADR-056),没有翻译层。引擎每进一次:
   - 跑 `packages/ext/src/upstream-probes/` 的上游行为探针(每条标题点名依赖它的 Code Puppy 文件)与 `packages/ui-mac/src/main/*.engine.test.ts`
     真引擎用例;
   - 红了先分清是引擎改了形状(改对应 service)还是界面多了依赖(用户可见的部分交 owner,ADR-048)。
   - `packages/cli` 与 `packages/tui` 的测试不跑,也不为它们新增接管:我们不发布这两个包。它们的测试没有隔离,直接跑会碰到本机真实的
     `~/.local/share/opencode`;`scripts/engine-smoke.sh` 起 CLI 时自带隔离,不受影响。

6. **握不住就停。** 任何一项在新上游上握不住(钩子没了、接口不给、只能改上游文件而阶梯又上不去),立即停下,把这一项交 owner:
   哪项权威、为什么握不住、可选做法与用户看到的差别。不先合、不写「后续再补」、不在登记册里自己标退役。

## 后:合并前必须成立

1. 登记册测试绿(本地门);改动若触及每日同步,确认同步候选 job 也跑到了它。
2. 截图比对完成,差异全部有 owner 裁定出处。
3. PR 正文贴「权威保持表」:

   | 权威(登记册条目) | 这次上游改动怎么碰到它 | 原握法 | 新握法(阶梯级 + 位置) | 测试名(含反向臂) | 结果 |
   | --- | --- | --- | --- | --- | --- |

   没碰到任何权威的更新,也要写一行「本次上游改动未触及登记册条目」,并附「前」第 1 步两条命令的输出行数。

## 审查拦截

方案审、代码审按下表逐项核对;命中任何一条直接拦,不进入讨论。

| 形态 | 为什么拦 |
| --- | --- |
| 前端钉版改指与引擎相同的上游 SHA,或前端补丁被清空 / 重生而界面随之改变 | 界面属 Code Puppy 权威,以当前正式版为准 |
| 改用上游界面,或界面与当前正式版不一致且没有 owner 裁定 | 同上 |
| 某项权威「退回上游默认」「交给 OpenCode」,或从登记册 / 接管清单消失而没有新握法与测试 | ADR-048 决定 3 |
| 登记册条目被删除,或被标为退役而没有 owner 原话 | ADR-048 决定 3、4 |
| 新测试没有反向臂,或反向臂没实跑过 | 不会失败的测试不算证据 |
| 上游实验开关被打开而没有 owner 决定 | ADR-048 决定 2 第三层 |
| builtin plugin / skill:// / namespace 未分类，或只禁用 raw 技能/工具而未收纳其有效能力 | 本文闭集准入与蒸馏 SOP；ADR-005 的四层同步 |

## 反例(形态)

- **「前端跟引擎同一个 SHA」。** 换代方案把前端钉版改指新引擎的上游 SHA、清空 Code Puppy 前端补丁,理由是「前端与引擎同一代次」。
  结果是用户界面换成上游新界面。正确做法:钉版与补丁保持当前正式版,只改让界面连上新引擎的数据与连接层。
- **「能退回 L0 的退回」。** 方案里「先判能不能退回 L0」本意是换更轻的接法,被读成可以把权威交回上游默认,接管清单里的条目随之删除。
  正确做法:退回 L0 之后,这项决定仍由 Code Puppy 做,登记册条目保留,握法改写为 L0 机制,测试带反向臂。

## 项目配置闸门升级复核(ADR-049)

以下清单来自已冻结实施计划 §5.1;接管范围和边界见 [ADR-049](../../docs/decisions/ADR-049-project-opencode-config-behind-trust.md)。上游改到这些文件时逐项核对,运行核心升级判据和登记册里的相关证明,不得把字段或读取点交回默认放行。

| 文件 | 复核什么 |
| --- | --- |
| `config.ts` | `load()` 返回的分类与顺序(托管策略最先;闸门文档插在其后);`loadFile` 的流程(读 → 替换 → `parseInfo` → `Document`);`reload()` 的发布条件(深度相等就丢弃,`:409`);`Options.project` 的语义;条目种类有没有新增 |
| `config/discovery.ts`(未接管,依赖它) | 向上遍历与全局根排除(`:78-81`、`:121-126`);`direct` / `project` 两组的构成 |
| `config/normalize.ts`(未接管) | v1 写法的读取点;隐含生成的字段(`:137-154`) |
| `skill.ts` | `sources()` 的解析规则与签名;读取点是不是仍然只有 `SkillFile.parse` |
| `agent.ts` | `legacySources` 的目录与 `primary`;`agentKeys` / `nativeKeys` 与 v1 / v2 的判定;解码输出的形状 |
| `command.ts` | md 解码;`evaluateTemplate` 的插值正则与流程;命令有没有新的控制字段 |
| `config/markdown.ts`、`plugin/module.ts`、`config/plugin/source.ts`、`plugin/internal.ts`(未接管) | gray-matter 的版本与引擎表;`sanitize` 仍然导出;`plugin.use` 判定点与它比较的目标串;目录插件的目标保留发现时的路径;受保护的内置插件集合 |

## 上游内置技能、插件、工具命名空间收纳与能力蒸馏 SOP

适用每日 `sync-upstream.yml`、手动 upstream bump、引擎升级与种子钉版前移。
这是 ADR-048 的能力保持程序，四层感知遵循 [协调仓 ADR-005](https://github.com/impharaon/alpha-work/blob/11c8b74/governance/ADR-005-harness-capability-agent-perception.md)。
共享契约与逐节蒸馏矩阵在 [DESIGN-desktop-sole-authority-and-ux §4.1](../specs/desktop-sole-authority-and-ux/design.md#41-唯一配置工具归口与上游能力蒸馏br-01)。
该设计当前为 draft；以下约定说明机器门的目标契约，不声称 `a8e52b1b6e` 已部署此门。

### 漏洞来源与准入全集

V2 升级时遗漏不是“少加一个黑名单字符串”：
`packages/ui-mac/src/main/codepuppy-config-injection.test.ts:371-374` 在 `a8e52b1b6e` 只比较
`ProviderPlugins`（去 Console）加 models.dev / wellknown / browser；
本 runbook 原「中」第 4 步也只问新工具，没有内置技能、非 provider 插件、namespace 与 SystemPart 列。
于是 `plugin/internal.ts:253,267-268` 的 `opencode.skill`、`opencode.tools`、资源插件仍进了 hosted 注册。

权威登记对象为 **`UPSTREAM_PERCEPTION_DISPOSITIONS`**，位于本仓的上游能力登记属主；
实现不得把本表当 runtime 数据加载，不另建 Markdown 活动追踪台账。闭集必须覆盖：

- `packages/core/src/plugin/internal.ts` 的 pre/post **展开后全部插件**，含 providers、websearch、optimize、外部 browser 的实际 ID，以及 hosted 过滤前 Console；
- 内置注册的全部 `skill://*`（含内容正文与注册 description；注意区分用户已同意的远端 MCP `skill://mcp-*` 与本地内置 `skill://*`）；
- 实际 core 工具集合的全部 namespace（无 namespace 以固定键 `<default>` 表示），以及插件注入的 SystemPart、说明、权限动作、内置 `Command.list()` 模板（如 `initialize.txt`、`schedule.txt`）、内置 `Agent` 提示文本与 MCP OAuth `clientInfo` 元数据。

每项存 `capability:{kind,id,surfaceDigest}` 与如下恰一种 disposition；禁止 wildcard、前缀默认值或未分类 fallback：

```ts
type UpstreamDisposition =
  | { kind: "absorb-to-codepuppy-skill"; targetSkill: string }
  | { kind: "rehome-to-codepuppy-tool"; targetNamespace: "codepuppy" }
  | { kind: "core-engine-internal" }
  | { kind: "retire-upstream-only"; reason: string }
  | { kind: "held"; verdict: "conflict" | "unverified" | "usable"; authority?: string; reason: string }
```

`held` 是「这次升级先不开」,不是退役,也不是产品限制:`conflict` 写明与哪条现行决策条款冲突,`unverified` 写明哪一处还没试过,
`usable` 是已在构建出的引擎里、经 Code Puppy 审批与围栏跑通,只等 owner 开。上游实验开关同样逐个给结论(`ENGINE_FLAG_HOLDS`)。

`surfaceDigest` 是规范化模型可见静态材料的 SHA-256，包含 skill body、工具 schema/说明、对应 SystemPart/权限键、内置命令模板、内置助手提示与 OAuth 客户端标识字符串；
不含运行时用户值、模型名、时间或 token。新项、改名、同 ID 感知材料变化、重复 ID、消失而未登记替代去向，均应阻断。
纯内部实现变动不强制改变 digest；运行态仍核对最终生产出的四层材料，不能只检查源码字面量。

### 当前完整处置起点（代码基线 a8e52b1b6e）

下表按职责压缩展示，但每个列出的 ID 都必须在机器账中有独立记录；分组不是通配规则。
内部插件 ID 中保留上游模块名不等于模型可见品牌泄漏。`core-engine-internal` 也必须经过 hosted 产出核对，
不是“无需检查”。

| 上游 builtin / namespace / skill | disposition / 能力归宿 |
| --- | --- |
| `opencode.skill`；`skill://opencode/SKILL.md` | absorb-to-codepuppy-skill → customize-codepuppy（各有独立记录）；子章节按设计矩阵分别收纳到 workspace/plugin-helper/agent-creator/diagnostics；raw plugin 停用 |
| `skill://report/SKILL.md` | absorb-to-codepuppy-skill → codepuppy-diagnostics；版本、OS/shell、活跃包、闭枚举日志摘要、最小复现与用户确认后的反馈草稿，不读 secret store |
| `opencode.tools`、`opencode.tools.mcp-resources`、`opencode.tool.artifact`、`opencode.tool.schedule`；namespace `opencode` | rehome-to-codepuppy-tool → codepuppy；在 `@codepuppy/ext` L0 `tool.transform` / `session.hook` / `command.transform` 中保留原执行器与 Schema 并重注册至 `codepuppy` 命名空间（零新增上游 L3 文件接管），SystemPart 与内置命令模板同步改写 |
| namespace `<default>` | core-engine-internal；既有 read/edit/shell 等能力保留，以 Code Puppy 说明（如 `tool.transform` 改写 `websearch`/`webfetch` 描述）和身份注册，不自动重命名未知工具 |
| `opencode.tool.input.repair`、`opencode.mcp.codemode.defaults`、`opencode.vcs.git`、`opencode.vcs.hg`、`opencode.agent`、`opencode.plan`、`opencode.command`、`opencode.goal`、`opencode.warming` | core-engine-internal；保留会话/执行基础能力，内置命令模板（`/initialize`、`/schedule`）与助手提示经 L0 `command.transform` / 钩子消除 raw `opencode` 配置指导 |
| `opencode.tool.patch`、`opencode.tool.edit`、`opencode.tool.glob`、`opencode.tool.grep`、`opencode.tool.image-generate`、`opencode.tool.question`、`opencode.tool.read`、`opencode.tool.shell`、`opencode.tool.skill`、`opencode.tool.subagent`、`opencode.tool.todo`、`opencode.tool.webfetch`、`opencode.tool.websearch`、`opencode.tool.write` | core-engine-internal；既有工具集继续受产品治理、身份与感知检查；internal 不会开启原本禁用的实验能力 |
| `opencode.prompt.openai`、`opencode.prompt.anthropic`、`opencode.prompt.kimi`、`opencode.prompt.arcee`、`opencode.prompt.meta`、`opencode.prompt.verbosity`、`opencode.prompt.identity` | core-engine-internal；逐一核对 prompt/SystemPart，不因 prompt 文件未列在工具清单中而漏查 |
| `opencode.config.worktree`、`opencode.config.mcp`、`opencode.config.instruction`、`opencode.config.reference`、`opencode.config.agent`、`opencode.config.command`、`opencode.config.compaction`、`opencode.config.formatter`、`opencode.config.image`、`opencode.config.location-watcher`、`opencode.config.shell`、`opencode.config.snapshot`、`opencode.config.tool-output`、`opencode.config.skill`、`opencode.config.provider`、`opencode.config.websearch`、`opencode.config.policy`、`opencode.provider.dynamic` | core-engine-internal；消费 Code Puppy 已隔离/显式投影配置，不能恢复上游自动来源/自动安装 |
| `opencode.config.compatibility` | retire-upstream-only；沿既有 `ADR-047` N3 与 `UPSTREAM_ONLY_PLUGINS` 停用上游 V1 兼容配置迁移器，Code Puppy 只运行 V2 四层配置模型 |
| `opencode.websearch.exa`、`opencode.websearch.firecrawl`、`opencode.websearch.parallel`、`opencode.websearch.tavily`、`opencode.websearch.tinyfish` | core-engine-internal；保留已经裁定的本机搜索路径，与第一方云工具边界不变，注册不代表自动启用 |
| `opencode.provider.amazon.bedrock`、`opencode.provider.azure`、`opencode.provider.cerebras`、`opencode.provider.chatgpt`、`opencode.provider.cloudflare.ai.gateway`、`opencode.provider.cloudflare.workers.ai`、`opencode.provider.databricks`、`opencode.provider.digitalocean`、`opencode.provider.github.copilot`、`opencode.provider.gitlab`、`opencode.provider.google.vertex`、`opencode.provider.kilo`、`opencode.provider.llmgateway`、`opencode.provider.lmstudio`、`opencode.provider.modal`、`opencode.provider.neon`、`opencode.provider.nvidia`、`opencode.provider.ollama`、`opencode.provider.snowflake.cortex`、`opencode.provider.openai`、`opencode.provider.openai-context-caps`、`opencode.provider.openrouter`、`opencode.provider.poe`、`opencode.provider.prompt-cache-key`、`opencode.provider.sap.ai.core`、`opencode.provider.vllm`、`opencode.provider.xai`、`opencode.provider.zenmux`、`opencode.provider.claude-agent` | retire-upstream-only；沿已有 UPSTREAM_ONLY_PLUGINS，模型/BYOK/凭据配置由 Code Puppy 已有权威提供；不是删除用户可用模型 |
| `opencode.provider.opencode`、`opencode.models.dev`、`opencode.wellknown`、`opencode.browser` | retire-upstream-only；沿既有 Console/发现/浏览器裁决，不恢复上游品牌账户/自动发现；具体权威去向按 ADR-048 登记册复核 |

能力盘点必须展开代码当轮真实列表；上表不能证明未来上游未新增项目。`OptimizePlugin` 中定义但未在 Plugins 激活的两个 tools 优化器，
不冒充本次 activated builtin；一旦进入 Plugins 就是新增 delta。新 `skill://*` 默认为未分类，不能因为 raw skill 来源白名单已拦下就漏掉蒸馏。

### 门红后的三步处理

1. **提取能力差量。** 将本次 upstream SHA 与上一已接收 SHA 的 plugin/skill/namespace 集合、surfaceDigest 对比；
   读新增/变化的正文、Schema、execute 与 SystemPart，列用户能力和四层感知落点。机器门报
   `unclassified upstream capability`，同时列 kind/id/变更类型，不打印敏感配置或用户日志。
   「中」第 4 步的交界动作表每项补以下列，空列不能视为已处理：

   | builtin plugin ID | skill:// / namespace | SystemPart / 工具说明变化 | 能力去向 / disposition | Tier 0/1/3 属主 | Tier 2 owning skill/agent | seed pin / 证据 |
   | --- | --- | --- | --- | --- | --- | --- |

2. **蒸馏或归口后再屏蔽原始入口。** 先找 codepuppy-plugins 既有技能属主修订；只有无归属才新建技能。
   会话、工作树、模型、MCP 资源等运行能力复用执行器/Schema重归口 Code Puppy namespace，不能以禁掉工具代替重归口。
   配置/授权知识移到定制中心与 Code Puppy 工具，不能继续教 shell 交互登录、聊天索取密钥、.opencode 自动读取或普通改配置后重启应用。
   每个 retire-upstream-only 必须有理由、既有裁决及能力替代出处；不能用退役隐藏一个仍有用户价值的新能力。
   归口无合法接缝时按原「中」第 6 步停在该能力，交出最小开口与后果，不先合一个功能丢失版本。

3. **更新种子钉版与闭集记录，再过四层门。** Tier 2 正文/agent 权限先在 codepuppy-plugins 合入，本仓再钉相同能力版本；
   更新 UPSTREAM_PERCEPTION_DISPOSITIONS 的每项 disposition/digest，从真实实例化工具集合校验 Tier 0 身份、Tier 1 工具说明/schema、
   Tier 2 实际种子技能/agent 权限、Tier 3 拒绝与诊断。扩展既有
   `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` 家族（将 `registeredTools()` 扩为合并 hosted core 重归口工具 `tools.codepuppy.*` 与 `CodePuppyExt` 工具，并移除遗留 `/customize-opencode` 退役占位）完成零 opencode 品牌感知泄漏与引用可解析检查，
   不另造平行感知账本。模型/界面输出与工具表中 raw OpenCode/Report、tools.opencode、隐式上游配置指导均不得存在；
   用户源码、用户输入、第三方原文及内部模块 ID 不做品牌全文替换。

### 自动同步与合并收据

- 每日同步候选和手动上游升级在同一受影响门里提取**上游原始全集**并比较登记册；不能先应用 hosted 黑名单再提取，
  否则新能力被禁用后会从盘点里消失。新 ID/namespace/skill 或同 ID 感知内容变化必须失败，不能自动给新项写 disposition。
- 本次机器门的反向证据包含：原始 builtin 集合插入未登记 plugin、`skill://` 或 namespace；已有 SystemPart 注入 tools.opencode；
  配置发现回流 `~/.config/opencode`；任一场景必须在真实生产注册/发现/输出入口变红。fixture 从实际提取材料修改，不能手写一个与上游不同的格式替身。
- PR 的既有「权威保持表」附 upstream SHA、登记差量、每项能力归宿、codepuppy-plugins commit/seed pin、四层门结果及反向变红证据。
  无差量也给出集合/digest 比较结果。不会仅凭 provider 黑名单全绿宣称升级完成。
