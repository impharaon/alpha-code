---
id: ADR-055
title: 桌面云能力从云 MCP 切到原生插件工具与主进程 HTTP（ADR-037 独立代际切换）
summary: 聊天 Agent、定制中心表单、自动识图与视频理解的云调用一律经 `@codepuppy/ext` 的 10 个 `cloud_*` 原生工具 → `hubBridge` → 主进程 `MainCloudHttpClient`；桌面引擎配置不再注册 `mcp.servers["codepuppy"]`，不再持有 `CODEPUPPY_MCP_TOKEN`，sidecar 出网不放行云控制面。外部 Harness 仍经 `/mcp`。
kind: adr
status: accepted
date: 2026-12-03
owners: [owner]
last_reviewed: 2026-12-03
related: [ADR-005, ADR-029, ADR-037, ADR-041, ADR-046, ADR-048]
paths: [".claude/rules/adrs/ADR-055-cloud-native-tools-generation-switch.md"]
active_clauses: {"cloud":{"scope":"shared","rule":"第一方云能力与外部 MCP 分工，真实请求由自有受管路径发出。"}}
retired_clauses: {}
---

# 桌面云能力从云 MCP 切到原生插件工具与主进程 HTTP

## 依据

- owner 2026-12-03（[INT-cloud `U-04`](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/originals/INT-cloud.chat.md#u-04)）：「你这些我都批准……还有本机使用 接口，外部使用 mcp 的这个钉牢，还有当前的统一规则，是否帮我钉牢。」
- owner 2026-12-03（[`U-05`](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/originals/INT-cloud.chat.md#u-05)）：「定制中心是否应该退役 cloud 的 连接器/mcp， 然后agent 如何正确的感知到codepuppy 云端的能力？」
- 已批规格与设计：[SPEC / DESIGN-desktop-cloud-standardization @ a429b70](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/specs/desktop-cloud-standardization/design.md) 的 AC-02、AC-08..AC-10，D-11、D-12、D-16、D-18。
- 实施与证明：[alpha-code#1897](https://github.com/impharaon/alpha-code/issues/1897)，计划见 [`plan.md` 的 #1897 节](../../../docs/specs/desktop-cloud-standardization/plan.md)。

本 ADR 是 [ADR-037](ADR-037-engine-generation-switch-is-its-own-change.md) 决策 2 第 3 条要求的独立决策：同一批桌面云能力，旧代次是远端 MCP 服务（引擎 MCP 运行时 + 文件凭据），新代次是 ext 插件工具 + 主进程 HTTP。

## 决定

1. **新代次。** 10 个 `cloud_*` 原生工具（名单见 `packages/schema/src/codepuppy-cloud-tools.ts`）由 `@codepuppy/ext` 注册，`codemode: false`。执行跨进程交给主进程，经 `MainCloudHttpClient` 按用途携带 `platform_access`；异步任务受理即进 `CloudRunTracker`，产物核验落盘后经 `session.synthetic` 回到发起会话。生图是同步工具，同一回合返回已校验的本机路径。
2. **身份与策略。** 原生云工具只在随包清单核验通过且名字在 `CLOUD_NATIVE_TOOLS` 时铸 `codepuppy-cloud` 权威、服务来源 `codepuppy-cloud`、固定应用级绑定，归 `codepuppy-cloud` 类（[ADR-041](ADR-041-tool-identity-ledger.md) 修订段）。只读状态查询在交互「只读」与「请求审批」档放行；付费工具沿用类默认。
3. **旧代次整体退役。** 桌面引擎配置不再出现 `mcp.servers["codepuppy"]` 与 `WITHHELD_CLOUD_MCP`；不再写 `CODEPUPPY_MCP_TOKEN` 与 bootstrap 的 `cloudMcp`；sidecar 出网放行集合不含云控制面主机；定制中心退役第一方云连接器行。历史 0.2.8 / 0.3.0 会话里的 MCP 工具记录不改写，由 `isCloudFacadeTool` 照常识别。
4. **不半代次。** 进入同一用户流程的入口全部在新代次：聊天 Agent 的模型工具调用、定制中心 `CloudFormBox` 派发、自动识图、视频理解；Code Mode 不含原生云工具。
5. **搜索开关不变。** [ADR-046](ADR-046-web-tools-two-legs-account-routing.md) D3/D6 的判决逐字保留，执行点从 `cloud-websearch-kill.ts` 搬到 `web-search-kill-switch.ts`，云腿的工具 id 改为 `cloud_web_search`。

## 能力清点（ADR-037 决策 3）

六轴逐项坐标见 [`plan.md` #1897「ADR-037 能力清点」](../../../docs/specs/desktop-cloud-standardization/plan.md)。缺的两项（事件/投影面、审批面）在同一 PR 的旧路退役之前补齐。

## 后果

- 引擎不再为第一方云能力维护第二套凭据通道与 MCP 补丁；云能力在场只取决于登录态（`CloudAccessState`），与平台 / 自带密钥模型无关，变化不重启引擎。
- 上游 `packages/core/src/mcp/client.ts` 读 bootstrap `cloudMcp` 的分支不改上游文件，main 不再写该字段后它休眠。
- 反向变红证据（撤掉原生注册、恢复 MCP 注入）写在 #1897 的 PR 正文；持久版本是生产入口闸与对齐门。
