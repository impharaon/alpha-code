---
id: ADR-056
title: 前端唯一权威与单向模块图
summary: Code Puppy 独占桌面前端，先切运行时再卸旧壳，四层依赖与四级状态统一归属。
kind: adr
status: accepted
date: 2026-12-04
owners: [owner]
last_reviewed: 2026-12-04
related: [ADR-027, ADR-037, ADR-047, ADR-048, ADR-057, ADR-058]
paths: [".claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md"]
active_clauses: {"frontend":{"scope":"shared","rule":"产品前端与单向模块图归 CodePuppy，保护上游，按当前载体实施。"}}
retired_clauses: {}
---

# 前端唯一权威与单向模块图

## 依据与取代范围

- [INT-frontend-authority-architecture I-01～I-04 / U-01（2026-11-30）](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/INT-frontend-authority-architecture.md)：owner「这里我需要的是codepuppy 是前端的唯一权威，并且前端设计是否可以更加结构化，当前前端好像还有些凌乱。其他对上游 OpenCode 的主权策，前端权威归codepuppy其他我都批准。」
- [INT-desktop-ux-standardization I-01～I-14](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/INT-desktop-ux-standardization.md) 与 [U-03 / U-04 / U-05（2026-12-04）](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/originals/INT-desktop-ux-standardization.chat.md#u-05)：U-03「优先考虑架构层级的，逐层优化。然后ui ux 优化使用claude 来主刀设计。」；U-04「确认」；U-05「符合预期，批准……本session 作为 0.3.2 的发包全部纳入本期开发。gemini 只做编排，claude opus主刀开发，codex对抗性审计，全面完成前端优化的所有点。」
- [三模型审查收据及 P-01～P-04](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/discussions/INT-desktop-ux-standardization.md)：继承已吸收的层序、设置重基、原生视图与能力保留结论。

实施按已批准的 [SPEC-desktop-ux-standardization（v1）](../../../docs/specs/desktop-ux-standardization/spec.md) 与 [2026-12-04-ux-v2-samples](../../../docs/design/2026-12-04-ux-v2-samples/self-check.md) 推进。

整体取代 [ADR-008](ADR-008-sidebar.md)、[ADR-016](ADR-016-frontend-takeover.md)、[ADR-020](ADR-020-frontend-freeze.md)、[ADR-034](ADR-034-frontend-rolling-pin.md) 的前端挂载、冻结/滚动 pin 与补丁机制。局部取代 [ADR-027](ADR-027-alpha-product-kernel.md) 的 AppInterface surface seam、冻结基点及其衍生前端窄导出/回退条款，以及 [ADR-047](ADR-047-opencode2-engine-generation.md) §1（权威划分第一层及决策 1）前端冻结包、pin 与 `engine-adapter` 条款；不改引擎整体 OpenCode 2 换代、能力清点、ADR-037 独立代次边界或后端上游守卫。

## 决定

1. **Code Puppy 是桌面前端唯一权威。** 自有源码直接维护，退役 `frontend-pin.lock`、`codepuppy-frontend.patch`、`assert-frontend-patch-roundtrip.sh`、`patch-upstream.ts`、`brand-i18n.ts`。实际依赖解除后整体退役 `codepuppy-{app,ui,session-ui,sdk-v1,core-util}` 五个冻结 v1 包、两份 `.tgz` 客户端及 `engine-adapter/`；不改未获授权的上游文件，也不扩大 north-star 例外。
2. **先换底座，再换壳。** 卸载 `AppInterface` 及退役 5 个冻结包/`engine-adapter/` 的机械前提是：`packages/ui-mac/src/{renderer,main,preload,shared}/` 对 `@opencode-ai/{app,ui,session-ui,sdk,util}` 与 `engine-adapter/` 的生产导入清零（不允许靠手列数量漏项，也不允许在旧壳仍在场时另套第二套顶层路由）。核心承接接缝如下：

   | 借用接缝 | ui-mac 的目标归属与保留行为 |
   | --- | --- |
   | `serverSync` / `serverSDK` / `mcpSignIns` | `services/` 原生 `@opencode/client` 与 server 级 store；沿现有 API/SSE 保留服务器身份、快照与增量同步 |
   | `PlatformProvider` / `useWslServers` / `router` / `session-not-found` | `shell/` + `services/` 平台宿主、WSL 连接发现与单一路由挂载 |
   | `useTheme` / `UpstreamDialogHost` | `design-system/` 唯一令牌主题切换与自有 Dialog/Modal 宿主 |
   | `tabs` / `layout` | window/workspace/session store；尺寸、折叠、草稿与滚动锚 |
   | `command` / keybinds | window 级命令服务与快捷键存储；单一注册与派发 |
   | permission feed | session 订阅；原有审批事实与回复，不重写引擎权限判断 |
   | terminal PTY host | workspace 级宿主；PTY 连接、缓冲、尺寸与生命周期 |
   | streaming markdown worker | 自有渲染服务；流式增量与隔离 worker 生命周期 |
   | `main / preload / shared` 跨层类型与指纹 | `shared/` 自有契约承接目录写审批指纹（`directory-write-approval.ts`）、菜单策略（`desktop-menu-policy.ts`）、窗口/preload 类型与 `CodePuppySettings` 单名权威 |

3. **四层单向依赖。** `packages/ui-mac/src/renderer/` 从低到高为 `design-system/` → `stores/ + services/` → `features/<domain>/` → `shell/`。箭头表示被上一层消费，高层可引用低层，反向禁止；`stores` 可用 services，services 不读 stores。`design-system` 不引业务或 IPC；feature 只有单一公开入口，跨域只消费入口，零跨 feature 内部路径导入。shell 组合导航/页面而不复制域状态。路径检查解析别名、静态导入、再导出及动态导入；不可静态解析的动态路径不作为绕过入口。生产 `src/renderer/` 不保留任何 `*-test-runtime.*`。
4. **四级状态所有权。** window（顶层模式、窗口尺寸/快捷键）；server（服务器身份、连接/同步）；workspace（项目树、终端、布局）；session（会话历史、草稿、排队输入、滚动锚）。下级状态以完整上级身份隔离。切换 `chat | extensions | automations | settings` 时，活动对话工作区保持挂载并以 `display: none` 隐藏，保留 PTY、草稿与滚动位置；隐藏区域停止接收交互与原生视图展示。关闭 workspace/window 才按所属生命周期释放，不把保活误作永不释放。
5. **导航与 IPC 各守一个真源。** 演进 `shared/route-manifest.ts` 的 `ROUTE_MANIFEST` 和 `shared/frontend-surface-manifest.ts` 的 `FRONTEND_SURFACE_MANIFEST`，不新建平行路由表。将审查基线的 229 个 Electron IPC 处理器收口为按域类型化 services（约 100 是估算，不是验收配额）；删除已证实无生产调用的死口，仍被用户使用的能力必须先承接。主进程持有凭据/文件授权，renderer 不引 Core/Server 运行时。

## 后果与被否决方案

- 前端自主维护组件、底座与目录边界；上游引擎契约继续原生消费。基线 `codepuppy-ui/` 保留为过渡目录，随 Layer 2～5 迁走，不能借本决定宣称已删除。
- 否决先套新壳：会产生双路由、快捷键分裂和 PTY 生命周期断裂。否决继续 pin/patch：对已经自有的前端增加第二份权威。
- 门禁与运行时切换仍需后续实现证据；本 ADR 不改持久会话模型，不授权新引擎代次切换。
