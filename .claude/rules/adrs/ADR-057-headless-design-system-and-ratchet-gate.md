---
id: ADR-057
title: 无头设计系统与机械棘轮门禁
summary: 以单一令牌、四层组件与两条状态契约统一桌面，AST 与 CSS 解析阻止退化。
kind: adr
status: accepted
date: 2026-12-04
owners: [owner]
last_reviewed: 2026-12-04
related: [ADR-048, ADR-056, ADR-058]
paths: [".claude/rules/adrs/ADR-057-headless-design-system-and-ratchet-gate.md"]
active_clauses: {"ui":{"scope":"shared","rule":"统一设计系统、交互语义和可验证性，旧组件库不限定原生实现。"}}
retired_clauses: {}
---

# 无头设计系统与机械棘轮门禁

## 依据与取代范围

- [INT-frontend-authority-architecture I-01～I-04 / U-01（2026-11-30）](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/INT-frontend-authority-architecture.md)：owner「这里我需要的是codepuppy 是前端的唯一权威，并且前端设计是否可以更加结构化，当前前端好像还有些凌乱。其他对上游 OpenCode 的主权策，前端权威归codepuppy其他我都批准。」
- [INT-desktop-ux-standardization I-01～I-14](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/INT-desktop-ux-standardization.md) 与 [U-03 / U-04 / U-05（2026-12-04）](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/originals/INT-desktop-ux-standardization.chat.md#u-05)：U-03「优先考虑架构层级的，逐层优化。然后ui ux 优化使用claude 来主刀设计。」；U-04「确认」；U-05「符合预期，批准……本session 作为 0.3.2 的发包全部纳入本期开发。gemini 只做编排，claude opus主刀开发，codex对抗性审计，全面完成前端优化的所有点。」
- [三模型审查收据及 P-01～P-04](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/discussions/INT-desktop-ux-standardization.md)：继承已吸收的层序、设置重基、原生视图与能力保留结论。

实施按已批准的 [SPEC-desktop-ux-standardization（v1）](../../../docs/specs/desktop-ux-standardization/spec.md) 与 [2026-12-04-ux-v2-samples](../../../docs/design/2026-12-04-ux-v2-samples/self-check.md) 推进。

本决定建立组件与质量边界，与 ADR-056 的所有权/模块图、ADR-058 的预览/富块契约正交；不以组件规则重写引擎权限或数据协议。

## 决定

1. **无头底座与唯一令牌。** 自有 `design-system/` 使用 workspace catalog 对齐的 `@kobalte/core`、`@corvu/drawer`、`lucide-solid` SVG 图标与 `solid-sonner`；构建/安装检查保证只有一个 `solid-js` 实例。`design-system/tokens.css` 是 `--a-*` 唯一声明源，其他 CSS 只引用，不重新声明（含主题变体）；将审查发现的 27 个漂移令牌归并到该源。旧 `codepuppy-ui/tokens.css` 在迁移期间由唯一源导入/生成，不另维护一套值；实际切换在实现片完成。
2. **两条横切契约。** `StatusIndicator` 仅接受闭集 `idle | pending | running | success | warning | error | cancelled`；业务状态由各自 store 映射，不把颜色当状态。`AsyncBoundary` 四态为 `loading | empty | error | ready`；loading 内先静默起步（约 300ms 内），持续等待才显示骨架；error 携可显示错误及可选重试动作，ready 携数据，空态只表达当前结果为空。`DisabledReason` 是 `{ message: string }`，禁用项须向键盘和指针提供同一可读原因；未禁用时缺省 `undefined`，不创造新的禁用政策。字段与状态合法组合由类型和运行时输入校验维护，业务页不再自造 loading/error 小字。
3. **四层约 42 单元。** 以下是组件职责清单，不是通过把若干控件拼成一张截图来凑数；样张按“表面 × 状态 × 键盘行为”呈现，具体视觉由 UX lane 与 owner 定稿。

   | 层 | 单元与边界 |
   | --- | --- |
   | Tier 1 原子（约 14 类） | Button/IconButton、Input/Textarea/SearchInput、InlineEdit、Switch、Checkbox、RadioGroup、Select/Combobox、SegmentedControl/Tabs、Slider/NumberStepper、Dialog/AlertDialog、Popover/HoverCard、DropdownMenu/ContextMenu、Tooltip/Toast、Badge/StatusIndicator/RiskTag；同时承接 Kbd/ShortcutRecorder、DropZone |
   | Tier 2 空间骨架（8 类） | AppShell、ContextualSidebar（Header/Section/Item/Filter）、PageScaffold（fluid/centered 720px）、Breadcrumb、SplitPane/ResizableRail、Sheet/Drawer、Tree、VirtualList/ScrollArea |
   | Tier 3 无领域模式（11 类） | SettingGroup/SettingRow、FormField/Fieldset/SchemaForm、CatalogCard/DirectoryRow、EntityDetailHeader/KeyValueCard、FilterBar、InlineNotice/Banner、EmptyState、Skeleton、StepProcessRow/CollapsibleGroup、ApprovalDockCard、ConsentDialog |
   | Tier 4 数据/代码/富媒体（9 类） | DataTable、Chart/QuotaMeter、CodeBlock/DiffViewer、DiagramFrame、DocumentPreviewFrame、MediaPlayer、ToolCallCard、TerminalView、ComposerSurface（AttachmentChip/QueuedInputsBar/ComposerTray） |

   同一类中的斜线表示同族职责，不表示共享一个实现。P-01 的“14/8/11/9、约 42”是分类规模而非精确导出数量，不能为凑数删掉其点名控件。Markdown、Mermaid、Callout、Math 由第四层富内容能力承接。

   SettingGroup/SettingRow 不自写完整设置，绑定现有 `settings-authority-client` 串行重基 store。SchemaForm 消费已校验表单 Schema，覆盖 MCP Elicitation 的实际字段与错误。ApprovalDockCard 是非阻塞停靠审批，允许继续查看对话；ConsentDialog 是现有必须明确同意场景的阻塞对话框，不能把二者合并成强制模态审批。SegmentedControl 只筛选/切换同一数据集的视图；Tabs 只切异质子面板，绝不承载顶层页面路由。
4. **机械门禁是常规 CI_STEPS 的一项。** 后续在 `scripts/codepuppy-check.sh` 的 `CI_STEPS` 注册 `@ast-grep/cli` / JSX AST + CSS parser 检查，不以正则扫描 TSX 代替语义检查：

   - `shell/`、`features/` 禁止小写 intrinsic `<button>`、`<input>`、`<select>`、`<textarea>`、`<svg>`；也禁止以其他 intrinsic 配 `role="checkbox|switch|tab|tablist|menu|dialog"` 绕过组件库。组件库内部可用实现自身所需的 intrinsic 与无头原语；该例外只属于 `design-system/`，不豁免其令牌、提示和状态规则。
   - 所有受管目录禁止小写 intrinsic HTML 标签的 `title=`；AST 精确区分组件 `title` prop 和 SVG `<title>` 节点，两者不误报。
   - CSS parser 检查声明值及内联 style：禁止硬编码 hex/rgb/hsl/oklch/命名颜色，字号、radius、shadow、z-index 只能消费令牌；唯一令牌源定义值除外。解析颜色上下文，不误判字符串/路径；`inherit`、`currentColor` 等语义值不当成命名色，`transparent` 使用透明令牌。令牌源自身仍检查重复定义及不合法值。
   - 新建的五层目录（`design-system/`、`stores/`、`services/`、`features/`、`shell/`）对适用规则零容忍，不允许新增 allowlist 豁免。`src/renderer/` 下全部存量过渡路径（`codepuppy-ui/`、`sidebar/`、`extensions/`、`automations/`、`wsl/`、`dev/` 及根文件）统一纳入带路径/规则/位置的只减不增棘轮 allowlist，迁走或修复即删除条目，不加新条目、不抬上限、不留未受管盲区；不能通过挪路径或换 role 保留违规。
   - 同一门执行 ADR-056 路径/动态导入方向检查；门必须能区分合法组件 prop 与真正违规，不能用恒红门推动大范围忽略。

## 后果与被否决方案

- 应用维护一个组件/令牌入口，降低业务页发明交互的成本。旧目录迁移期间仍能通过基线，违规只减不增。
- 否决只写文档：不能机械阻止退化。否决一刀切扫描旧目录与 `title` 字符串正则：会恒红或误伤组件 props。数量约 42 与约 27 是输入审查基线，不承诺未来任意页面只能有这些组件。
