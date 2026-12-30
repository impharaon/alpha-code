---
id: ADR-054
title: Skills over MCP 与 MCP Tasks 的最小 L3 接缝
summary: 远端技能的按需加载、摘要同意与回合稳定索引落在已批准设计点名的上游技能与工具读取点；现代 Tasks 的追踪与终态在既有 MCP 接管文件与 durable 合成事件上完成。
kind: adr
status: accepted
date: 2026-12-02
owners: [owner]
last_reviewed: 2026-12-02
related: [ADR-029, ADR-041, ADR-047, ADR-048, ADR-053]
active_clauses: {"mcp":{"scope":"shared","rule":"MCP 技能按需读取并核对摘要同意，任务事件及终态可对账。"}}
retired_clauses: {}
---

# Skills over MCP 与 MCP Tasks 的最小 L3 接缝

## 依据

owner 2026-12-01 原话（`INT-mcp-and-plugin-platform` U-04）：**「mcp 协议的最新内容，你联网查一下，就是我希望codepuppy 可以支持mcp 最新协议中的所有内容。」** 同日并点名 Skills over MCP、MCP Tasks 与任务中途的 Elicitation。

owner 2026-12-02 原话（U-07）：**「1. 终稿批准与发车：确认，批准；」** —— 批准 `SPEC-mcp-2026-extensions` v1 及其配套 `DESIGN-mcp-2026-extensions` v1。设计 §2.2 的 R-S（技能描述符与惰性读取）、R-B（回合稳定技能索引预算）、R-T（Tasks 结果编解码、`McpTaskTracker` 与会话终态端口）以及 §6 架构落点，点名了下列读取点为改动位置。本 ADR 只登记这一已批准决定，不另定范围。

## 接管与唯一所有者

| 文件 | 为什么挂不了钩子 | 改动面 |
| --- | --- | --- |
| `packages/core/src/skill.ts` | 技能注册表只认带完整正文的 `Info`，没有「只有描述、按需读取」的入口；插件 transform 只能加完整正文 | `codepuppy(#1885)` 标注的 descriptors / describe / load / readFile / query 与 `bindRemote` 端口；远端实现由 `mcp/skills.ts`（自有文件）经 `Mcp` 层绑定 |
| `packages/core/src/skill/instructions.ts` | 技能索引按 `listUpdate` 差分渲染，预算省略会落成删除墓碑写进 `InstructionState`；插件拿不到这个 source | 改为单一 `SkillIndexSnapshot`，预算在 `SessionContext.select` 里只算一次传入；固定提示行只出现一次 |
| `packages/core/src/tool/plugin/skill.ts` | 设计要求在原 skill 工具上加 `action:"list"\|"load"`，不另造第二套技能工具 | typed 输入；`load` 先按 ID 问权限再取远端正文 |
| `packages/core/src/tool/plugin/read.ts` | `skill://` 虚拟读取只认内存里的完整正文 | 远端技能文件按清单按需读取并校验；动态子文件只作工具数据 |

成对接管的上游测试：`packages/core/test/skill/instructions.test.ts`（旧断言写的正是被替换的差分与删除文本）、`packages/core/test/tool-skill.test.ts`（模拟服务补齐新方法）。`session/context.ts`、`mcp/client.ts`、`mcp/index.ts` 早已在接管清单内，本次在原接管文件内扩展，不另登记。

后台任务终态（`McpTaskFinished`，`type: "mcp.task.finished"`）**不新增上游事件定义**：它作为既有 durable 事件 `session.synthetic` 的 typed `metadata` 发布，沿既有投影进入会话历史，在下一次选择历史时按 seq 作为背景结果数据出现，不改已提交的工具结果、不自动发起模型回合。新增 durable 定义会进入公开事件清单并连带生成的客户端类型，还要多接管 `session-event.ts`、`projector.ts`、`message-updater.ts` 三处；按 ADR-029 取更低一级。客户端 SDK 的 `tools/call` 结果解码沿既有受控补丁 `patches/@modelcontextprotocol%2Fclient@2.3.1.patch`。

所有改动位于 `codepuppy(#1885)` 标注；规则本体在自有文件 `packages/core/src/mcp/skills.ts`、`packages/core/src/mcp/tasks.ts` 与 `packages/util/src/codepuppy-skill-consent.ts`。同意存储只由主进程拥有（ADR-052 的 `packages.db`），engine 只上报观察、读取决定。

## 上游升级复核清单

| 文件 | 复核什么 |
| --- | --- |
| `skill.ts` | `Interface` 的 get/files/list 语义；`State` 编辑器是否仍只存完整正文 |
| `skill/instructions.ts` | `Instructions.make` 的 read/render 合同；`InstructionState.commit` 是否仍只在快照变化时追加 |
| `tool/plugin/{skill,read}.ts` | 工具输入输出 schema 写法；`parseSkillUri` 的安全段规则 |
| `session.synthetic`（未接管，依赖它） | 仍为 durable、仍投影为会话历史里的背景消息、`metadata` 原样保留 |
| `mcp/tasks.ts`（自有文件，依赖协议与 SDK 的错误形状） | 服务对 `tasks/get` 答 -32602 仍只表示它没有这个任务（ext-tasks 2026-07-28「Protocol Errors」）；SDK 的错误在服务有答复时仍带数字 `code`，没有答复时不带。判据 `packages/core/test/codepuppy-mcp-tasks.test.ts`「a task the server does not have any more is over, and the session hears it once」「a task the server still has goes on after a refused cancel, can be cancelled again, and brings its result」 |

判据登记在[权威登记册](../architecture/codepuppy-authority-registry.json) 的 `mcp-2026-skills-and-tasks`。

## 撤回

用上游原文件覆盖上述文件并删掉清单对应条目：远端技能不再出现在索引与技能工具中（同意记录保留在主进程，不被删除）；Tasks 回到 SDK 原行为（`resultType:"task"` 解码失败）。本 ADR 不涉及数据迁移。
