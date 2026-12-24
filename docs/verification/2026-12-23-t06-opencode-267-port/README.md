---
id: VERIFY-2026-12-23-t06-opencode-267-port
title: "T06：OpenCode 2.6.7 并入与受管引擎实测"
kind: verification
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
| 实测引擎 | `packages/ui-mac/dist-engine/engine.mjs`，sha256 `e3422d1ba2f0…`，由 `31df7a6656` 的源码构建 |
| 运行时 | 独立 Node 24.24.0（不是 Electron） |

## 结论

- 2.6.7 已经并入分支，祖先关系真实，62 条接管逐条核过，没有未登记的上游文件被改或删。
- Rust 桌面用真实引擎走完整套旅程：装好的引擎目录、真围栏、独立 Node 24，两次启动，全过。
- 2.2.5 写的数据库升级、续聊、中断后恢复都通过。升级后的文件没有给旧引擎打开过。
- 首版移植漏了两处真问题，本版已修：引擎的远程请求全部失败；桌面在刚打开的文件夹里会顶掉用户自己的同名连接器。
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

用时 33 秒加 3 秒；2.2.5 的同一旅程是 31 秒。

握手测试 `the_engine_of_this_repository_works_through_every_port` 另外守住两件事，都用真引擎：

- **配置优先级**：用户文件里的设置会被读到，但平台模型地址以 Code Puppy 的为准。
- **刚打开的文件夹**：第一次问就得到用户自己的连接器与完整模型列表。

### 引擎场景

`probe/run.ts` 在独立 Node 24 上 35 项全过，含首版的 26 项。Node 22 上失败的两项（AI SDK 适配器的一轮对话、经 Code Mode 调连接器）在这里通过。

```bash
(cd packages/ui-mac && bun scripts/build-engine.ts) && (cd packages/ext && bun scripts/build.ts)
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
| 在 20 个新迁移的每一个里 `SIGKILL` | 没有一个做到一半；文件完好；下次启动从断点继续，结果与一次做完相同 |
| 某个迁移失败 | 启动停止；之前的保留，它和之后的都没有；排除原因后下次启动补完 |

迁移失败时，错误只写出失败的语句，不写是哪个迁移；要从 `migration` 表看停在哪。

## 本次修掉的真问题

**1. 引擎的请求不再走出网策略代理。** 桌面在加载引擎前把 Node 的全局出口换成策略代理。2.6.7 自带一份 npm `undici`（为客户端证书），它一加载就把出口换回直连。macOS 的围栏只放行代理端口，所以这些请求全部失败（`ENOTFOUND`），没有外泄；没有围栏的平台则会绕过策略。

- 守卫：`packages/ui-mac/src/main/net-failure-real-stack.test.ts`。2.2.5 是 5/5，2.6.7 修前 2/5，修后 5/5。
- 修法：构建时让自带的那份只用自己的位置（`packages/ui-mac/engine/undici-dispatcher-transform.ts`）。上游改了写法或不再自带，构建就失败。
- 首版探针没发现，是因为它的模型都在本机，不经代理。

**2. 刚打开的文件夹先答空列表。** 2.6.7 的服务端不再等插件装完。Rust 桌面据此以为连接器名字没人用，装上扩展包的，把用户自己的同名连接器顶掉。

- 守卫：`engine_connectors` 的「刚打开的文件夹」用例与上面的握手测试，去掉等待后都转红。
- 修法：找不到时，等该文件夹列出插件再问一次，最多 5 秒（`find_in_folder`）。

首版已修、仍由用例守住的：

| 现象 | 修法 |
| --- | --- |
| 首次下载较慢的连接器：可等时间从约 60 秒缩到约 35 秒 | `packages/core/src/mcp/client.ts:772` 把缩短的探测时间还给握手 |
| 引擎刚起或项目刚重载时，工具策略、文档预览、扩展状态、助手与技能读到空或失败（上游 `bcaf561d94` 起服务端不再等插件） | 调用方等待：`packages/ui-mac/src/shared/engine-plugins-loaded.ts` |
| 被扩展包钩子拦下的技能改动，再也不会重新询问 | `packages/core/src/config/codepuppy-plugin-config-change.ts:11` |
| Code Mode 子调用编号对不上，审批卡住或拒绝丢失 | `packages/core/src/tool.ts:480` 起 |
| 模型超时丢失原因；非登录类服务的 401 误报需要登录；旧协议握手丢掉 MCP Apps 声明；会话不存在的错误改名后识别不到；`patch` 后没有语言诊断；扩展包子任务的轮数上限提示丢失；`provider/model#variant` 不识别 | 见分支提交 |

## 暂不装的能力

2.6.7 新带来的 16 个插件与 28 个开关逐项有结论，写在 [`upstream-perception-dispositions.ts`](../../../packages/ui-mac/src/main/upstream-perception-dispositions.ts)，由同名测试守住。每项只有三种：与现行决定冲突、还没验证、可用但等 owner 决定。暂不装不等于永久拒绝。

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
| 本次改动的 Rust 相关用例 | 引擎连接 16、端口 26，桌面连接器 14、入口 13、按需引擎 21、扩展与自动化 14，全过；clippy 与 fmt 无告警 |

`wave2_extensions_automation_cloud` 里关掉导入程序的那一步原本有先后竞争，2.2.5 上也有：引擎正好重开文件夹时，会把已安装扩展包的名字列为「已关」，而用例只认「不在」。现在两种都认；进程结束、工具消失、不再启动的判据没有变。

上游自带的用例里有一批按 Code Puppy 的既定决定就该红：项目级保存的审批与会话行放行不生效（I-05、I-13）、不加载远程配置（I-13 L3）、会话所选模型优先于命令（#1560）。其中 `permission.test.ts`、`tool-shell.test.ts` 与 `permission-saved.test.ts` 的已逐条钉在 `packages/ext/src/policy/session-grant-upstream-reds.cases.ts`；`environments`、`session-permission-decline`、`command`、`command-subagent` 里的没有钉。

没有跑整包测试，也没有跑 PR 门。

## 没有证明的

- 真实用户的 2.2.5 数据库没有用过，只用了生成的。升级后退回 2.2.5 不在范围内。
- 供应商的新设置 `tls`（客户端证书）自带出口，不走出网策略代理，按围栏规则推断会连不出去。没有实测，也没有界面能设它。
- `scripts/native-sdk-probe` 用的是旧的模型 API，在本分支上不能编译，由 SDK 一线处理。
- 终端探针有过一次原因不明的超时，之后没有再出现。

## 其他要知道的变化

- **子任务总在后台跑**，扩展包里的 `background: false` 不再起作用；子任务默认可再派一层（深度 1 → 2）。
- 扩展包子任务的轮数上限提示改放在主会话的系统内容里，只存内存，重启即失。
- 解析不了的 shell 命令现在会询问，以前直接失败。
- 引擎升级后，已登记过的 OAuth 客户端下次登录会重新登记一次。
- 写文件被拒后模型会多跑两轮。这是扩展侧的旧问题，2.2.5 相同：`packages/ext/src/secret-mask.ts:191` 起。未在本次修改。
- 引擎包里带着 `@anthropic-ai/claude-agent-sdk` 和第二份 ripgrep。插件运行时已移除，体积未处理。
- 上游 OpenCode / Report 技能文本改动较大，Code Puppy 据其整理的技能可能要重新核对。
- ADR-047、ADR-051 正文仍写旧路径 `environment/environment.ts`，作为历史没有改写。
