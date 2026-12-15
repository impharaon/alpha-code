---
title: shell sidebar component ledger
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-15
review_after: 2027-01-16
---

# Shell sidebar 组件台账

[`design.html`](design.html) 的组件与其交付生命周期的对照。字段定义与本层的
用途见 [`../../README.md`](../../README.md#componentsmd-fields)。

本台账从 2026-11-12 起建,只登记从本日起走增量纪律的组件;早于本层的组件不回填。
弹出提示(Toast)没有单独的活稿,它的帧挂在本页「原语」一节(`#primitives`),所以也登记在这里。

- **`设计中` 的行,锚是已约定但尚未存在的 id** —— 增量帧获批并入活稿时铸造。
- `#problems` 与 `#toast-lifetime` 两节的帧装在 [`frames/`](frames/) 子帧里:它们直接引用正式代码 CSS,
  与本页旧稿的 `design.css` 令牌值不同,同页引用会互相覆盖。

## 组件

| 组件 | 锚 | 增量稿 | 设计定稿 | 实现票 | 落地 | 代码入口 | 状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 未恢复问题入口(侧栏底部一行 + 向上弹层;侧栏收起时「显示侧边栏」按钮上的小点) | `#problems` | [`2026-11-12-error-message-lifetime/`](../../2026-11-12-error-message-lifetime/frame.html) | 2026-11-12 | alpha-code#1687 | — | `packages/ui-mac/src/renderer/sidebar/problems-entry.tsx`(挂在 `codepuppy-sidebar.tsx` footer 账户按钮之上;收起时的小点在同文件顶栏按钮)· 仓 `codepuppy-ui/problems.ts` · 样式 `sidebar/sidebar.css`(由 [`frames/error-lifetime.css`](frames/error-lifetime.css) 并入);帧 [`frames/problems.html`](frames/problems.html) | 已实现(待合并) |
| 弹出提示的去留(后台故障 8 秒收起、同因合并、操作失败保留、启动静默) | `#toast-lifetime` | [`2026-11-12-error-message-lifetime/`](../../2026-11-12-error-message-lifetime/frame.html) | 2026-11-12 | alpha-code#1687 | — | `packages/ui-mac/src/renderer/codepuppy-ui/Toast.tsx`(去留、同因合并、启动静默)· `toast-route-follower.tsx`(离开页面)· `toast.css`;帧 [`frames/toast-lifetime.html`](frames/toast-lifetime.html) | 已实现(待合并) |
| 账户弹层余额卡改用组件库「卡片 + 名称 — 值列表」(外观不变,逐项差异见组件稿) | —(本活稿没有账户弹层的帧;组件稿 [`#popover`](../../2026-11-13-library-card-kv/frame.html#popover)) | [`2026-11-13-library-card-kv/`](../../2026-11-13-library-card-kv/frame.html) | 2026-11-13 | ac#1686 | — | 现状:`packages/ui-mac/src/renderer/sidebar/codepuppy-sidebar.tsx`(`.codepuppy-acct-card` 段)· `sidebar/account-popover.css`(`.codepuppy-acct-card/-row/-k/-v/-pending`) | 已实现(待合并) |
| 外框(顶栏 + 窄轨同色)与常驻顶栏 | `#home`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | 现状:`renderer/sidebar/codepuppy-sidebar.tsx`(`.codepuppy-topbar`)· `session-workspace/session-workspace-shell.tsx`(`WorkspaceTopbar`)· `sidebar/sidebar.css`;窄轨为新组件 | 设计定稿 |
| 工作面(侧栏 / 主区 / 右栏同一块圆角纯白) | `#home`(活稿 `#direction-2026-11` 节;右 / 下灰边 4px、圆角 12px,令牌见 `system/direction.css`) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | 现状:`sidebar/sidebar.css`(`.relative.bg-v2-background-bg-deep.flex-1` 外壳)· `codepuppy-session-workspace.tsx` | 设计定稿 |
| 侧栏(纯白、项目与最近对话、筛选收进放大镜) | `#home`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/sidebar/codepuppy-sidebar.tsx` · `sidebar/sidebar.css` | 设计定稿 |
| 首页(标题、托盘)与首页右栏(文件 / 终端) | `#home-right-panel`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/codepuppy-new-session.tsx` · `home.css` · `session-rail/files/*` · `session-rail/terminal/*` | 设计定稿 |
| 无项目空状态 | `#home-empty`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/sidebar/codepuppy-sidebar.tsx`(`.codepuppy-sidebar-empty-projects`) | 设计定稿 |
| 深色层次 | `#home-dark`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/tokens.css`(三个主题块) | 设计定稿 |
| 账户菜单(从窄轨头像展开的 288px 卡片式弹层:身份栏 + 账户现值卡 + 订阅 / 充值 + 动作行 + 单行外观切换 + 退出登录 + 可复制版本号;浮层外框不出焦点环) | `#account-menu`(活稿 `#direction-2026-11` 节;帧 [`frames/account-menu.html`](frames/account-menu.html)) | [`2026-12-15-account-popover-classic/`](../../2026-12-15-account-popover-classic/frame.html)(取代 [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) 的扁平菜单) | 2026-12-15 | ac#2018 | — | `packages/ui-mac/src/renderer/shell/rail-menu.tsx`(`RailAccountMenu`)· 样式 `shell/shell.css`(`.ui-acct-*`)· `design-system/components.css`(`.ui-pop` 外框焦点) | 已实现,待合并 |
| 有界滚动(三种侧栏的条目区、设置页内容、侧拉抽屉正文各自纵向滚到底;标题 / 筛选 / 底栏不动) | `#shell-scroll-and-clean-preview` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#shell-scroll-and-clean-preview) | 2026-12-07 | ac#1994 | — | `design-system/components.css`(`.cs-body` · `.page` · `.ui-sheet-b` 纵向滚动;`.main` · `.cs` 补 `min-height:0`) | 已实现,待合并 |
