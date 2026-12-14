---
id: UI-customization-center-components
title: customization center component ledger
summary: 定制中心组件的设计增量、批准依据与实现入口。
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-13
review_after: 2027-01-16
---

# 定制中心组件台账

[`design.html`](design.html) 的组件与其交付生命周期的对照。字段定义与本层的
用途见 [`../../README.md`](../../README.md#componentsmd-fields)。

**这是本页的第一份台账,覆盖是部分的,不要当完备清单读。** 历史行取自活稿现有
分区(四级货架 v6 及其血统),只登记分区级、不逐个回填叶控件;组件级锚按
[`../../README.md`](../../README.md) 的增量五步序**在每个组件下次被动到时补**。

两条读法约定,与 [`../conversation-timeline/components.md`](../conversation-timeline/components.md)
一致:

- **`未登记(历史)` 的行不参与「台账没有仍开着的行 = 已对齐」这条判据。** 它们
  早于本层存在,实现票已不可靠追溯。
- **`设计中` 的行,锚是已约定但尚未存在的 id** —— 增量帧获批并入活稿的那一刻
  才写进 `design.html`。这是 README 增量五步序的第 2 步(先定锚再画),不是断链。
  本文件目前的 `设计中` 行来自 `2026-10-30-req236-ux-config-pages/` 与
  `2026-11-14-local-plugin-install-preview/`(后者随规格待审)。

## 组件

| 组件 | 锚 | 增量稿 | 设计定稿 | 实现票 | 落地 | 代码入口 | 状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 本地插件包导入预览屏 | `#import-preview` | [`2026-08-02-req128-local-plugin-import/`](../../2026-08-02-req128-local-plugin-import/frame.html) | 2026-08-02 | ac#784 | 2026-08-02 | `renderer/extensions/extension-hub.tsx`(`runImportFolder` 分流 + `localPlugin` 预览弹窗)· 判定与文案真源 `main/claude-plugin-intake.ts` | 已落地 |
| 已装扩展包区块(含每技能开关 · 整包移除) | `#installed-packs` | [`2026-08-02-req128-local-plugin-import/`](../../2026-08-02-req128-local-plugin-import/frame.html) | 2026-08-02 | ac#784 | 2026-08-02 | `renderer/extensions/extension-hub.tsx`(`InstalledPackagesSection` / `PackageComponentRow` / `InstalledRow` 的拒绝行) | 已落地 · 「已安装页」呈现已被 `#hub-tabs` 取代(连接器页「已安装」一行) |
| 装后启用与生效状态流(含待重载态) | `#enable-flow` | [`2026-08-02-req128-local-plugin-import/`](../../2026-08-02-req128-local-plugin-import/frame.html) | 2026-08-02 | ac#784 | 2026-08-02 | `renderer/extensions/use-extensions.ts`(`localPluginConfirm` / `uninstallPackage` 各接一次 `refreshEngine`) | 已落地 |
| 推荐页四级货架 | `#featured` | `2026-07-18-req104-four-shelf/` | 2026-07-18 | ac#397 | — | `renderer/extensions/extension-hub.tsx` | 未登记(历史)· 列表呈现已被 `#hub-tabs` 取代 |
| 浏览卡分级 chip + 「未分级」尾组 | `#browse` | `2026-07-18-req104-four-shelf/` | 2026-07-18 | ac#397 | — | `renderer/extensions/extension-hub.tsx` | 未登记(历史)· 列表呈现已被 `#hub-tabs` 取代 |
| 详情页事实段 + 组件与来源段 | `#detail` | `2026-07-18-req104-four-shelf/` | 2026-07-18 | ac#397 | — | `renderer/extensions/extension-detail.tsx` | 未登记(历史) |
| 降级与失败态(拉取失败 / 复审过期 / 保守处理) | `#states` | `2026-07-18-req104-four-shelf/` | 2026-07-18 | ac#397 | — | `renderer/extensions/extension-detail.tsx` | 未登记(历史) |
| 已安装行:启用开关 · 会话开关 · 归档警示 | `#policy` | `2026-07-18-req104-four-shelf/` | 2026-07-18 | ac#395 · ac#408 | — | `renderer/extensions/extension-hub.tsx`(`InstalledRow`) | 未登记(历史)· 列表呈现已被 `#hub-tabs` 取代 |
| 整包事实段 | `#packrel` | `2026-07-17-req104-pack-facts/` | 2026-07-17 | ac#396 | — | `renderer/extensions/extension-detail.tsx` | 未登记(历史) |
| 页签与列表结构(三页签:连接器 / 技能 / 助手;单行列表 = 图标 + 名称 + 一行描述 + 一个动作;「添加 ▾」取代「导入」;每页顶部「已安装」、技能与助手页「推荐 / 系统」分段;子锚 `#hub-connectors-r236` `#hub-add` `#hub-skills-r236` `#hub-agents`(2026-11-18 起前两个改名,原名给新视觉方向的帧)) | `#hub-tabs` | [`2026-10-30-req236-ux-config-pages/`](../../2026-10-30-req236-ux-config-pages/frame.html) | 2026-10-31 | ac#1594 | 2026-10-31 | `renderer/extensions/extension-hub.tsx`(`TABS`、`InstalledRow`、`EntryRow`、`PackageRow`、`CloudConnectorRow`、`addItems`、`Segments`)、`builtin-controls-panel.tsx`(「系统」分段) | 已落地(与批准稿的 7 处差异按代码画,列在 `design.html#hub-tabs` 末尾) |
| 云能力 · 云端任务详情(首屏「做什么 / 最长运行 / 发送内容 / 结果 / 费用」,其余收进开发者详情) | `#cloud-task` | [`2026-10-30-req236-ux-config-pages/`](../../2026-10-30-req236-ux-config-pages/frame.html) | — | —(待开票) | — | 现状:`renderer/extensions/extension-detail.tsx`(`cloudSpec` 段);条目文字 `renderer/extensions/codepuppy-catalog.json` | 设计中 |
| 云能力 · 云连接器详情(工具先写自然语言名称,技术名进折叠;状态写下一步) | `#cloud-connector` | [`2026-10-30-req236-ux-config-pages/`](../../2026-10-30-req236-ux-config-pages/frame.html) | — | —(待开票) | — | 现状:`renderer/extensions/extension-detail.tsx`(`isCloudConnector` 段)、`extension-hub.tsx`(云能力页卡) | 设计中 |
| 导入预览 · 整包安装(「整包安装 / 转换说明 / 无法生效的内容」三段、类型与来源标签、连接器行的待授权与登录、最新版本 / 密钥转存提示与「固定版本(选填)」、插件市场多包、认不出时一句原因) | `#import-preview-connectors` | [`2026-11-14-local-plugin-install-preview/`](../../2026-11-14-local-plugin-install-preview/frame.html) | — | —(待开票) | — | 现状:`renderer/extensions/extension-hub.tsx`(`localPlugin` 预览弹窗)· 判定与文案真源 `main/claude-plugin-intake.ts` | 设计中(待审) |
| 添加确认框一句话(不写配置文件路径;未完成审核的写默认关闭)与「待生效」状态词 | `#enable-flow` | [`2026-10-30-req236-ux-config-pages/`](../../2026-10-30-req236-ux-config-pages/frame.html) | — | —(待开票) | — | 现状:`renderer/extensions/install-confirm.tsx`、`use-extensions.ts`(生效状态) | 设计中 |
| 简化:列表行只留「+」/「…」、开关进「…」菜单、点「+」装好即开启(要登录 / 要令牌时各一个小窗)、管理页(权限 / 账户 / 关于)、搜索结果标出处;子锚 `#hub-simple-list` `#hub-simple-menu` `#hub-simple-install` `#hub-simple-manage` `#hub-simple-search` | `#hub-simple` | [`2026-11-15-plugin-package-install-and-card/`](../../2026-11-15-plugin-package-install-and-card/frame.html) | — | —(待开票) | — | 现状:`renderer/extensions/extension-hub.tsx`(`InstalledRow`、`InstalledPackageRow`、`MoreMenu`)、`install-confirm.tsx`、`ext-authz.tsx`、`extension-detail.tsx` | 设计中 |
| 云能力 · 发送云端任务前的额度与准入(卡片 + 名称 — 值列表写余额额度,Banner 写能不能发;发送按钮靠右;只作提示,不拦提交) | `#cloud-preflight` | [`2026-11-13-1686-cloud-form-preflight/`](../../2026-11-13-1686-cloud-form-preflight/frame.html)(退回)· [`-r2/`](../../2026-11-13-1686-cloud-form-preflight-r2/frame.html)(停在组件库缺口)· [`-r3/`](../../2026-11-13-1686-cloud-form-preflight-r3/frame.html)(定);组件 [`2026-11-13-library-card-kv/`](../../2026-11-13-library-card-kv/frame.html) | 2026-11-13 | ac#1686 | — | 现状:`renderer/extensions/cloud-form-box.tsx`(预留行 `data-cloud-hold`)、`cloud-dispatch-box.tsx`、`extension-hub.css`(`.codepuppy-ext-cloudrun` 按钮行);文案 `cloud-failure-copy.ts`、`cloud-job-lifecycle.ts`(`dispatchError`) | 已实现(待合并) |
| 连接器页(共用页头、两列无框行、状态小字) | `#hub-connectors`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/extensions/extension-hub.tsx`(`EntryRow` / `PackageRow` / `InstalledRow`)· `extension-hub.css` | 设计定稿 |
| 已安装行「…」菜单(纯文字) | `#hub-row-menu`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/extensions/extension-hub.tsx`(`MoreMenu`) | 设计定稿 |
| 技能页 | `#hub-skills`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/extensions/extension-hub.tsx` · `builtin-controls-panel.tsx` | 设计定稿 |
| 管理页(账户 / 权限 / 关于) | `#hub-manage`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `renderer/extensions/extension-detail.tsx` | 设计定稿 |
| 本机文件条目(名称后目录小字、与包同一「…」菜单、「本项目」组里的项目同意两态、收起的「已移除」组与「+」重新加入、移除 / 重新加入提示、管理页「来源」写完整路径);子锚 `#hub-native-skills` `#hub-native-connectors` `#hub-native-menu` `#hub-native-removed` `#hub-native-rejoin` `#hub-native-manage` | `#hub-native`(活稿 `#hub-native` 节) | [`2026-11-27-1776-native-entries/`](../../2026-11-27-1776-native-entries/frame.html) | 2026-11-27 | ac#1776(片 6b) | 2026-11-27 实现(#1776 片 6b 分支提交,待合并) | `packages/ui-mac/src/renderer/extensions/extension-hub.tsx`(`NativeRow` / `NativeStatus` / `NativeRemovedGroup` / `nativeMenu`,沿 `MoreMenu`、`Group`、`RowStatus`、`Tooltip`、`pushToast`)、`extension-detail.tsx`(`NativeSourceDetail`);数据 `packages/ui-mac/src/main/native-sources.ts`、`src/shared/native-source-view.ts` | 已实现 · 待合并(设计定稿 owner 2026-11-27「按稿做（推荐）」,经编排器转达;答的是收起的「已移除」组、名称后目录小字、移除提示多一句三处) |
| JS/TS 插件安装风险确认、列表标记与异常停用恢复通知 | [#runtime-install-risk](design.html#runtime-install-risk) · [#runtime-list-states](design.html#runtime-list-states) · [#quarantine-banner](design.html#quarantine-banner) | [2026-11-30 增量稿](../../2026-11-30-js-runtime-plugin-ux/frame.html) | 2026-11-30 | ac#W2-S17 | 2026-12-01 | [风险框、列表与通知](../../../../packages/ui-mac/src/renderer/extensions/runtime-plugins.tsx) · [定制中心](../../../../packages/ui-mac/src/renderer/extensions/extension-hub.tsx) · [会话工作区](../../../../packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx) | 已落地 |
| 远端技能同意条 | `#mcp-skill-consent` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-skill-consent`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | `codepuppy-ui/mcp/mcp-skill-consent-bar.tsx` · 连接器行挂载 `codepuppy-ui/mcp/mcp-skill-consents.tsx` · 主进程 `main/mcp-skill-consent-host.ts` · 模型 `shared/mcp-extension-views.ts` (`skillConsentBarView`) | **已实现** |
| 远端技能更新条 | `#mcp-skill-consent-updated` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-skill-consent-updated`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | `codepuppy-ui/mcp/mcp-skill-consent-bar.tsx`(`update` 分支) · 连接器行挂载 `codepuppy-ui/mcp/mcp-skill-consents.tsx` | **已实现** |
| 安装与授权四步(安装 → 填密钥 / 去授权 → 等浏览器 → 结果;装完缺什么就直接打开对应的框;取消立即停转并落到「待配置」/「待授权」;密钥被拒留在框里保留输入;授权失败说原因并给「复制诊断码」「重置授权配置并重试」);子锚 `#hub-stage-install` `#hub-stage-api-key` `#hub-stage-oauth` | `#hub-install-and-auth-flow` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#hub-install-and-auth-flow) | 2026-12-07 | ac#1994 | 2026-12-07 实现(#1994 Slice 2 分支提交,待合并) | `packages/ui-mac/src/renderer/extensions/package-account-dialog.tsx`(`PackageApiKeyDialog` / `PackageOAuthDialog`)、`extension-detail.tsx`(`InstalledPackageDetail` 的 `stagePrompt`)、`extension-hub.tsx`(装完读投影 `stageNextAction`)、`use-extensions.ts`(`authorizeMcp`);文案 `package-copy.ts`(`EXTENSION_STAGE_COPY`) | 已实现 · 待合并 |
| 管理页两行状态(账户 / 密钥 × 工具连接;按钮只取投影的 `display.actions`:去授权 / 切换账户 / 填写密钥 / 重连 / 测试连接 / 重置授权 / 重试);后台问题入口同一份投影,已启用即消失 | `#hub-stage-status` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#hub-stage-status) | 2026-12-07 | ac#1994 | 2026-12-07 实现(#1994 Slice 2 分支提交,待合并) | `packages/ui-mac/src/renderer/extensions/package-stage.tsx`(`stageStatusRows` / `PackageStageStatus`)、`extension-detail.tsx`;问题入口 `codepuppy-ui/background-problem-watcher.tsx`(`extensionProblemOf`);运行代码插件行与隔离横幅 `runtime-plugins.tsx`(`runtimePluginState`) | 已实现 · 待合并 |
| 从本机其他工具导入(「添加 ▾」里的显式入口;抽屉:全部 / Claude Code / Codex 分段、三态全选、已安装行不可选、组件数等宽数字、底部「已选 N 项 · M 个组件」、0 项时主按钮不可点;打开时一项都不勾,启动不弹) | `#hub-import` | [`2026-12-07-1994-ux-convergence/`](../../2026-12-07-1994-ux-convergence/frames.html#hub-import) | 2026-12-07 | ac#1994 | 2026-12-07 实现(#1994 Slice 2 分支提交,待合并) | `packages/ui-mac/src/renderer/extensions/external-import-sheet.tsx`(`ExternalImportSheet`,沿 `Sheet` / `SegmentedControl` / `DataTable` / `Checkbox`)、`extension-hub.tsx`(`addItems` 的 `external`);数据 `main/ecosystem-import.ts` | 已实现 · 待合并 |
| 多连接器扩展包详情(头部 + 唯一一排页签:连接器 / 工具 / 技能 / 助手 / 调用记录;权限下拉同宽同右边线);子锚 `#multi-connector-tools` `#multi-connector-skills` `#multi-connector-agents` `#multi-connector-calls` | `#multi-connector-detail` | [`2026-12-10-037-ux-frames/`](../../2026-12-10-037-ux-frames/frames.html#multi-connector-detail) | 2026-12-11 | — | 2026-12-13(#2007) | [`installed-package-detail.tsx`](../../../../packages/ui-mac/src/renderer/extensions/installed-package-detail.tsx)(`InstalledPackageDetail`;技能 / 助手页签的行点开详情 `onOpenEntity`) | 已落地 |
| 四频道统一列表(连接器 / 技能 / 助手只列单个条目,扩展包带来的条目标「来自 包名」;整包只在「扩展包」频道,分「本机全局」「当前项目」与「推荐扩展包」组;卡片来源标签 来自 包名 / 本机全局 / 当前项目 / 系统内置,两列等高、动作位定宽 72;项目待允许的条目就地「允许」;左栏「已安装扩展包」每个包只列一次;「添加 ▾」随频道,「检查更新」各频道同位;内部助手与黑白名单条不显示);子锚 `#hub-agents-list` | `#hub-skills-list` | [`2026-12-10-037-ux-frames/`](../../2026-12-10-037-ux-frames/frames.html#hub-skills-list) | 2026-12-13 | — | 2026-12-13 实现(分支提交,待合并) | [`extension-hub.tsx`](../../../../packages/ui-mac/src/renderer/extensions/extension-hub.tsx)(`EntityCardRow` / `ChannelInstalled` / `RecommendedGroup` / `ADD_ON_PAGE`)· [`builtin-controls-panel.tsx`](../../../../packages/ui-mac/src/renderer/extensions/builtin-controls-panel.tsx)(`embedded`)· [`extensions-sidebar.tsx`](../../../../packages/ui-mac/src/renderer/features/extensions/extensions-sidebar.tsx)· [`installed.ts`](../../../../packages/ui-mac/src/renderer/features/extensions/installed.ts)(`packageEntityCards` / `provenanceLabel` / `isInternalAgent`) | 已实现 · 待合并(取代 `#hub-tabs` 的「推荐 / 系统」分段) |
| 技能详情 / 助手详情(与扩展包详情同一头部、元信息行与一排页签;技能:指令说明 · 工具与依赖 N · 附带文件 N;助手:角色设定 · 工具与权限 N · 预载技能 N,预载技能点进技能详情;只读权限 128 宽右对齐;从扩展包详情点进来时返回回到扩展包);子锚 `#hub-agent-detail` | `#hub-skill-detail` | [`2026-12-10-037-ux-frames/`](../../2026-12-10-037-ux-frames/frames.html#hub-skill-detail) | 2026-12-13 | — | 2026-12-13 实现(分支提交,待合并) | [`hub-entity-detail.tsx`](../../../../packages/ui-mac/src/renderer/extensions/hub-entity-detail.tsx)(`HubEntityDetail`,沿 `EntityDetailHeader` / `Tabs` / `DataTable` / `MarkdownProse`);读法 [`main/hub-entity-detail.ts`](../../../../packages/ui-mac/src/main/hub-entity-detail.ts)(包条目读 V2 指令,本机文件读磁盘)· `main/native-sources.ts`(`detail`) | 已实现 · 待合并 |

## 登记时记下的两处现状 —— 已随本次实现闭合

两条都是登记那一刻的真实缺口,现已被 ac#784 关掉。留在这里是为了让后来人看得出
`#installed-packs` / `#enable-flow` 这两行**为什么存在**。

- **已装的扩展包在已安装页曾经是看不见的。** 唯一能看到「包」的地方是目录条目
  的详情页(`extension-detail.tsx` 的 `kind === "package"` 分支),而它只从远程
  目录进得去;本机导入的包没有目录条目,因此结构上到不了。**现在**已安装页有了
  独立的「扩展包」区块(`InstalledPackagesSection`),排在「已安装条目」之前。
- **整包移除曾经只刷新列表、不重载引擎**,而同一个仓里的启停路径
  (`use-extensions.ts` 的 `setInstallState`)已经在调 `refreshEngine` ——
  后果是移除之后技能仍然能用到下次重启。**现在** `localPluginConfirm` 与
  `uninstallPackage` 各自接了一次 `refreshEngine`,失败则如实呈现「待重载」。

## 落地后核对活稿时发现的两处「代码与稿不一致」

活稿按**上线实况**画;下面两条是画的时候发现的、判断属于**代码**该修的部分,
已如实画进 `design.html` 并在帧外标注。处置归 GitHub Issues,不在本文件里裁决。

- **预览屏「不会安装」那一行的灰标,写的是内部原因码**(如
  `control-field-unsupported`),而不是给用户看的话;它下面那句人话是对的。
  同仓的目录扩展包路径早有相反的规矩:每个 skip token **必须**配一句用户读得懂
  的话,少一条就编译不过(见 `renderer/extensions/ext-package-presentation.ts`)。
- **「读不出插件说明」那一屏自相矛盾**:标题行写「其中 1 个本版本可以装」并把它
  列在「会安装」段里,底部确认键却是禁用的「没有可安装的技能」。本机真实语料
  (`receipts` / `session-report`)走得到这个状态。
