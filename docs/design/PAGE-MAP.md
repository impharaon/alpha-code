---
id: UI-desktop-page-map
summary: 桌面各页面的现行设计、批准增量及实现入口。
title: alpha-code page / surface map
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-16
review_after: 2027-01-16
---

# Page / surface map

Every user-visible surface of the shipping desktop app (`packages/ui-mac`), its
**codepuppy-vs-opencode** status, and where its **current design** lives.

**This file does not own the surface inventory or its lineage — two committed
artifacts do:** the executable, test-covered manifest
[`packages/ui-mac/src/shared/frontend-surface-manifest.ts`](../../packages/ui-mac/src/shared/frontend-surface-manifest.ts)
(which also drives the in-app **Surface-Map inspector**, `DEV` build,
`Cmd/Ctrl+Shift+M`) and its architecture doc
[`../architecture/frontend-surfaces.md`](../architecture/frontend-surfaces.md).
**This is their design companion:** it maps each surface to its *design* (current
mock, history) and flags where design and implementation diverge. The status
column below mirrors the manifest's `lineage` for at-a-glance reading — when they
differ, **the manifest wins; fix this file.**

Each surface's **intended end-state** (`target`) also lives in the manifest.
`target !== lineage` = a surface still being replaced (the replacement backlog,
`frontendSurfacesPendingReplacement()`); `target === lineage` = stable. Use ADR-056 and ADR-060 for current ownership. The
[former replacement guide](system/replacing-opencode.md) records the legacy workflow. **Sequencing
and priority live in GitHub Issues + the Alpha Delivery Project**, never here.

## Current visual authority — UX V2 (2026-12-04)

The [2026-12-04 UX V2 samples](2026-12-04-ux-v2-samples/self-check.md) were
approved with SPEC-desktop-ux-standardization v1 (owner U-05). For every surface
the spec covers they are the current visual authority; where a `current/` page or
the 2026-11-18 direction differs, V2 wins until that `current/` page is updated by
the lane that implements it. Components and tokens:
[`2026-12-04-ux-v2-samples/gallery.html`](2026-12-04-ux-v2-samples/gallery.html),
implemented in `ui-mac/src/renderer/design-system/` (see
[`system/components.md`](system/components.md), [`system/tokens.md`](system/tokens.md)).

| Surface | V2 frame | Implementing slice |
| --- | --- | --- |
| Shell / 对话 · 首页与会话 | [`frames.html#shell-chat`](2026-12-04-ux-v2-samples/frames.html#shell-chat) | Slice 3A |
| Extension Hub / 定制中心 | [`frames.html#shell-hub`](2026-12-04-ux-v2-samples/frames.html#shell-hub) | Slice 3A |
| Automations / 自动化 | [`frames.html#shell-automations`](2026-12-04-ux-v2-samples/frames.html#shell-automations) | Slice 3A |
| Settings / 设置 | [`frames.html#shell-settings`](2026-12-04-ux-v2-samples/frames.html#shell-settings) | Slice 3A |
| Command palette / ⌘K 搜索与命令 | [`frames.html#command-palette`](2026-12-04-ux-v2-samples/frames.html#command-palette) | Slice 3A |
| Right rail · single preview / 唯一预览页签 | [`frames.html#preview-single-tab`](2026-12-04-ux-v2-samples/frames.html#preview-single-tab) | Slice 3B |
| Timeline rich blocks / 时间线富内容 | [`frames.html#timeline-rich-blocks`](2026-12-04-ux-v2-samples/frames.html#timeline-rich-blocks) | Slice 3B |
| Top bar activity / 后台活动 | [`frames.html#topbar-activity`](2026-12-04-ux-v2-samples/frames.html#topbar-activity) | Slice 3C |
| Settings · account usage / 账户与用量 | [`frames.html#settings-account-usage`](2026-12-04-ux-v2-samples/frames.html#settings-account-usage) | Slice 3C |
| Settings · models and providers / 模型与服务商 | [`frames.html#settings-models-byok`](2026-12-04-ux-v2-samples/frames.html#settings-models-byok) | Slice 3C |
| Settings · memory and storage / 记忆与本机存储 | [`frames.html#settings-memory-storage`](2026-12-04-ux-v2-samples/frames.html#settings-memory-storage) | Slice 3C |

Slice sequencing is in [`../specs/desktop-ux-standardization/plan.md`](../specs/desktop-ux-standardization/plan.md);
delivery state stays in GitHub Issues.

### 2026-12-07 UX convergence increment — `#1994` (owner approved)

The [2026-12-07 `#1994` UX convergence frames](2026-12-07-1994-ux-convergence/self-check.md)
were approved on 2026-12-07 alongside
[`SPEC-desktop-sole-authority-and-ux` v1](../specs/desktop-sole-authority-and-ux/spec.md)
and [`DESIGN-desktop-sole-authority-and-ux`](../specs/desktop-sole-authority-and-ux/design.md).
On the four surfaces below, these frames supersede V2's hover-only queue bar,
bystander extension spinners, prose permission cards (`拒绝 | 允许一次 | 始终允许`),
and three-row preview header:

| Surface | Approved 2026-12-07 frame | Scope |
| --- | --- | --- |
| Composer · queued inputs / 生成中排队条 | [`frames.html#queue-single-dropdown`](2026-12-07-1994-ux-convergence/frames.html#queue-single-dropdown) | Single `⋯` menu (`立即发送 / 退回编辑 / 移除`), zero instructional header |
| Extension Hub / 定制中心安装、授权与显式导入 | [`frames.html#hub-install-and-auth-flow`](2026-12-07-1994-ux-convergence/frames.html#hub-install-and-auth-flow) | Target-only install spinner, in-place API Key / OAuth modals & client reset, split account × tool connection rows, explicit external import sheet |
| Permissions & Settings · 工具与网络 | [`frames.html#unified-permissions-and-settings`](2026-12-07-1994-ux-convergence/frames.html#unified-permissions-and-settings) | Unified 440px `ApprovalDockCard` (`拒绝 / 允许一次 / 始终允许`), dual-scope settings & egress revocation |
| Shell scroll & Right rail · 纯净全幅文档预览 | [`frames.html#shell-scroll-and-clean-preview`](2026-12-07-1994-ux-convergence/frames.html#shell-scroll-and-clean-preview) | Bounded sidebar/settings scrollbars, 32px file tree, continuous rail divider, zero-header full-bleed 6-format preview (`⋯` tab menu) |

### 2026-12-13 0.3.7 increment (owner approved)

The [2026-12-10 0.3.7 frames](2026-12-10-037-ux-frames/self-check.md) (`7d11337091`,
archived unchanged except the approval status) were approved in two steps: r1 on
2026-12-11 and r2 on 2026-12-13 (owner: 「1. 定制中心四频道统一样张 确认。」). On the
four surfaces below they supersede V2 and the `#1994` frames:

| Surface | Approved 0.3.7 frame | Landed code entry |
| --- | --- | --- |
| Startup screen / 启动页 | [`#startup-screen`](2026-12-10-037-ux-frames/frames.html#startup-screen) · [`#startup-failed`](2026-12-10-037-ux-frames/frames.html#startup-failed) | [`StartupScreen`](../../packages/ui-mac/src/renderer/design-system/spatial/startup.tsx) |
| Right rail · code and Markdown preview / 右栏代码与 Markdown 预览 | [`#file-preview-code-and-md`](2026-12-10-037-ux-frames/frames.html#file-preview-code-and-md) (`#file-preview-code`, `#file-preview-md`, `#file-preview-image`) | [`CodeView`](../../packages/ui-mac/src/renderer/design-system/rich/code.tsx) · [`MarkdownProse`](../../packages/ui-mac/src/renderer/features/preview/markdown-prose.tsx) · [`PreviewPane`](../../packages/ui-mac/src/renderer/features/preview/preview-pane.tsx) |
| Multi-connector extension pack detail / 多连接器扩展包详情 | [`#multi-connector-detail`](2026-12-10-037-ux-frames/frames.html#multi-connector-detail) (tabs `#multi-connector-tools`, `-skills`, `-agents`, `-calls`) | [`InstalledPackageDetail`](../../packages/ui-mac/src/renderer/extensions/installed-package-detail.tsx) |
| Customization Center · four channels and skill / agent detail / 定制中心四频道与技能、助手详情 | [`#hub-skills-list`](2026-12-10-037-ux-frames/frames.html#hub-skills-list) · [`#hub-agents-list`](2026-12-10-037-ux-frames/frames.html#hub-agents-list) · [`#hub-skill-detail`](2026-12-10-037-ux-frames/frames.html#hub-skill-detail) · [`#hub-agent-detail`](2026-12-10-037-ux-frames/frames.html#hub-agent-detail) | [`extension-hub.tsx`](../../packages/ui-mac/src/renderer/extensions/extension-hub.tsx) (`EntityCardRow`, `ChannelInstalled`, `RecommendedGroup`) · [`HubEntityDetail`](../../packages/ui-mac/src/renderer/extensions/hub-entity-detail.tsx) · [`ExtensionsSidebar`](../../packages/ui-mac/src/renderer/features/extensions/extensions-sidebar.tsx) (「已安装扩展包」) · [`packageEntityCards`](../../packages/ui-mac/src/renderer/features/extensions/installed.ts); detail read [`main/hub-entity-detail.ts`](../../packages/ui-mac/src/main/hub-entity-detail.ts) |

What r2 changes on the Customization Center: the 技能 / 助手 / 连接器 channels list
single entries (a pack's skill or agent is its own card marked 「来自 包名」), whole
packs live only on 扩展包 (installed global / current project groups and a titled
推荐扩展包 group); every card has one source badge (来自 包名 / 本机全局 / 当前项目 /
系统内置) and a fixed 72px action slot; the old 推荐 / 系统 segments and the internal
agents are gone. Skill and agent detail reuse the pack detail's header, meta row
and one row of tabs; read-only permissions sit in a 128px column aligned with the
pack detail's permission menus.

### 2026-12-16 执行反馈增量

Owner 于 2026-12-16 批准[桌面执行反馈与结果恢复 v1](../specs/desktop-execution-feedback/spec.md)及样张 `f5d585758b`。下表是实施时使用的现行设计入口，增量范围以各行列出的交互为准。页面其余部分沿用上面的已批准样张与各页现行设计。批准原话见[规格批准记录](../specs/desktop-execution-feedback/spec.md#批准记录)。

| 页面 | 批准样张 | 本次覆盖 |
| --- | --- | --- |
| 自动化 | [运行表](2026-12-16-execution-feedback/frames.html#runs) | 运行状态、计数、结果入口、任务筛选与计划时间校验 |
| 自动化与设置 | [运行结果](2026-12-16-execution-feedback/frames.html#result) · [当前诊断](2026-12-16-execution-feedback/frames.html#result-diagnostics) | 同次回答和文件、重新查看与重新运行、原故障入口及当前未恢复问题 |
| 首页、新对话、输入框、时间线与右栏 | [对话](2026-12-16-execution-feedback/frames.html#conversation) | 首发、插入和停止反馈、空回答与宽内容、本次产出筛选、历史安装状态 |
| 定制中心 | [连接](2026-12-16-execution-feedback/frames.html#connections) | 来源报错与按原词重试、同名助手来源与范围、加载和本次连接测试结果 |

## Status legend

- **codepuppy-ized** — alpha replaced an upstream opencode surface with its own.
- **codepuppy-new** — net-new surface; no upstream equivalent.
- **partial** — alpha + opencode mix (reskin/injection/takeover, or gated off).
- **opencode** — still the inherited upstream surface, essentially untouched.

Note: `packages/ui-mac` does not exist upstream at all — the whole Electron shell
is codepuppy-authored. "opencode" below means the surface is rendered by an upstream
`packages/app/**` component that alpha mounts but has not replaced.

## Surfaces

| Surface | Status | Code entry (`packages/…`) | Current design | Design history / owning REQ |
| --- | --- | --- | --- | --- |
| Shell / 侧栏 | codepuppy-ized | `ui-mac/src/renderer/sidebar/codepuppy-sidebar.tsx` | [`current/shell-sidebar/`](current/shell-sidebar/design.html) | composer-model-redesign (`shell.html`) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/shell-sidebar/design.html#direction-2026-11`](current/shell-sidebar/design.html#direction-2026-11)。 |
| Home / 首页 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/CodePuppyHome.tsx` | — (shares composer) | composer-model-redesign (`mockup.html`/`states.html`); release default = alpha(崩溃进 Code Puppy Recovery,不回上游叶)。**设计中(待 owner 批准)**:`2026-10-30-req236-ux-core-pages/`(逐页审查 `audit.md` + 改稿 `frame.html#home`:全局配置失效提示与新对话页共用、输入框提示去工程话) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/shell-sidebar/design.html#direction-2026-11`](current/shell-sidebar/design.html#direction-2026-11)。 |
| New session / 新会话 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/codepuppy-new-session.tsx` | — (shares composer) | no dedicated mock;**设计中(待 owner 批准)**:`2026-10-30-req236-ux-core-pages/`(`frame.html#home`:启动落点也显示全局配置失效提示、标题「新对话」、准备中的中性占位) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/shell-sidebar/design.html#direction-2026-11`](current/shell-sidebar/design.html#direction-2026-11)。 |
| Composer / 输入框 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx` + `codepuppy-composer.tsx` | [`current/composer/`](current/composer/design.html) | composer-model-redesign; 2026-07-24-session-seam-baseline (REQ-125 C7). seam 会话页直挂,零 Portal/零选择器;旧 composer-takeover 已删,manifest lineage = alpha; 2026-09-19-req160-send-blocked-notice(REQ-160 AC2,owner 2026-09-19 批准 → `#send-blocked`);**设计中(待 owner 批准)**:`2026-10-30-req236-attachments/`(附件条 → `#attachments`)、`2026-10-30-req236-model-status/`(模型状态行与清单未取到提示,删全局横幅 → `#model-status`)、`2026-10-30-req236-model-picker/`(模型按钮品牌图标 → `#model`)、`2026-10-30-req236-ux-core-pages/`(四句悬停提示去工程话 → `frame.html#home`)。**已并入**:`2026-10-30-req236-permission-cards/`(owner 2026-10-30 批准;运行权限菜单每档边界说明与底部一句,ac#1575 已落地,并入 `#perm`,2026-10-31) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/composer/design.html#direction-2026-11`](current/composer/design.html#direction-2026-11)。 |
| Slash menu / 斜杠菜单 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/composer-autocomplete.tsx` | [`current/slash-menu/`](current/slash-menu/design.html) | 2026-07-09-slash-menu (REQ-072) |
| Assemble popup / 装配弹窗 | codepuppy-new | `ui-mac/src/renderer/codepuppy-ui/composer-autocomplete.tsx` (`buildAssembleRows`) | [`current/assemble-popup/`](current/assemble-popup/design.html) | 2026-07-09-assemble-popup (REQ-073) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/assemble-popup/design.html#direction-2026-11`](current/assemble-popup/design.html#direction-2026-11)。 |
| Model picker / 模型选择器 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/codepuppy-composer-model.tsx` + `model-picker-add.tsx` | [`current/model-picker/`](current/model-picker/design.html) | model-picker-redesign; ADR-056,**设计中(待 owner 批准)**:`2026-10-30-req236-model-picker/`(品牌图标、清单待生效行、平台段空态)、`2026-10-30-req236-model-status/`(弹层底部与分组头的清单失败提示);台账 [`current/model-picker/components.md`](current/model-picker/components.md) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/model-picker/design.html#direction-2026-11`](current/model-picker/design.html#direction-2026-11)。 |
| Conversation timeline / 时间线 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/session-timeline/session-timeline.tsx` (+ `cards/`) | [`current/conversation-timeline/`](current/conversation-timeline/design.html) | timeline-overhaul; artifact-rows 增量 = `2026-07-21-req124-timeline-artifact-rows/`(已批准;设计层已并入 current §⑥,2026-07-23;实现票 #449 open)。REQ-125 C5/C6 自持 typed leaf;旧 timeline-inject/reskin 注入已删(C8),manifest lineage = alpha。工作过程折叠 + 弹出层统一 = `2026-10-10-timeline-process-fold/`(owner 2026-10-10 批准,已并入 current §⑧,锚 `#process-fold` / `#overlays`;待实现)。**设计中(待 owner 批准)**:`2026-10-30-req236-image-card/`(生图卡,取代同任务产物链接行 → `#image-card`)、`2026-10-30-req236-attachments/`(用户消息里的附件与读取结果 → `#user-attachments`)。**已并入**:`2026-10-30-req236-ux-core-pages/`(owner 2026-10-30 批准;照已出货代码并入 ⑨ 读取对话 `#conv-loading`、回复失败 `#turn-error`、用户消息脚注 `#user-meta`、发送后 `#send-follow`(ac#1588),2026-10-31;与稿差异列在 `#core-pages-diff`)、`2026-10-30-req236-permission-cards/`(owner 2026-10-30 批准;照已出货代码并入 §8.5.1 来源 × 位置 `#source-location` / `#first-party-plugin` / `#developer-details`(ac#1576 · ac#1578)与 §8.6.1 批准面板 `#approval-states` / `#delegation`(ac#1575),2026-10-31;与稿差异列在各节末) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/conversation-timeline/design.html#direction-2026-11`](current/conversation-timeline/design.html#direction-2026-11)。 |
| Extension Hub / 定制中心 | codepuppy-new | `ui-mac/src/renderer/extensions/extension-hub.tsx` (+ `extension-detail.tsx`, …) | [`current/customization-center/`](current/customization-center/design.html) | hub-settings → ext-hub-m2 → req103-hub-governance → req103-remaining → req104-pack-facts → req104-four-shelf (v6) → **req236 三页结构**(`2026-10-30-req236-ux-config-pages/`,owner 2026-10-30 批准;连接器 / 技能 / 助手三页、单行列表、「添加 ▾」已落地并入 `#hub-tabs`,ac#1594); ADR-014#hub, ADR-028#source, ADR-030. MCP mgmt folds in here (连接器)。**同一增量稿里仍待实现**:云端任务详情 → `#cloud-task`;添加确认框 → `#enable-flow`;(云连接器详情 `#cloud-connector` 随桌面云 MCP 退役不再实现,ADR-055 / `#1897`);台账 [`current/customization-center/components.md`](current/customization-center/components.md)。**0.3.7 四频道与技能 / 助手详情已落地**(owner 2026-12-13 批准,见上方 0.3.7 增量;取代 `#hub-tabs` 的「推荐 / 系统」分段) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/customization-center/design.html#direction-2026-11`](current/customization-center/design.html#direction-2026-11)。 |
| Capability authorize / 能力授权 | codepuppy-new | `ui-mac/src/renderer/extensions/ext-authz.tsx` | [`current/capability-authorize/`](current/capability-authorize/design.html) | 2026-07-15-capability-authorize-dialog (REQ-100/#348);**已实现,待合并**:`2026-11-13-1314-risk-tag/`(「高风险」标签改用共享组件 RiskTag,「新增」「将收回」浅色文字加深;owner 2026-11-13 批准,ac#1314) |
| Session artifacts rail / 会话产物右栏 | codepuppy-new | `ui-mac/src/renderer/codepuppy-ui/session-rail/artifacts/session-rail-artifacts.tsx` | [`current/artifact-workbench/`](current/artifact-workbench/design.html) | 外壳 REQ-094/#186 已合;Office 预览内容 REQ-097/#189 + REQ-123/#438 open;renderers csv/json/markdown/ooxml/html。**REQ-126 AC3(#654):全页产物工作台已下线**(侧栏「产物」入口 + 全页挂载都删了,`overlay.artifacts` 已退出 manifest)—— 产物只经会话右栏到达,卡片/状态/预览语言与 renderers 仍复用 `artifact-workbench/`。**跨 run 浏览、云端单件取回、落盘即刷新已交付**(#660,设计稿 `2026-07-28-req126-artifacts-cross-run/`:云任务条 + `cloud-run-saved` 最小推送 + `updatedAt` 真按时排序);**run 级管理动作(删除/清理)仍未交付** —— owner 裁决推迟,#660 的关闭不含它。**设计中(待 owner 批准)**:`2026-10-30-req236-results-rail/`(本次对话 / 项目全部、结果优先、技术详情折叠 → `#results-first`)、`2026-10-30-req236-ux-core-pages/`(警告与出错文字 → `frame.html#artifacts-copy`) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/session-workspace/design.html#direction-2026-11`](current/session-workspace/design.html#direction-2026-11)。 |
| Automations / 自动化 | codepuppy-new | `ui-mac/src/renderer/automations/automation-panel.tsx` | [`current/automations/`](current/automations/design.html) | **设计中(待 owner 批准)**:`2026-10-30-req236-ux-config-pages/`(列表页、编辑页、云端运行条件、云端行「在本机试跑」、非平台模式置灰、可改文件的表单内确认 → `frame.html#automation`;审查与文案对照 `audit.md`) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/automations/design.html#direction-2026-11`](current/automations/design.html#direction-2026-11)。 |
| Onboarding / 首次引导 | codepuppy-new | `ui-mac/src/renderer/codepuppy-ui/CodePuppyOnboarding.tsx` | [`current/onboarding/`](current/onboarding/design.html) | loosely 2026-06-29-llm-auth-routing (routing doc) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/onboarding/design.html#direction-2026-11`](current/onboarding/design.html#direction-2026-11)。 |
| Settings / 设置 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/settings.tsx` | [`current/settings/`](current/settings/design.html) | hub-settings-redesign; req090-alpha-surfaces。自渲染 Code Puppy overlay(不嵌上游 dialog-settings),只消费 typed adapters。**设计中(待 owner 批准)**:`2026-10-30-req236-ux-config-pages/`(快捷键格式说明与真实默认值 → `#set-shortcuts`;工具行去掉「计费:未知」、说明文字 → `#set-tools`)。**已并入**:「工具」节的「Code Puppy 文档工具」组(ac#1578 已落地,照代码并入 `#set-tools-bundled`,2026-10-31;无增量稿,依据是票面 owner 裁决);台账 [`current/settings/components.md`](current/settings/components.md) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/settings/design.html#direction-2026-11`](current/settings/design.html#direction-2026-11)。 |
| Permission confirm / 权限确认 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/permission-watcher.tsx` + `PermissionDialog.tsx` | [`current/conversation-timeline/`](current/conversation-timeline/design.html#overlays)(§8.6 ③ 批准面板) | req090-alpha-surfaces。读 PermissionV2、经 Code Puppy Dialog 原子提交;不再挂上游 dock。2026-10-10 起面板的活稿是时间线 §8.6 ③(非模态、关不掉,owner 批准,台账行「时间线弹出层统一」)。**已并入**:`2026-10-30-req236-permission-cards/`(owner 2026-10-30 批准;五态:本次会话内允许 / 在此项目中始终允许 / 只能允许一次 / 委派 / 没存上,ac#1575 已落地,照代码并入时间线 §8.6.1 [`#approval-states`](current/conversation-timeline/design.html#approval-states),2026-10-31;与稿 7 处差异列在该节末);**已实现,待合并**:`2026-11-13-permission-risk-display/` + `2026-11-13-1314-risk-tag/`(标题后的风险档位标签与「风险未知」,时间线 §8.6.2 `#permission-risk`;owner 2026-11-13 批准,ac#1314) |
| General Dialog / 通用弹窗 | partial | `ui-mac/src/renderer/codepuppy-ui/Dialog.tsx` | — | req090-alpha-surfaces (Dialog); alpha Dialog hosts only alpha consumers |
| Boot / Surface recovery / 恢复 | codepuppy-ized | `ui-mac/src/main/db-safety-boot.ts` + `renderer/codepuppy-ui/surface-boundary.tsx` | — | req090-alpha-surfaces (Recovery); #334。两面(boot.recovery / inline.surface-recovery)manifest lineage 均 = alpha;Code Puppy Recovery 单向门,不回落 legacy |
| Session workspace / 会话工作区 | codepuppy-ized | `ui-mac/src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx` | [`current/session-workspace/`](current/session-workspace/design.html) | composer-model-redesign; req090; 2026-07-24-session-seam-baseline (REQ-125). release default = alpha,零消费上游 session 叶(时间线/右栏四面板已自持;composer 接线随 C7),manifest lineage = alpha。**已并入**:`2026-10-30-req236-ux-core-pages/`(owner 2026-10-30 批准;顶栏标题与侧栏同一显示规则(ac#1589)、状态跟随等待信号、空闲不显示(ac#1588),照已出货代码并入 §顶栏 `#conv-header`,2026-10-31;与稿差异列在 `#conv-header-diff`) **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/session-workspace/design.html#direction-2026-11`](current/session-workspace/design.html#direction-2026-11)。 |
| Toast | codepuppy-new | `ui-mac/src/renderer/codepuppy-ui/Toast.tsx` | 去留规则:[`current/shell-sidebar/design.html#toast-lifetime`](current/shell-sidebar/design.html#toast-lifetime)(外观仍沿用代码,无单独稿) | `2026-11-12-error-message-lifetime/`(owner 2026-11-12 批准;未恢复问题入口 → `current/shell-sidebar/design.html#problems`) |
| Command palette (Cmd-K) / 会话搜索 | codepuppy-new | `ui-mac/src/renderer/codepuppy-ui/codepuppy-session-search.tsx` | [`current/session-search/`](current/session-search/design.html) | REQ-126 CODE-F(#659)。命令**总线**仍是上游 `app/src/context/command.tsx`;`command.palette` 的注册与面板本体归 alpha 壳(上游三处注册随被顶替的叶一起消失)。承诺面只有「按标题搜会话 + 按结果来源 server 跳转」,不含文件搜索/命令执行/跨服务器检索 **2026-11-18 新视觉方向已并入**(owner U-05 批准;增量稿 `2026-11-18-ui-refresh/` 冻结,含设计审计 R1 核对与令牌终表):[`current/session-search/design.html#direction-2026-11`](current/session-search/design.html#direction-2026-11)。 |

## Gaps

**Replacement backlog** (`lineage !== target` in the manifest — hybrid surfaces
owner-targeted for full alpha, 2026-07-21):
- **General Dialog** (`overlay.dialog`) — hybrid host; bridges upstream + alpha consumers.

(Settings, Permission, Recovery — and, since REQ-125 C7/C8, Session workspace,
Conversation timeline, and Composer — are now `alpha` in the manifest; no longer
gaps.)

**Implementation without design** (alpha surface, no mock):
- **Automations panel** — 2026-11-18 起有已批设计 [`current/automations/`](current/automations/design.html)(新视觉方向),待实现。
- **Onboarding** — 2026-11-18 起有已批设计 [`current/onboarding/`](current/onboarding/design.html),待实现。
- **Command palette / 会话搜索** — 2026-11-18 起有已批设计 [`current/session-search/`](current/session-search/design.html)(轻弹层、单层焦点),待实现。
- **New session** — alpha leaf, relies on composer mock only.

Active delivery state for these gaps belongs in GitHub Issues, not this file.
