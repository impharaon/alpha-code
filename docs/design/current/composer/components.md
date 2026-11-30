---
id: UI-composer-components
summary: 会话输入框组件的设计增量、批准版本与实现入口。
title: composer component ledger
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-11-30
review_after: 2027-03-19
---

# Composer 组件台账

[`design.html`](design.html) 的组件与其交付生命周期的对照。字段定义与本层的用途见
[`../../README.md`](../../README.md#componentsmd-fields)。

**本台账从 2026-09-19 起建,覆盖是部分的,不要当完备清单读。** 整页的分区枚举见活稿各节;
这里只登记从本日起走增量纪律的组件,早于本层的组件不回填(同
[`../session-workspace/components.md`](../session-workspace/components.md) 与
[`../conversation-timeline/components.md`](../conversation-timeline/components.md)
的「未登记(历史)」约定:回填的收益不抵改错的风险)。

锚目前是分区级(`#anatomy` 等),组件级锚在增量并入活稿时铸造。

视觉证据(双主题 × 宽窄 × 正反向,逐项对照已批帧):
[`docs/verification/2026-09-20-1353-send-blocked-visuals/`](../../../verification/2026-09-20-1353-send-blocked-visuals/README.md)。

## 组件

| 组件 | 锚 | 增量稿 | 设计定稿 | 实现票 | 落地 | 代码入口 | 状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 发送被拦下时的输入框提示(提示槽第四个成员) | [`#send-blocked`](design.html#send-blocked) | [`2026-09-19-req160-send-blocked-notice/`](../../2026-09-19-req160-send-blocked-notice/frame.html) | 2026-09-19 | ac#1353 | 2026-09-20 | `codepuppy-ui/codepuppy-composer.tsx` 的 `sendBlocked()` + `.a-comp-send-blocked`(`codepuppy-composer.css`);文案 `codepuppy.composer.sendBlocked` / `sendBlockedWhy`;判据钩子 `data-codepuppy-composer-blocked` | 已落地 |
| 运行权限菜单三档(全部批准 / 请求审批 / 只读) | [`#perm`](design.html#perm) | —(活稿 §07 自最初提交即为三档,早于本层;`#1413` 只把第一档措辞与映射改成落地形状,未出增量稿) | — | ac#1413 | 2026-09-24 | `codepuppy-ui/codepuppy-composer.tsx` 的 `PermChip` / `PERM_TEXT` / `PERM_ICON`;映射表 `codepuppy-ui/composer-state.ts` 的 `PERM_AGENT`;主进程注入 `main/codepuppy-config-injection.ts` 的 `alpha-ask`;文案 `codepuppy.composer.permAllow*` / `permAsk*` / `permReadonly*`;`.a-chip-perm[data-mode]`(`codepuppy-composer.css`) | 已落地 |
| 附件条(图片缩略图、文件卡、读取路径标签、卡内拒绝、看大图浮层、溢出横排) | `#attachments` | [`2026-10-30-req236-attachments/`](../../2026-10-30-req236-attachments/frame.html) | — | ac#1553 | — | 现状:`codepuppy-ui/codepuppy-composer.tsx`(`.a-comp-atts` / `.a-comp-att`,拒绝走 toast)· `composer-attachments-core.ts` | 设计中 |
| 模型状态行(提示槽:正在读取 / 满 10 秒说明卡点 + 重试 / 满 30 秒 + 重启引擎)与「平台模型清单暂时取不到」;删除全局清单失败横幅 | `#model-status` | [`2026-10-30-req236-model-status/`](../../2026-10-30-req236-model-status/frame.html) | — | ac#1557 | — | 现状:`codepuppy-ui/codepuppy-composer.tsx`(`.a-comp-model-alert`,「正在同步…」只挂在 `recovering`)· 全局横幅 `codepuppy-ui/Banner.tsx`(`CatalogFailureBanner`)经 `renderer/index.tsx` 挂载 | 设计中 |
| 模型按钮的品牌图标(取代固定「α」;未选为中性图形) | `#model` | [`2026-10-30-req236-model-picker/`](../../2026-10-30-req236-model-picker/frame.html) | — | ac#1558 | — | 现状:`codepuppy-ui/codepuppy-composer.tsx:467-469`(写死「α」)· `composer-reskin.css:91-111`(疑似死样式) | 设计中 |
| 原三档运行权限菜单（四档增量已取代此说明） | [`#perm`](design.html#perm) | [`2026-10-30-req236-permission-cards/`](../../2026-10-30-req236-permission-cards/frame.html#tier-menu) | 2026-10-31 | ac#1575 | 2026-10-31 | `codepuppy-ui/codepuppy-composer.tsx` 的 `PermChip`(`PERM_TEXT` 的 `codepuppy.composer.perm*Hint`;底部 `.a-pop-note[data-perm-boundary]` = `codepuppy.composer.permBoundary`)· `codepuppy-composer.css`(`.a-pop-item[data-perm]` 折行、菜单宽 300) | 已由四档权限增量取代（原稿保留） |
| 模型 + 推理强度合并按钮与选择卡(分档滑条) | `#picker`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/codepuppy-composer.tsx`(推理强度按钮 520–612)· `codepuppy-composer-model.tsx` · `brand-icon.tsx` | 设计定稿 |
| 托盘(项目 / 文件 / 插件) | `#plus-menu`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/workspace-chip.tsx` · `codepuppy-composer.tsx` | 设计定稿 |
| 「+」菜单(添加附件、计划模式、助手;首页向下、会话向上) | `#plus-menu`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `codepuppy-ui/composer-autocomplete.tsx`(`buildAssembleRows`)· `home.css`(`.a-pop-up`) | 设计定稿 |
| 四档权限选择器、无沙盒确认与持续高亮、非 macOS 如实说明 | [`#tier-popover`](design.html#tier-popover) / [`#unsandboxed-confirm`](design.html#unsandboxed-confirm) / [`#active-pill-states`](design.html#active-pill-states) / [`#non-mac-honest-state`](design.html#non-mac-honest-state) | [2026-11-30-safety-4tier-selector/](../../2026-11-30-safety-4tier-selector/frame.html#tier-popover) | 2026-11-30 | ac#W2-S9 | 2026-11-30 | [`PermChip`](../../../../packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.tsx) · [`CSS`](../../../../packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.css) · [`组件检查`](../../../../packages/ui-mac/src/renderer/sidebar/shell-commands.test.ts) · [`浏览器检查`](../../../../packages/ui-mac/src/renderer/codepuppy-ui/composer-popover-gap.browser.test.ts) | 已落地（非 macOS 确认框的沙盒边界句存在冻结输入冲突，待裁定） |
