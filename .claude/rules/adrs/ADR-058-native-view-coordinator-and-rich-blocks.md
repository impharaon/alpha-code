---
id: ADR-058
title: 原生视图协调、单一预览源与时间线富块
summary: 单一动态预览页签保留全部产物能力，统一原生宿主与富块生命周期，并由同源契约告知模型。
kind: adr
status: accepted
date: 2026-12-04
owners: [owner]
last_reviewed: 2026-12-04
related: [ADR-037, ADR-048, ADR-056, ADR-057]
paths: [".claude/rules/adrs/ADR-058-native-view-coordinator-and-rich-blocks.md"]
active_clauses: {"preview":{"scope":"shared","rule":"预览来源唯一，协调时间线富块和产物操作。"}}
retired_clauses: {}
---

# 原生视图协调、单一预览源与时间线富块

## 依据与取代范围

- [INT-frontend-authority-architecture I-01～I-04 / U-01（2026-11-30）](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/INT-frontend-authority-architecture.md)：owner「这里我需要的是codepuppy 是前端的唯一权威，并且前端设计是否可以更加结构化，当前前端好像还有些凌乱。其他对上游 OpenCode 的主权策，前端权威归codepuppy其他我都批准。」
- [INT-desktop-ux-standardization I-01～I-14](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/INT-desktop-ux-standardization.md) 与 [U-03 / U-04 / U-05（2026-12-04）](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/originals/INT-desktop-ux-standardization.chat.md#u-05)：U-03「优先考虑架构层级的，逐层优化。然后ui ux 优化使用claude 来主刀设计。」；U-04「确认」；U-05「符合预期，批准……本session 作为 0.3.2 的发包全部纳入本期开发。gemini 只做编排，claude opus主刀开发，codex对抗性审计，全面完成前端优化的所有点。」
- [三模型审查收据及 P-01～P-04](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/discussions/INT-desktop-ux-standardization.md)：继承已吸收的层序、设置重基、原生视图与能力保留结论。

实施按已批准的 [SPEC-desktop-ux-standardization（v1）](../../../docs/specs/desktop-ux-standardization/spec.md) 与 [2026-12-04-ux-v2-samples](../../../docs/design/2026-12-04-ux-v2-samples/self-check.md) 推进。

整体取代 [ADR-032](ADR-032-artifact-timeline-preview-ia.md) 的预览 IA、云产物外开限制及 Office 仅提取视图条款；保留其关于 PDF worker 从未交付的历史勘误，不将历史假前提变成已实现事实。

## 决定

1. **右栏只有一个动态预览位置。** 常驻 `审查 | 文件 | 终端`；退役独立 `产物` 工作台 rail tab，文件顶部使用 `全部 | 本次产出` 筛选。点击文件、产物或富块展开，打开/替换唯一动态 `预览` 页签；`< >` 历史存可重开的 `PreviewSource = WorkspaceFile | RunArtifact | McpAppDescriptor | RichBlockSnapshot` 描述符，不存易失 native `viewId`。描述符保留 server/workspace/session/run 来源身份；后退重新解析和授权后打开，不把“返回历史”当授权。
2. **能力不随页签删除。** RunArtifact 的本机/云来源、跨 Run 浏览范围、sha256 复核、流式云下载、下载进度/取消、Quick Look、定位文件/受控外开均承接至文件列表和预览工具条。保留失败/校验状态与重试，不将云端描述符简化为路径。预览统一覆盖 HTML、Word、Excel、PDF、PPT、Markdown、图片（含安全 SVG）、数据及音视频；Office 按已批准的本地组件提供保真阅读，缺组件如实呈现并在设置管理，不伪称已有 viewer。音视频支持时间线 `[mm:ss]` 定位。
3. **窗口内原生视图归单一 NativeViewCoordinator。** main 统一协调贴在主窗口内的两类 `WebContentsView` 宿主（`railPreview` 与 `mcpView`）；`railPreview` 除工作区相对路径外补齐受校验的 `(directory, runId, artifactId)` 产物打开入口，使右栏唯一 `预览` 页签可直接承载本机/已落盘 `RunArtifact` 的 HTML、PDF 与 Office 预览；用户显式外开的独立隔离 HTML `BrowserWindow`（`html-preview-host`）是独立系统窗口，不受主窗口 DOM 模态或模式切换连带隐藏。renderer 提交所属模式、当前活动目标标识、CSS 矩形与模态遮挡态；main 直接读取权威 `win.webContents.getZoomFactor()`（并补齐菜单缩放动作同步广播）做一次坐标换算，不从 renderer 二次上报缩放倍数。给 `mcpView` 补显式可见性协调并将 guest 自发 `resize` 收归协调器，防止非对话模式或模态遮挡期间穿透展示；晚到的异步打开结果按代数丢弃。
4. **纯 Markdown 存储，富块独立渲染。** Session 的消息内容继续是 Markdown；`RichBlockRegistry` 以共享格式定义选择离线 Mermaid、schema 校验 chart、交互 DataTable、Callouts 和 `$...$` 数学。富块成为 morphdom island：`onBeforeElUpdated` 遇已挂载且内容未变的岛跳过内部重绘，`onBeforeNodeDiscarded` 调 dispose；内容变更先释放旧岛再挂载。按内容 hash 与布局/主题条件缓存高度及渲染结果，历史前插先恢复占位尺寸，避免原有约 2 秒结算跳动，不规定绝对零像素抖动或硬毫秒承诺。Mermaid 离线并独立净化 SVG；chart/DataTable 验证数据结构后渲染，损坏内容保留原文和局部错误，不拖垮时间线。图表交互与隔离 HTML 权限不可互相借用。
5. **模型分两层了解能力。** `shared/` 的零 import 格式/schema 清单为唯一真源，renderer 校验器直接消费它；`main/codepuppy-behavior.ts` 保持零 import 字符串字面量（约 250 B 窄摘要），由既有 `config-injection-throat.test.ts` 与 `ext/src/context-injection.ts` 咽喉测试直接与 `shared/` 清单比对逐字一致性与 UTF-8 字节上限，省去额外构建期代码生成脚本。HTML 重型看板和 Office 版式以按需技能提供，不常驻大段规范，也不从 renderer 反向 import 主进程。

## 后果与被否决方案

- 统一入口并减少页签，同时保持产物的数据、身份、下载和跨 Run 能力。原生视图与 DOM 模态/模式切换共享一个显隐决定。
- 否决路径独占的预览模型：会丢云校验和 MCP 重开。否决用 viewId 做历史：进程重建或视图释放后无法恢复。否决将所有富块改存 HTML：丢失可迁移 Markdown，扩大安全面。
- 本提交不迁移历史消息、不删除用户产物、不改变云任务身份/计费与原有权限边界。
