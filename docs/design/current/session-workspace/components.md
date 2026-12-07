---
title: session workspace component ledger
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-10-31
review_after: 2027-01-16
---

# Session workspace 组件台账

[`design.html`](design.html) 的组件与其交付生命周期的对照。字段定义与本层的
用途见 [`../../README.md`](../../README.md#componentsmd-fields)。

**本台账从 2026-08-28 起建,覆盖是部分的,不要当完备清单读。** 整页的分区枚举
见活稿各节;这里只登记从本日起走增量纪律的组件,早于本层的组件不回填
(同 [`../conversation-timeline/components.md`](../conversation-timeline/components.md)
的「未登记(历史)」约定:回填的收益不抵改错的风险)。

锚目前是分区级(`#railsec` / `#files` 等),组件级锚在增量并入活稿时铸造。

## 组件

| 组件 | 锚 | 增量稿 | 设计定稿 | 实现票 | 落地 | 代码入口 | 状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 右栏宽度规则(上限随窗口 + 会话列下限) | `#railsec` | [`2026-08-28-req140-rail-width/`](../../2026-08-28-req140-rail-width/frame.html) | 2026-08-28 | ac#1161 | 2026-08-29 | `session-workspace/rail-width.ts`(`RAIL_MIN_WIDTH` 320 · `RAIL_DEFAULT_WIDTH` 400 · `SESSION_MIN_WIDTH` 480,固定上限已移除)· `session-workspace-shell.tsx`(按实测工作区宽收敛)· `session-workspace.css` | 已实现 |
| 文件查看器(文件面下钻 + html/pdf 就地预览) | `#files` | [`2026-08-28-req108-rail-file-viewer/`](../../2026-08-28-req108-rail-file-viewer/frame.html) | — | ac#244(子票 ac#245 · ac#246) | — | 现状:`session-rail/files/*` 点击写入无消费者的 tab store(悬空);查看器待实现 | 设计中 |
| 终端面沙箱告知(脚条第三项 + 空态一行 + 悬停层) | `#term-sandbox` | [`2026-09-10-req159-sandbox-disclosure/`](../../2026-09-10-req159-sandbox-disclosure/frame.html) | 2026-09-10 | ac#1322 | 2026-09-10 | `session-rail/terminal/terminal-rail-panel.tsx`(脚条项 `data-codepuppy-terminal-foot-sandbox` · 空态行 `data-codepuppy-terminal-empty-sandbox` · 悬停层)· `codepuppy-ui/sandbox-state.ts`(围栏信号在 renderer 侧的唯一读取点,引擎自报) | 已实现 |
| 工作区只读告知(顶栏胶囊;第二宿主 = 首页 / 新对话 chip 尾标) | `#wtop-readonly` | [`2026-09-10-req159-sandbox-disclosure/`](../../2026-09-10-req159-sandbox-disclosure/frame.html) | 2026-09-10 | ac#1322 | 2026-09-10 | `session-workspace/session-workspace-shell.tsx`(顶栏胶囊 `data-codepuppy-workspace-readonly` + 弹层)· `codepuppy-ui/workspace-chip.tsx`(chip 尾标 `data-codepuppy-workspace-chip-readonly`)· `codepuppy-ui/workspace-writable{,-core}.ts`(四态)· `main/workspace-write-probe.ts`(探针本体,只在被围栏的 sidecar 里执行) | 已实现 |
| 顶栏标题与状态(与侧栏同一标题显示规则;状态跟随等待信号;空闲不显示) | `#conv-header` | [`2026-10-30-req236-ux-core-pages/`](../../2026-10-30-req236-ux-core-pages/frame.html) | 2026-10-31 | ac#1588(状态 · 头像)· ac#1589(标题) | 2026-10-31(ac#1588)· 2026-10-30(ac#1589) | `session-workspace/session-workspace-shell.tsx`(`WorkspaceTopbar` 的 `status`、`.a-swk-status--wait`)· `session-workspace-core.ts`(`retrying`;标题 `sessionDisplayTitle`)· `codepuppy-session-workspace.tsx`(把等待信号交给顶栏)· `session-workspace.css` | 已落地(差异列在 `design.html#conv-header-diff`) |
| 会话页(过程步骤、批准面板、输入框与托盘) | `#session`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `session-workspace/session-workspace-shell.tsx` · `codepuppy-session-workspace.tsx` · `session-composer-dock.tsx` | 设计定稿 |
| 会话页深色 | `#session-dark`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/tokens.css` | 设计定稿 |
| 会话页向上展开的弹层 | `#session-popovers`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/composer-autocomplete.tsx` · `codepuppy-composer-model.tsx` | 设计定稿 |
| 右栏(页签、审查) | `#right-panel`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `session-workspace/session-workspace.css`(`.a-swk-rail-tab`)· `session-rail/review/review-panel-view.tsx` | 设计定稿 |
| 右栏四页空状态 | `#right-panel-empty`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `session-rail/{review,files,terminal,artifacts}/*` | 设计定稿 |
| 找不到对话 | `#not-found`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | 现状:上游会话页的找不到状态(`packages/app`),由 Code Puppy 自己的空状态取代 | 设计定稿 |
| 右栏交互视图壳 | `#mcp-app-rail` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-app-rail`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | `codepuppy-ui/mcp/mcp-app-rail.tsx` · 主进程 `main/mcp-app-host*.ts` · 打开/再次打开 `session-timeline/cards/tool-cards.tsx`(`McpToolExtras`) | **已实现** |
| 右栏视图拦截提示 | `#mcp-app-rail-notice` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-app-rail-notice`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | `codepuppy-ui/mcp/mcp-app-rail.tsx` · 模型 `mcpAppRailView` | **已实现** |
| 排队消息(生成中继续发送:每行一个常显「⋯」= 立即发送 / 退回编辑 / 移除;≥2 条才有计数与「清空」;立即发送的行显示「正在插入」;占位「继续输入…」) | `#queue-single-dropdown` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#queue-single-dropdown) | 2026-12-07 | ac#1994 | — | 设计系统 `rich/composer.tsx`(`QueuedInputsBar`)· `features/session-dock/inbox-queue.ts`(`sendNow` 幂等重试 / `takeBack` 取消后读草稿 / 在途行)· `session-workspace/session-composer-dock.tsx`(收件箱事件 → 排队栏;输入框草稿口 `registerDraft`)· `services/engine-events.ts`(`session.inbox.*` 转给 `sync.on`) | 已实现,待合并 |
| 右栏预览(页签栏下直接铺满、不再有历史 / 文件名 / 缩放三行头;页签栏右侧一个「⋯」= 上一个 / 下一个文件、适合宽度 / 原始大小 / 缩小 / 放大、快速查看 / 保存到… / 在访达中显示 / 用默认应用打开 / 在独立窗口打开 / 显示源码,按格式出现,无快捷键;校验 / 下载 / 隔离时正文顶部一条状态条;左栏折叠或拖宽只平移时原生视图跟着走) | `#shell-scroll-and-clean-preview` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#shell-scroll-and-clean-preview) | 2026-12-07 | ac#1994 | — | 设计系统 `primitives/tabs.tsx`(`Tabs.trailing`)· `rich/frames.tsx`(`DocumentPreviewFrame` 只剩状态条)· `features/preview/preview-store.ts`(查看器动作登记 `registerViewerActions`)· `features/preview/session-right-rail.tsx`(`previewMenuEntries`)· `features/preview/{preview-pane,native-document}.tsx`(各来源登记动作;缩放走 `stepZoom`)· `features/preview/native-slot.tsx`(`createBoundsTracker`,观察占位 / 主区 / 外壳盒子与窗口尺寸)· `session-rail/files/{file-viewer-view.tsx,session-rail-files.css}`(查看器进文档流) | 已实现,待合并 |
| 右栏文件页签列表(32px 紧凑行,↑ / ↓ 游走,回车打开) | `#shell-scroll-and-clean-preview` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#shell-scroll-and-clean-preview) | 2026-12-07 | ac#1994 | — | `features/preview/files-panel.tsx`(设计系统 `Tree` + `ui-filelist`)· `design-system/spatial/surfaces.tsx`(`Tree` 的 `class`;刷新时未变的行不重建) | 已实现,待合并;工作区列表拿不到文件大小,样张右侧的字节列没有画 |
