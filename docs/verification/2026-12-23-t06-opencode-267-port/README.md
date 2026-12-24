---
id: VERIFY-2026-12-23-t06-opencode-267-port
title: "T06：OpenCode 2.6.7 并入与受管引擎实测"
kind: verification
scope: native
status: active
summary: "OpenCode 2.6.7 已按官方提交并入 0.4.0 的整合分支：受管引擎、完整桌面旅程、旧数据库升级与出网代理的实测，以及 16 个暂不装的插件与实验开关的逐项结论。"
owners: [owner]
last_reviewed: 2026-12-24
---

# T06：OpenCode 2.6.7 并入与受管引擎实测

Refs impharaon/alpha-work#366。机器可读证据见 [t06-evidence.json](t06-evidence.json)。2026-12-23 的首版记录写在移植分支上，那时还没有合并；本版按 2026-12-24 的整合分支重写。

| 输入 | 值 |
| --- | --- |
| 分支 | `feat/native-u30-engine267`，从 `51a1d49303`（引擎 2.2.5）起 |
| 官方上游 | OpenCode v2.6.7 `adc701182843aa571988547015c31c3117d3b82f`，是合并提交 `ecd2c2889c` 的真实父提交 |
| 实测引擎 | `packages/ui-mac/dist-engine/engine.mjs`，sha256 `70826142decb…`，由 `85384023e2` 的源码构建 |
| 运行时 | 独立 Node 24.24.0（不是 Electron） |

## 结论

- 2.6.7 已经并入分支，祖先关系真实，62 条接管逐条核过，没有未登记的上游文件被改或删。
- Rust 桌面用真实引擎走完整套旅程：装好的引擎目录、真围栏、独立 Node 24，两次启动，全过。
- 2.2.5 写的数据库升级、续聊、中断后恢复都通过。升级后的文件没有给旧引擎打开过。
- 移植本身漏掉的问题分两批修：自查两处，两位独立审计又找出十处。都列在下面，每处都有先红后绿的用例。
- owner 批准的是并入（U-29）。**切换生产引擎没有获批**，本分支也没有切换。

## 实测

### 桌面旅程（受管入口）

`candidate_core_journey` 从桌面的真实窗口驱动 `buildEngineRuntime` 装出的引擎目录。它用两个先后启动的桌面进程，每个各带一个引擎进程，模型都在本机。

| 要求 | 看到的结果 |
| --- | --- |
| 握手、扩展就绪 | 引擎与扩展都就绪后才可用；扩展缺席时引擎拒绝就绪 |
| 唯一订阅 | 引擎端口上只有一条事件连接，断开后只补回一条 |
| 断流只读对账 | 回答中途断开，错过的部分从历史补回，没有重发提示词 |
| 工具与审批 | 允许一次、长期允许、预先写进引擎的授权不生效 |
| 连接器 | 导入后经 Code Mode 调用，并向用户提问 |
| 第二条消息、重开、续聊 | 第二次启动找回会话、权限档与模型，继续对话；模型收到完整历史 |
| 退出 | 两次都没有留下子进程 |

用时 29 秒加 3 秒；2.2.5 的同一旅程是 31 秒。

握手测试 `the_engine_of_this_repository_works_through_every_port` 另外守住两件事，都用真引擎：

- **配置优先级**：用户文件里的设置会被读到，但平台模型地址以 Code Puppy 的为准。
- **刚打开的文件夹**：第一次问就得到用户自己的连接器与完整模型列表。

### 引擎场景

`probe/run.ts` 在独立 Node 24 上 37 项全过，含首版的 26 项。Node 22 上失败的两项（AI SDK 适配器的一轮对话、经 Code Mode 调连接器）在这里通过。

```bash
(cd packages/ui-mac && bun ../ext/scripts/build-engine.ts --out dist-engine) && (cd packages/ext && bun scripts/build.ts)
T06_ONLY=node24 T06_NODE24=<node 24> bun docs/verification/2026-12-23-t06-opencode-267-port/probe/run.ts out.json
```

2.6.7 需要 Node 24 以上：`psychoscript 0.20.0` 使用 `Float16Array`，`packages/core/src/aisdk.ts` 使用 `Promise.try`。没有为 Node 22 打补丁。

### 数据库 59 → 79

`probe/generate-225.ts` 在 `51a1d49303` 的导出目录里用真实 2.2.5 引擎写出 16 个会话、214 条消息，关闭时还留着一个没答的审批。`probe/migration.ts` 每次都从这份文件的副本开始。

| 情形 | 结果 |
| --- | --- |
| 正常升级 | 59 条变 79 条；表、列、索引与 2.6.7 新建的库一致；`integrity_check` 为 ok |
| 会话内容 | 16 个会话与 2.2.5 自己重开同一文件时看到的完全相同 |
| 升级后 | 没有任何东西自己执行；续聊带着原来的历史；写文件仍先询问；含图片与压缩的会话、子会话都正常 |
| 在 20 个新迁移的每一个里 `SIGKILL` | 没有一个做到一半；文件完好；下次启动从断点继续，结果与一次做完相同。每次都先确认该迁移已写入、尚未提交才杀 |
| 某个迁移失败 | 启动停止；之前的保留，它和之后的都没有；排除原因后下次启动补完 |

迁移失败时，错误只写出失败的语句，不写是哪个迁移；要从 `migration` 表看停在哪。

## 自查修掉的真问题

**1. 引擎的请求不再走出网策略代理。** 桌面在加载引擎前把 Node 的全局出口换成策略代理。2.6.7 自带一份 npm `undici`（为客户端证书），它一加载就把出口换回直连。macOS 的围栏只放行代理端口，所以这些请求全部失败（`ENOTFOUND`），没有外泄；没有围栏的平台则会绕过策略。

- 守卫：`packages/ui-mac/src/main/net-failure-real-stack.test.ts`。2.2.5 是 5/5，2.6.7 修前 2/5，修后 5/5。
- 修法：构建时让自带的那份只用自己的位置（`packages/ext/engine/undici-dispatcher-transform.ts`）。上游改了写法或不再自带，构建就失败。
- 首版探针没发现，是因为它的模型都在本机，不经代理。

**2. 刚打开的文件夹先答空列表。** 2.6.7 的服务端不再等插件装完。Rust 桌面据此以为连接器名字没人用，装上扩展包的，把用户自己的同名连接器顶掉。

- 守卫：`engine_connectors` 的「刚打开的文件夹」用例与上面的握手测试，去掉等待后都转红。
- 修法：找不到时，等该文件夹列出插件再问一次，最多 5 秒（`find_in_folder`）。仍问不出时算“还不知道”，见下一节。

首版已修、仍由用例守住的：

| 现象 | 修法 |
| --- | --- |
| 首次下载较慢的连接器：可等时间从约 60 秒缩到约 35 秒 | `packages/core/src/mcp/client.ts:772` 把缩短的探测时间还给握手 |
| 引擎刚起或项目刚重载时，工具策略、文档预览、扩展状态、助手与技能读到空或失败（上游 `bcaf561d94` 起服务端不再等插件） | 调用方等待：`packages/ui-mac/src/shared/engine-plugins-loaded.ts` |
| 被扩展包钩子拦下的技能改动，再也不会重新询问 | `packages/core/src/config/codepuppy-plugin-config-change.ts:11` |
| Code Mode 子调用编号对不上，审批卡住或拒绝丢失 | `packages/core/src/tool.ts:480` 起 |
| 模型超时丢失原因；非登录类服务的 401 误报需要登录；旧协议握手丢掉 MCP Apps 声明；会话不存在的错误改名后识别不到；`patch` 后没有语言诊断；扩展包子任务的轮数上限提示丢失；`provider/model#variant` 不识别 | 见分支提交 |

## 独立审计找出并修掉的

| 现象 | 修法与守卫 |
| --- | --- |
| 带客户端证书的模型请求自带出口，不走网策略代理 | 构建时让它经代理建隧道，证书仍交给目标服务（`undici-dispatcher-transform.ts`）；守卫同 `net-failure-real-stack.test.ts` |
| 插件列表报错或超过 5 秒，用户自己的同名连接器仍会被顶掉 | 结果记为“还没打开”，先不动，每秒再试；守卫在 `engine_connectors` |
| 引擎还在打开文件夹时，“这个文件夹正被查看”的通知被拒后就丢了，那里的改动不再上报 | 等插件装好再报，仍没收下就一秒后再报；守卫在 `engine_events` 与握手测试 |
| 用户文件里的 `experimental.identity` 会让我们自己带钥匙的模型服务改用别的身份，请求没有授权头 | 钥匙由注入文档给出的服务不吃前面文档的 `identity`（`codepuppy-project-gate.ts`）；没有注入钥匙的服务保持用户原样 |
| 扩展包写了 `background: false` 的子任务也只在后台跑 | 由扩展在调用里等它和它起的工作全部结束，直接返回结果；失败、停止也在调用里说明；引擎随后的重复报告不再给模型看 |
| 子任务起了后台工作后，它的下一轮丢掉扩展包的说明、规则与执行权限档 | 还有工作会叫醒它时都保留（`plugin-package-invocation.ts`、`policy/execution.ts`） |
| 轮数上限靠英文原句识别 | 引擎在那条收尾消息上标 `last-step`，扩展只认标记（`model-request.ts`） |
| 按停时，经扩展包装的 shell 被硬中断，输出丢失 | 停止信号随调用一起传进去，工具自己收尾（`packages/plugin/src/promise/adapter.ts`） |
| 上游默认打开了推送与共享值接口 | 我们不用，答 404；217 个接口逐个登记在 [`upstream-routes.ts`](../../../packages/ext/host/shared/upstream-routes.ts)，多一个少一个测试就红 |
| 测试会写进真实用户的数据目录；探针清空了没核过的目录 | 12 个包统一加隔离预载并有守卫（`scripts/test-isolation/`）；探针只写空目录，否则拒绝 |

关于图片等大文件的存放：2.6.7 把它放在引擎数据目录的 `blobs/`，不跟着数据库文件走；上游的存取与迁移都是这样。2.2.5 没有这个目录，本次开关下我们也不写它。对话库与 `.automation.db` 共用一个数据目录，所以打开 `media_blob` 前要先解决“一个库删掉最后一次引用，另一个库还在用”。

## 移植时改松的断言

逐个比对了移植改过的自有测试。多数只是接口改名；下面这些改变了判据：

| 位置 | 原来 | 现在 |
| --- | --- | --- |
| `plugin-host.test.ts` 的 `background: false` 两条 | 移植时改成只等后台报告 | 已恢复：调用本身返回结果与 `partial` |
| `plugin-host.test.ts` 的其余子任务用例 | 默认在调用里返回 | 默认在后台，结果从报告里读，模型请求数各多一次；这是 2.6.7 的规则 |
| `register-policy.test.ts` 读文件 | `truncated: false` | 该字段已不存在；已补上“没有 `next`” |
| `cloud-vision.test.ts` | 未改动的消息是同一个对象 | 内容相同即可；2.6.7 在钩子前后会改一次字段名，消息因此可能是副本 |
| `composer-tier-matrix.engine.cases.ts` 的 shell 卡片 | 经上游的卡片状态机渲染 | 直接看状态与输出；上游已删掉那个模块 |
| `composer-tier-matrix`、`websearch-honest` 的“已知的坏” | 上游答 500、把出错说成没搜到 | 2.6.7 修好了，断言跟着反过来 |
| `codepuppy-connector-launch.test.ts` | 启动即退出的连接器崩一次 | 两次：2.6.7 会用旧协议再试一次 |
| `wave2_extensions_automation_cloud` | 关掉的连接器“不在” | “不在”或“已关”，原因见下 |

## 暂不装的能力

2.6.7 新带来的 16 个插件与 28 个开关逐项有结论，写在 [`upstream-perception-dispositions.ts`](../../../packages/ext/host/main/upstream-perception-dispositions.ts)，由同名测试守住。每项只有三种：与现行决定冲突、还没验证、可用但等 owner 决定。暂不装不等于永久拒绝。

| 结论 | 插件 | 开关 |
| --- | --- | --- |
| 可用，等 owner 决定 | 会话搜索及其设置（随 `sqlite_fts`） | `codemode_shell_timeout`、`compaction_jobs`、`sqlite_fts` |
| 还没验证 | `video-generate`、`classify`、`session-interrupt`、`codemode-agents` | `media_blob`、`session_asset`、`artifacts`、`subagent_join`、`codemode_agents`、`idle_compaction`、`mcp_apps` |
| 冲突 | 自动化三项（ADR-022）、`env-secret`（ADR-050）、`cancel` 与 `wait`（ADR-033）、`cd`、`machine`、`cross-session`（ADR-051）、`config.identity`（ADR-039） | 其余 |

- `sqlite_fts` 会搜索并读出所有项目的会话，不询问。
- `cross-session` 实测能让一个必须先问才能写的会话，另起一个不问就写的会话。
- `codemode-agents` 的 `llm()` 直接发模型请求，不经过扩展的四个请求钩子。

自动化仍只由桌面调度（ADR-022）：注入 `automations: false`，接口实测 403，模型看不到自动化工具，重启后被打断的调用不会自己执行。

## 接管清点

接管清单 62 条，见 [`scripts/north-star-guard.sh`](../../../scripts/north-star-guard.sh) 的 `UPSTREAM_EXCLUDES`。`probe/takeover-diff.sh` 用守卫自己的规则对照 2.6.7：62 条接管、131 个自有文件、0 个未登记，退出 0。

ADR-037 六个轴现在都有答案。首版的缺项是持久化，由上面的数据库一节补上。

## 检查

| 检查 | 结果 |
| --- | --- |
| `bin/check --static`（含 north-star、普查、类型、文档） | 退出 0，12 步全过；只有模块体积的提醒 |
| `bun scripts/native-architecture/check.ts`（G1–G11、T24） | 退出 0；G4 按 `adc7011828` 重新推导 109 份清单 |
| `bash scripts/assert-upstream-ancestor.sh adc7011828` | 退出 0 |
| `packages/ui-mac` 登记的接管用例 | 逐组跑过，红的都已查明并修好 |
| 移植改过的生产文件的 TypeScript 相关用例 | 四组共 1455 过、15 败；15 个逐一查明（多数是夹具没跟上 2.6.7，或同进程的替身互相影响），修好后单独复跑全过 |
| 本次改动的 Rust 相关用例 | 引擎 197（含真引擎）、工作区 66、桌面库 90、连接器 15、入口 13、按需引擎 21、扩展与自动化 14，以及另外 9 个用到假引擎的桌面目标；clippy 与 fmt 无告警 |
| 审计修复后重跑的 TypeScript 用例 | 扩展主机 145、策略 44、真引擎用例 25、代理 6、注入与引擎入口 57、清单 5，全过；core 326 过 1 败，见下 |

`wave2_extensions_automation_cloud` 里关掉导入程序的那一步原本有先后竞争，2.2.5 上也有：引擎正好重开文件夹时，会把已安装扩展包的名字列为「已关」，而用例只认「不在」。现在两种都认；进程结束、工具消失、不再启动的判据没有变。

上游自带的用例里有一批按 Code Puppy 的既定决定就该红：项目级保存的审批与会话行放行不生效（I-05、I-13）、不加载远程配置（I-13 L3）、会话所选模型优先于命令（#1560）。其中 `permission.test.ts`、`tool-shell.test.ts` 与 `permission-saved.test.ts` 的已逐条钉在 `packages/ext/src/policy/session-grant-upstream-reds.cases.ts`；`environments`、`session-permission-decline`、`command`、`command-subagent` 里的没有钉。

core 那一败是 `session-runner.test.ts` 的「refreshes preparation after overflow compaction…」：它要求模型只解析一次，而我们为技能清单的预算多解析一次（#1885）。它在 `51a1d49303`（2.2.5）上重跑同样红。随后修好：预算只看所选模型的窗口，不再多解析一次，全组 293 过 0 败。

真引擎一直提供插件列表，但三处测试用的假引擎没有，补上后断言未改：`engine_connectors`、引擎连接测试与桌面共用的 `tests/support/entrypoints.rs`。

两处与移植无关的旧用例时好时坏，已改成先等到条件再查，断言未改：`production_composition_g6` 的钱包清除（四次红两次，改后六次全过）与 `plugin-host` 的进程号文件。

没有跑整包测试，也没有跑 PR 门。

## 没有证明的

- 真实用户的 2.2.5 数据库没有用过，只用了生成的。升级后退回 2.2.5 不在范围内。
- `scripts/native-sdk-probe` 用的是旧的模型 API，在本分支上不能编译，由 SDK 一线处理。
- 终端探针有过一次原因不明的超时，之后没有再出现。

## 其他要知道的变化

- **子任务默认在后台跑**；扩展包写明 `background: false` 的仍在调用里返回，从命令发起的除外（那里没有调用可返回，由报告带回结果）。子任务默认可再派一层（深度 1 → 2）。
- 后台子任务到了轮数上限，提示放在主会话的系统内容里，只存内存，重启即失。
- `packages/cli` 与 `packages/tui` 的测试也会碰到真实数据目录，但它们的测试配置是上游文件。我们不发布这两个包，也不跑它们的测试，所以不为此新增接管，见 [`upstream-update.md`](../../runbooks/upstream-update.md)。
- 解析不了的 shell 命令现在会询问，以前直接失败。
- 引擎升级后，已登记过的 OAuth 客户端下次登录会重新登记一次。
- 写文件被拒后模型会多跑两轮。这是扩展侧的旧问题，2.2.5 相同：`packages/ext/src/secret-mask.ts:191` 起。未在本次修改。
- 引擎包里带着 `@anthropic-ai/claude-agent-sdk` 和第二份 ripgrep。插件运行时已移除，体积未处理。
- 上游 OpenCode / Report 技能文本改动较大，Code Puppy 据其整理的技能可能要重新核对。
- ADR-051 正文仍写旧路径 `environment/environment.ts`，作为历史没有改写。
