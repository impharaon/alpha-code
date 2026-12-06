---
id: DESIGN-v033-shell-layout-a11y
title: 0.3.3 外壳流式布局、几何、阅读位置与无障碍（Wave 3）技术设计
summary: 冻结 Wave 3 的跨层契约：根文档复位；定制中心与自动化页去掉 Portal 与 fixed，回到外壳主区的文档流，并由前端门禁新增两条规则防止复发；已安装列表与 ⌘K 统一按扩展包投影，不再显示包哈希，选中即进入该包管理页；右栏宽度统一记一份，预览可适合宽度与缩放；终端、侧栏、输入框工具条、卡片路径与时间输入的几何修正；离开对话时冻结时间线引擎窗口，阅读位置不丢；账户菜单与设置同源；命令面板按最佳匹配排组并把焦点交给输入框；开关可访问名、自动化行键盘可开、文档语言随界面；后台活动区分主动取消与失败、按次计时、弹层不越界、显示来源；首次引导「继续」打开模型选择；基准、更新日志与历史工具名三处收尾。
kind: tech-design
status: approved
spec: SPEC-desktop-ux-standardization
spec_version: 1
review:
  rounds: 2
  reviewed_sha: "2029312e48"
  verdict: "approved — R1 双模型对抗审查(Codex gpt-6-astra xhigh、Google Antigravity gemini-4-carbon high)4 Blocker / 13 Major / 7 Minor 合并为 G1–G10 一次吸收;R2 双模型确认:Gemini RECOMMEND MERGE,Codex 确认 R1 全部关闭并提 3 处细化(PPTX 缩放时序、PDF 手动缩放与阅读位置、账户页账本与用量随账号),连同 G4 一行澄清一并吸收(§10 R2 吸收表)"
owners: [owner]
last_reviewed: 2026-12-06
---

# DESIGN-v033-shell-layout-a11y｜外壳流式布局、几何、阅读位置与无障碍 技术设计

本文只记决定：跨 `packages/ui-mac`（main、preload、renderer、`office-preview`、`benchmarks/`）与 `scripts/` 的契约、落点、失败语义及送审前裁决。改哪些文件、先后顺序和具体用例，由实现会话按 `delivery-spec` §1 选定的执行计划决定。§3、§7 已退役，编号不复用。下文 `file:line` 均在本 worktree 的 `4f8b08fdb0` 上读过；Wave 0-A1、0-A2、0-B 已在这个提交里，Wave 1 / Wave 2 只有冻结的设计、尚未合入代码（§8 的开工依赖）。路径省略 `packages/ui-mac/src/` 前缀时写作 `main/…`、`renderer/…`、`shared/…`、`preload/…`；renderer 内的短路径相对 `renderer/`。

`status: approved`：经 R1、R2 两轮双模型对抗审查（Codex + Google Antigravity）吸收后冻结，审查记录见 §10。

## 1. 基线

- **性质**：0.3.2 正式包真机 QA 后的结构性修复，Wave 3，由总跟踪 `impharaon/alpha-work#303` 授权。产品可见行为的权威是已批规格，不另立规格。链接钉在 `4f8b08fdb0e7`：
  - [SPEC-desktop-ux-standardization v1](https://github.com/impharaon/alpha-code/blob/4f8b08fdb0e7/docs/specs/desktop-ux-standardization/spec.md)：AC-01（控件一致、四态可分、键盘可操作、禁用原因可读）、AC-02（四模块切换时左栏与主区一致）、AC-03（离开对话再回来，草稿、阅读位置、终端原样）、AC-05、AC-07（同一预览位置阅读）、AC-10（活动入口：取消结果真实、能回到来源）、AC-11（账户页额度与账单）、AC-12（缓存回收）、AC-13（搜索直达、关闭后可继续原工作）。frontmatter 的 `spec` 指向它。
  - 架构：[ADR-056](../../../.claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md)（四层单向、四级状态、隐藏的对话区保活）、[ADR-057](../../../.claude/rules/adrs/ADR-057-headless-design-system-and-ratchet-gate.md)（无头组件、唯一令牌源、机械棘轮门）、[ADR-058](../../../.claude/rules/adrs/ADR-058-native-view-coordinator-and-rich-blocks.md)（唯一预览、原生视图协调）。
  - 同期冻结设计：[DESIGN-v033-core-reliability](../v033-core-reliability/design.md)（Wave 0，已合入）、[DESIGN-v033-plugins-preview-office](../v033-plugins-preview-office/design.md)（Wave 1 + Wave 2，已冻结、未合入）。本设计不改它们的任何契约；碰到同一文件时，以它们合入后的代码为基底（§8）。
- **覆盖票**（22 张；W3-A / W3-B 见 §8）：

  | 票 | 批 | 本设计承接的小节 |
  | --- | --- | --- |
  | `#1930` 根文档没有复位：白边 8px，外层多出滚动 | W3-A | §4.1 |
  | `#1908` F03 / R13 定制中心、自动化页盖住窄轨与左栏；左栏与页内各有一组分类；两层滚动；标题错位 | W3-A | §4.2 |
  | `#1908` F06 已安装列表显示 32 位哈希与包内组件 | W3-A | §4.3 |
  | `#1908` F04 新建、删除自动化后左栏不更新 | W3-B | §4.4 |
  | `#1908`「补-回收计数」回收后数量不刷新 | W3-B | §4.5 |
  | `#1908`「补-活动来源」同名任务分不出来源 | W3-B | §4.17 |
  | `#1926` 右栏切页宽度跳变；缩栏后预览裁切；时间线图片裁切 | W3-A | §4.6 |
  | `#1929` 终端只占固定高度 | W3-A | §4.7 |
  | `#1927` 对话左栏不能调宽、不能收起单个项目、同名项目分不清 | W3-A | §4.8 |
  | `#1928` 窄窗口推理档与发送按钮换行到左侧 | W3-A | §4.9 |
  | `#1940` 技能卡长路径伸进相邻卡片，常驻横滚 | W3-A | §4.10 |
  | `#1966` 自动化时间输入读不全 | W3-A | §4.10 |
  | `#1948` 自动化任务名无法用键盘打开 | W3-A | §4.10 |
  | `#1970` 生成中的长回答读到一半切模块，回来跳回旧消息 | W3-A | §4.11 |
  | `#1959` 搜索打开会话后焦点落在 BODY；精确标题排在设置之后 | W3-A | §4.12 |
  | `#1973` 搜索选中已装扩展只打开总览，目标在视口外 | W3-A | §4.3 |
  | `#1947` 引导提示「选择模型」进行中，点「继续」却直接关闭 | W3-A | §4.12 |
  | `#1934` 同一账户菜单写「未登录」又给「退出登录」；未订阅看不到套餐入口 | W3-B | §4.13 |
  | `#1941` 设置里的开关没有可访问名 | W3-B | §4.14 |
  | `#1953` 界面是中文，`<html lang>` 恒为 `en` | W3-B | §4.15 |
  | `#1974` 主动取消下载后，设置仍报「没能安装」 | W3-B | §4.16 |
  | `#1976` 取消后重下，新任务显示上一轮的用时 | W3-B | §4.16 |
  | `#1975` 活动弹层的取消、回跳按钮画在面板与窗口之外 | W3-B | §4.17 |
  | `#1939` 时间线基准认不出新版正文，超时不产出指标 | W3-B | §4.18 |
  | `#1559` 旧版更新记录被布局清理删掉，没有决策日志 | W3-B | §4.19 |
  | `#1669` 历史工具卡仍显示旧前缀技术名（只闭合这一条子观察） | W3-B | §4.20 |

  `#1908` 按观察拆在两批，文件不重叠；父故事在两批都合入后整体复验。

## 2. 地面真相

只列本设计依赖的行为。派发书与审计综合（`audit-synthesis-72-tickets.md`）里的结论，凡与下表不符，以下表为准；§10 逐条记录订正。

### 2.1 外壳、复位与页面流

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| `styles.css` 是 0 字节，自 2026-06-14 起如此；`index.html` 上的 Tailwind 类不生成任何样式（没有一份 CSS 引入 `tailwindcss`），`--background-base` 未声明 | `renderer/styles.css`（0 B，`index.tsx:40` 引入）；`renderer/index.html:2`（`style="background-color: var(--background-base)"`）、`:16`（`antialiased overscroll-none … overflow-hidden`）、`:18`（`flex flex-col h-dvh`） | `body` 保留浏览器默认 8px 外边距，外壳 `100vh` 再加上它，文档比视口高 16px（QA：816 / 800）。0.3.0、0.3.1 的复位来自已退役的冻结前端包 |
| 外壳根按视口定高 | `design-system/components.css:752`（`.ui-root.ui-app-shell.fr { width: 100%; height: 100vh; … }`） | 复位后改为跟随 `#root` 的高度，避免 vh 与容器不一致 |
| 首帧背景由预载脚本写在 `<html>` 的内联样式上 | `renderer/public/oc-theme-preload.js`（按主题写 `#080808` / `#fafafa`） | 复位不得再声明背景，也不能用颜色字面量（门禁 color-literal） |
| 两个页面根经 `Portal` 挂进主区宿主；Solid 的 `Portal` 一定先包一层 `<div>` | `extensions/extension-hub.tsx:2410-2412`（`<Portal mount={host}><div class="a-ui codepuppy-page codepuppy-ext-page" … data-top-level-page="hub">`）；`automations/automation-panel.tsx:369-370`（同形，`data-top-level-page="automation"`）；`solid-js@1.9.17` `web/dist/web.js:717-739` | `features/extensions/extensions-page.css` 与 `features/automations/automations-page.css` 用 `.ui-feature-host[…] > .codepuppy-page { position: static }` 复位，`>` 隔着 Portal 的那层 div，**一次也没有命中** |
| 于是页面根仍按各自的 fixed 规则铺满窗口 | `extensions/extension-hub.css:17-23`（`:where(.codepuppy-ext-page) { position: fixed; top: var(--a-topbar-h); left: 0; right: 0; bottom: 0 }`）；`automations/automation-panel.css:13-29`（`position: fixed; left: var(--a-rail-w); …`） | 定制中心盖住窄轨与左栏（`left: 0`），自动化盖住左栏（`left: var(--a-rail-w)`）。这才是 F03 / R13 的根因，不只是「用了 fixed」 |
| 宿主自建回退：没给 `mount` 时自己往 `#root` 里挂一个 fixed 宿主 | `extension-hub.tsx:852-858`；`extension-hub.css:8-13`（`[data-codepuppy-ext-hub] { position: fixed; inset: 0; z-index: 25 }`）；`automation-panel.tsx:168-173`；`automation-panel.css:6-11` | 外壳里两处都传了 `mount`；唯一不传的是遗留测试运行时 `automations/automation-refusal-test-runtime.tsx:188` |
| 已死的页面定位规则 | `sidebar/sidebar.css:83-99`（`html body[data-codepuppy-sidebar] .codepuppy-page { position: fixed; … }`）；`codepuppy-ui/settings.css:3-26`（`.codepuppy-settings-page { position: fixed; … }`）；renderer 里没有任何代码设 `data-codepuppy-sidebar`，也没有元素带 `codepuppy-settings-page` 类（`grep` 为空；设置页已改用 `PageScaffold`） | 删掉。`settings.css` 仍被 `extensions/extension-detail.tsx:17` 引入，只删死规则，不删文件 |
| 死规则被测试钉着 | `codepuppy-ui/settings-surface-ratchet.test.ts:58-68`（断言 `.codepuppy-settings-page` 含 `top: var(--a-topbar-h)` 与 `left: var(--a-rail-w)`）、`:15-20`（断言 `overlay.settings` 挂在 `{ kind: "overlay", host: "app-root" }`） | 删规则时同步改写这两条断言 |
| 前端表面清单仍把三个模式页写成全页浮层 | `shared/frontend-surface-manifest.ts:15-19`（`FrontendSurfaceMount` 只有 route / overlay / inline / boot）、`:156-167`（`overlay.extensions`，`host: "app-root"`）、`:169-180`（`overlay.automations`）、`:228`（`overlay.settings`） | ADR-056 决定 5 要求演进这份清单，不另立。消费方只有开发者检视器与三份测试 |
| 外壳主区按模式分槽，非当前模式 `hidden`（`display: none`） | `design-system/spatial/app-shell.tsx:69-80`；`shell/shell.css:10-11`（`.ui-shell-slot { display: flex; flex-direction: column; flex: 1; min-height: 0; height: 100% }`、`[hidden] { display: none }`）；`shell/app-shell.tsx` 传 `keepAlive={["chat"]}` | 页面在槽里按文档流排版即可；对话区隐藏时保活（ADR-056 决定 4） |
| 主区宿主自身也会滚 | `extensions-page.css`、`automations-page.css`（`.ui-feature-host[…] { … overflow: auto }`）；页内另有滚动容器 `extension-hub.css:179-185`（`.codepuppy-ext-scroll { overflow-y: auto }`）、`automation-panel.css:91` | 页面回到文档流后会出现两层滚动条，宿主须 `overflow: hidden` |
| 定制中心页内有一组分类页签，与左栏分类重复 | `extension-hub.tsx:2417-2431`（`<nav class="codepuppy-ext-tabs" role="tablist">`）；左栏 `features/extensions/extensions-sidebar.tsx:41-56` | 左栏在时只留一组 |
| 顶栏标题按「窄轨 + 默认左栏宽 + 16px」绝对定位 | `design-system/components.css:275`（`.tb-title { position: absolute; left: calc(var(--a-rail-w) + var(--a-sidebar-w) + 16px); … }`）；左栏宽 `--a-sidebar-w: 248px`（`design-system/tokens.css:133`） | 左栏收起或换宽时标题错位（#1908 2026-12-05 评论） |
| 前端门禁只解析 CSS 声明，不保留选择器 | `scripts/assert-frontend-design-system.ts:157-200`（`parseCssDeclarations` 只记 property / value / line / block） | 要禁「页面根 fixed」就得让解析器带上所在规则的选择器 |
| 门禁禁止在内联 style 里声明 `--a-*` | `assert-frontend-design-system.ts:10`、`:269`、`:278` | 运行时宽度不能写成内联的 `--a-sidebar-w`，要用私有变量（§4.8） |
| 棘轮是双向的：实测比登记少也算红 | `assert-frontend-design-system.ts:26`；`scripts/frontend-design-ratchet.tsv:11-13`（automation-panel）、`:106-109`（extension-hub：intrinsic-control 31、html-title 8、role-spoof 5） | 删掉页内页签或改自动化行，要在同一 PR 下调这些计数 |

### 2.2 已安装列表、自动化列表与回收计数

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 左栏「已安装」与 ⌘K「扩展」都读安装账本，按 `${type}:${name}` 去重 | `features/extensions/installed.ts:15-21`；`extensions-sidebar.tsx:24-32`、`:57-70`；`shell/app-shell.tsx:109-115`（⌘K 打开时读 `extIpc.listInstalls`）、`shell/palette-sources.ts:53-63` | 账本里一个扩展包是「一条 bundle 记录 + 每个组件一条记录」 |
| 账本视图给每个非原生包出一条 `kind: "bundle"`、名字是包键的记录 | `main/packages-store/queries.ts:33-63`（`packageView`）、`:87-91`（`listInstalls` 原样返回）；`shared/package-key.ts:3`（32 位十六进制） | 这就是 F06 的哈希；包内组件（`codepuppy-excel`、`git` …）也各自上榜（F06 的 15 项） |
| 定制中心自己的权威是包图投影，有显示名与组件 | `ext-installed-packages`（`main/ext-ipc.ts:375`）→ `InstalledPackagesResultV1`（`preload/types.ts:610-647`）；hub 读法 `extension-hub.tsx:205-211`（`installedPackages`、`packLabel`）、`:286-294`（`packageOwnerOf`）、`:1619-1628`（`orderedPackages`）；`pageOfType` `:119-123` 与 `installed.ts` 的 `sectionOfType` 同一规则写了两份 | 左栏与 ⌘K 改读同一投影；归属表与分区规则只留一份 |
| 定位目标只被单项行消费；包行不消费 | `extensions/ext-hub-state.ts:68`（`installedRowKey`）、`:73`（`openExtHubAt`）、`:81`（`takeHubLocateTarget`）；`extension-hub.tsx:305-314`（`locateRow`）只在 `InstalledRow`（`:2009`）里调用；`InstalledPackageRow`（`:1685`）不调用 | Chrome DevTools、fetch 是包，键没人认领，hub 只开总览（#1973 的根因） |
| 包图投影是整台机器的：每个项目安装的包都在里面 | `ext-installed-packages` 返回全部包；`PackageEffectV1` 只有 `{ kind: "project"; projectPath; projectPathHash }`（`shared/plugin-install.ts:19`），没有 `effect` 即全局（`preload/types.ts:637`） | 左栏与 ⌘K 必须按当前项目过滤，归属键要带作用域（R1 G1） |
| 打开定制中心只写定制中心自己的开关；模式按「设置 → 定制中心 → 自动化」的顺序推出 | `ext-hub-state.ts:53-58`、`:73-78`（只 `setOpen(true)`）；`stores/native-view.ts:21-26`（`desktopMode()` 先看 `settingsOpen()`）；三者互斥的唯一写入口是 `shell/mode.ts:15-19` 的 `setShellMode`，而 `shell/mode.ts` 引 `ext-hub-state.ts`，反向引用会成环 | 在设置页里经 ⌘K 或后台问题提示打开扩展，模式仍是设置，hub 不出现（R1 G1） |
| 进入某包管理页的入口已存在 | `ext-hub-state.ts:53`（`openPackageManagement(packageId)`）、`:61`（`takePackageManagementTarget`）；`extension-hub.tsx:479-490`（打开时取目标、设 `managedPackageId`） | #1973 只需把包目标路由到它，再把焦点交给管理页标题 |
| 自动化左栏只在 `automation-event` 时刷新；保存、删除、启停、全部暂停之后主进程只 `rearmAutomations()`，从不广播 | `features/automations/automations-sidebar.tsx:54-67`；`main/automation-ipc.ts:53`、`:64`、`:76`、`:91`、`:98`；`main/automation-scheduler.ts:49`（`broadcast`）、`:65-82`（`rearmAutomations`，`:69` 全部暂停时提前返回）、`:207`（`tasks-changed` 只在熔断时发） | F04：`AutomationEvent` 已有 `{ type: "tasks-changed" }`（`shared/automation-types.ts:90-93`），在 `rearmAutomations` 的每条路径上发即可 |
| 回收结果把回收**前**的数量摊进结果 | `main/settings-adapters.ts:124-127`（`current.result = { code: "ok", ...before, sweptCount: …, … }`）；消费方 `features/memory/StorageSection.tsx:49`、`:66-67`，`features/settings/sections-system.tsx:52-53`、`:124` | 回收后仍显示「可回收 2、已回收 2」，再点一次才变 0（#1908 补-回收计数） |

### 2.3 几何

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 右栏宽度按面板分别记忆 | `codepuppy-ui/session-workspace/session-workspace-shell.tsx:398-422`（`widths()` 为 `Record<string, number>`，`railWidth()` 读 `widths()[kind]`）、`:515-545`（拖拽与键盘每步 16px）；`session-workspace/rail-width.ts:19`（键 `codepuppy-session-rail-widths-v1`）、`:50-80` | R03 的 400 → 833 → 609 → 400 |
| PDF 以 `#toolbar=0` 装进原生视图；缩栏只改视图边界 | `main/rail-preview-host.ts:551-556`、`:598-604`（`setRailPreviewBounds` 只 `setBounds`） | 内置阅读器保持打开那一刻的缩放，缩栏即裁切；工具栏又被隐藏，用户无从调整 |
| Office 宿主页的 Word 按固定页宽渲染 | `src/office-preview/index.ts:45-61`（`docx-preview`，`breakPages: true`）；PPTX `:63-80` 已是 `fitMode: "contain"` | 约 794px 的页面在 384px 的右栏里只能横滚 |
| 生图卡的 `<img>` 没有尺寸约束，在方形画框里按原始像素铺开 | `codepuppy-ui/session-timeline/cards/cloud-image-card.tsx:440`（`<img … data-cloud-image-generated />` 直接放在 `.a-ig-pic` 里）；`cards.css:1271-1277`（`.a-ig-pic { position: absolute; inset: 0; display: grid; place-items: center }`）、`:1231-1240`（`.a-ig-media { aspect-ratio: 1 / 1; overflow: hidden }`）；只有渲染器路径有 `object-fit: contain`（`:1288-1293`） | 1024px 的图把网格轨道撑到 1024px，画框只露出左上角，蓝圆只剩右下一段弧（R19） |
| 右栏页签的高度链断在 Kobalte 的根元素上 | `features/preview/preview.css:3`（`.pv-rail-root > [role="tabpanel"] { flex: 1; min-height: 0; … }`）；`features/preview/session-right-rail.tsx:62-66`（`<div class="pv-rail-root"><Tabs … /></div>`）；`design-system/primitives/tabs.tsx:40-78`（`KTabs` 根渲染一个 `<div>`，面板在它里面）；`codepuppy-ui/session-rail/terminal/terminal-rail.css:12-13`（`height: 100%` 相对一个自动高的面板） | 终端停在初始高度（#1929） |
| 对话左栏宽度是固定令牌；项目展开状态的 API 已有但没人用 | `components.css:290`（`.cs { width: var(--a-sidebar-w) }`）；`sidebar/sidebar-state.ts:119-142`（`isProjectExpanded` / `toggleProjectExpanded` / `setProjectExpanded`，renderer 内零调用）；`shell/chat-sidebar.tsx:128-167`（每个项目一段 `SidebarSection`，没有收起） | 收起状态与宽度的唯一权威放在 `sidebar-state.ts` |
| 同名项目只在「已归档」里消歧 | `chat-sidebar.tsx:37-44`（`archivedProjects`：重名显示完整路径）；可见项目用 `project.name`（`sidebar/project-display.ts:23-31`） | 可见列表复用同一条消歧规则 |
| 拖拽改宽的钩子已在设计系统里，但未导出 | `design-system/spatial/layout.tsx:53`（`useDragWidth`）、`:81-102`（`ResizableRail` 用它） | 左栏分隔条复用同一个钩子 |
| 输入框工具条允许换行 | `codepuppy-ui/codepuppy-composer.css:43-51`（`.a-comp-bar { display: flex; … flex-wrap: wrap }`）；条内依次是添加、权限、计划、弹性空白、上下文、模型、推理档、发送（`codepuppy-composer.tsx:2252-2304`）；主窗口不设最小宽度（`main/windows.ts:184-200` 的 `createMainWindow`；`:373-374` 的 420×520 属于恢复窗口 `createRecoveryWindow`，R1 G6 订正） | 窄时推理档与发送掉到第二行左侧（#1928） |
| 技能卡标题行不换行、目录标签不收缩 | `extensions/extension-hub.css:443-449`（`.codepuppy-ext-kit-ttl { white-space: nowrap }`）、`:483-491`（`.codepuppy-ext-st { flex: none }`）；目录标签包在 `Tooltip` 的 `.ui-tip-anchor` 里（`extension-hub.tsx:1924-1926`；`components.css:722` `display: inline-flex`，默认不收缩到内容以下） | 长路径把卡片撑出网格（#1940）。完整路径的提示已存在 |
| 时间输入写死 90px | `automations/automation-panel.css:420-422`（`.codepuppy-auto-mini .codepuppy-auto-input { width: 90px }`）；输入 `automation-panel.tsx:643`（`type="time"`） | 中文环境下小时分钟读不全（#1966） |
| 自动化行是可点的 `div`；Tab 先落到「立即运行」 | `automation-panel.tsx:461`（`<div class="codepuppy-auto-row" data-clickable="" … onClick={() => startEdit(task)}>`）、`:506-535`（立即运行按钮） | 任务名需要成为可聚焦的主动作（#1948）。设计系统已有 `DirectoryRow`（`design-system/patterns/catalog.tsx:17-38`：铺满整行的命中按钮 + 并列的动作槽） |
| 活动弹层固定 300px，内容却要求至少 320px | `design-system/components.css:175`（`.ui-popover { width: 300px; padding: 12px }`）；`features/activity/activity.css:2`（`.cp-activity { min-width: 320px; max-width: 400px }`） | 动作按钮画在弹层外（#1975） |

### 2.4 阅读位置、账户、命令面板、引导

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| Markdown 行的引擎只在视口 ±800px 内挂载；出窗时记下实测高度作占位、卸载引擎 | `codepuppy-ui/session-timeline/session-timeline-view.tsx:42-61`（共享 `IntersectionObserver`）、`:708-737`（`MarkdownRow`：不可见时 `getBoundingClientRect().height > 0` 才记占位高，然后 `setEngineLive(false)`） | — |
| 对话槽隐藏（`display: none`）时，观察器对**每一行**报「不相交」，矩形全为 0 | 同上；`shell/shell.css:11` | 视口里正在读的行（含生成中的那条）都被卸载，且因为高度是 0，没记下占位高。回来时行塌成 `contain-intrinsic-size: auto 56px`（`session-timeline.css:49-53`），浏览器恢复的滚动位置随之落到更早的消息上。读旧历史时偏移为零，是因为那些行此前出过窗、已有占位高（QA 三组对照） |
| 高度变化的统一入口在隐藏时也会运行 | `session-timeline-view.tsx:273-281`（`ResizeObserver` → `applySettling` 或贴底跟随）、`:222-240`（`handleScroll`）、`:155-165`（`findAnchor` 用矩形找锚） | 隐藏时矩形全 0，算出来的锚与位移都没有意义 |
| 账户菜单把「没有邮箱」当成「未登录」，且在第一次拿到登录态之前就按未登录渲染 | `shell/rail-menu.tsx:52`（初值 `{ status: "logged-out" }`）、`:56`（`auth().account?.email ?? "未登录"`）、`:57`（登录与否只看 `status`）、`:77` | F08：同一菜单写「未登录」又给「退出登录」 |
| 账户状态在渲染层有一份共享现值，但设置页绕过了它，登出也不清它 | `renderer/account-summary.ts:18`（`accountSummary`）、`:39`（`readAccountSummary`，文件头约定是唯一取值点）、`:66`（`clearAccountSummary`：生产代码零调用，只有 `:88` 的测试重置用它；`:7` 文件头说「侧栏在换号时调」已过时）、`:75`、`:32`；设置页 `features/account/AccountUsagePage.tsx:42`（`createResource(() => accountService.summary())` 直接取）、`:78-82`（`QuotaMeter` 的 `label` 与 `footStart` 写同一句）；套餐与充值页 `preload/types.ts:1269` | 菜单与设置页读同一份现值；登出、换号时清空（R1 G3） |
| 设计系统菜单没有「打开」回调 | `design-system/primitives/menu.tsx:50-63`（`DropdownMenu` 只有 trigger / label / entries / placement） | 打开时刷新账户现值需要补一个可选回调 |
| 命令面板按固定组序排组，组内才按分数 | `features/command-palette/search.ts:8`（`GROUP_ORDER`：设置在最前）、`:74-85`（`rankItems`） | 搜「新对话」时完全相同的会话标题排在第三，默认选中的是设置（#1959） |
| 面板是受控 `KDialog`，没有 `KDialog.Trigger`；关闭时 Kobalte 默认把焦点还给触发器，触发器不存在，焦点落到 `BODY`。打开会话又是异步的 | `command-palette.tsx:65-90`（`choose` 先关再执行）；`renderer/index.tsx:330-336`（`openSearchResult`：先 `await recordWorkspaceOpen`，再 `addSessionTab`、`navigate`）、`:418`；`shell/app-shell.tsx:134-137` | 关闭时自己还焦点；交给输入框的焦点要绑定目标会话，旧会话的输入框在那段等待里仍挂着（R1 G2） |
| 输入框的「聚焦」与「打开模型选择」通道都是每个会话工作区各建一份 | `codepuppy-ui/session-workspace/session-workspace-core.ts:85-97`（`createComposerFocusChannel`）、`:105-116`（`createComposerModelPickerChannel`）；登记点 `codepuppy-composer.tsx:2268`（只有 `mode === "session"` 才登记模型选择）、`:569-579`（`ModelChip` 的 `registerOpen`） | 首页的输入框不登记；外壳与引导拿不到任何一个通道 |
| 引导的「继续」在已登录时与「跳过」调同一个 `finish` | `codepuppy-ui/CodePuppyOnboarding.tsx:25-39`、`:70-75` | 第 2 步「选择模型」标为进行中，点继续却直接关闭（#1947） |

### 2.5 无障碍与活动

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 开关把 `aria-label` 放在 Kobalte 根上；真正的 `<input role="switch">` 没有名字 | `design-system/primitives/toggles.tsx:21-40`（`aria-label={props.ariaLabel}` 在 `KSwitch` 根，`<KSwitch.Input />` 无参）、`:42-60`（Checkbox 同形）；Kobalte 0.13.13 的 `SwitchInput` 只取自己的 `aria-label` / `aria-labelledby`（`chunk/PYSNB6I6.jsx:166-167`） | 调用方已经传了名字（`features/settings/sections-personal.tsx:35`、`design-system/patterns/form.tsx:180`），落错了元素（#1941） |
| 设置行已有标题 id | `design-system/patterns/settings.tsx:26-60`（`createUniqueId`、`aria-labelledby="sr-${id}"`、标题 `id="sr-${id}"`） | 行内控件没给名字时可以引用这个标题 |
| `setLocale` 是改语言的唯一入口，不碰 `<html lang>`；`index.html` 写死 `en` | `i18n/index.ts:161-164`（模块加载即定 `state.locale`）、`:178-182`（`setLocale`）、`:184-198`（`initI18n`）；`index.html:2` | #1953 |
| 运行组件下载的活动 id 跨次复用；`upsert` 保留第一次的 `startedAt`；取消后的终态条目还要留 10 分钟 | `main/runtimes-ipc.ts:148`（`runtime-download:${id}`）；`main/activity-ipc.ts:50-68`（`startedAt: previous?.startedAt ?? …`）、`:21`、`:65`（`retainMs` 默认 10 分钟） | 重下时新任务沿用上一轮的开始时间（#1976） |
| 主动取消返回 `{ ok: false, code: "failed", message: "cancelled" }` | `runtimes-ipc.ts:170-177`；`shared/domain-services.ts:77`（`RuntimeInstallResult` 没有「已取消」）；`features/runtimes/RuntimesPage.tsx:33-37`（非 ok 一律 `toast.error("没能安装…")`） | #1974 |
| 活动行只写类型，不写来源 | `features/activity/ActivityPill.tsx:34-58`（标题、`KIND_LABEL`、进度、用时）；`ActivityItem.origin` 带 `directory` / `sessionID`（`shared/domain-services.ts:9-21`） | 两个同名连接器任务分不出来（#1908 补-活动来源） |

### 2.6 收尾三处

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 基准的就绪判据找旧 Markdown 节点 | `packages/ui-mac/benchmarks/timeline/harness.tsx:66-85`（`:72` `'[data-component="markdown"] [data-markdown-block]'`）；新正文是 `features/timeline/rich-markdown.tsx:129`（`<div class="md-root rich-md …">`，`TimelineMarkdown` 加 `a-tl-md-engine`） | 15 秒必然超时 |
| 子进程失败即整轮作废 | `benchmarks/timeline/run.ts:58-69`（子进程只在成功后写结果）、`:78-86`（三轮串行，一轮失败即抛出）、`:155-168` | 已量到的结果丢失，失败也指不到阶段（#1939） |
| 当前更新记录住在 `settings.json` 的 `updater` 字段；同名的旧物理文件由一次性布局清理删除，删除发生在恢复控制器之前、不留日志 | `main/store-keys.ts:5`（`UPDATER_STORE = "opencode.updater"`）；`main/layer-store.ts:32-44`（该名映射到 `settings.json` 的 `updater` 字段）；`main/layout-cleanup.ts:24-25`（已有包账本或清理标记即返回）、`:83-96`（删 `opencode.updater` 等旧文件）；`main/index.ts:633`（清理）早于 `:1157`（`updater.start()`）；更新器的读写 `main/updater.ts:128-139`（`persistence.get/set/clear`，键 `ready`）；决策日志 `main/updater-controller.ts:153-163` | 当代格式 4/4 有日志，旧物理存储 4/4 零日志（#1559 评论）。清理拿不到当前版本，也不是每次启动都跑；判定与日志只能在更新器里补（R1 G4） |
| 无快照的历史工具卡用原始技术名作卡名 | `codepuppy-ui/session-timeline/cards/tool-card-model.ts:380-391`（`toolCardDispatchOf` 的无快照分支：`name: sanitizedName(part.tool)`，`:383` 起）、`:205-208`（`sanitizedName` 只去不安全字符） | W07.3：`alpha_cloud_access`、`cloud_cloud_dispatch` 的旧前缀照样可见 |
| 开发者详情里的 technical-id 是快照里的持久事实 | `tool-card-model.ts:1762-1787`（`toolDevDetailsOf`）；`tool-cards.tsx:825-840`；ADR-041 决策 4（快照首写后不得覆盖） | 不改（§10 R28） |

### 2.7 停止条件（尚未实测，影响有界）

- **S1 PDF 的适合宽度与缩放机制**：Electron 42.3.3 内置 PDF 阅读器是否认 `#view=FitH`（并在视图改宽后保持适合宽度），以及 `webContents.setZoomFactor` 是否驱动文档缩放。实现第一步用一份多页 PDF 在 833px 打开、拖到 384px，分别量这两条。结论只影响 §4.6 PDF 一行的实现方式，不改契约（适合宽度、手动缩放、阅读位置三项都要）。`setZoomFactor` 不成立时按 §4.6 重新装载（带版本参数、读出并精确恢复阅读位置）；阅读位置也读不出或复位不了，停下回到本设计修订，换能保持位置的渲染方式，不去掉手动缩放（R2 #2）。
- **S2 R19 的卡片身份**：§2.3 从代码推出 R19 是生图卡的直出图片。若用 QA 样例复现时发现是别的卡片，同一条尺寸规则落到那张卡片上即可，不改 §4.6。
- **S3 #1970 修复后的残余偏移**：Chromium 对 `display: none` 子树里的滚动容器会在重新显示时恢复滚动位置（QA 的旧历史对照为零偏移即此）。§4.11 修复后若仍有偏移，在模式切换时补「离开记锚、回来按锚复位」，复用 `findAnchor` / `anchorDelta`，只回改 §4.11。
- **S4 输入框「更多」的断点**：数值由实测整条工具条的固有宽度得出（§4.9），写进 CSS 一处，不作为选项。

## 4. 接口契约

### 4.1 根文档复位（`#1930`）

- `renderer/styles.css` 是复位的唯一位置：
  ```css
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; overscroll-behavior: none; -webkit-font-smoothing: antialiased; }
  #root { width: 100%; height: 100%; display: flex; flex-direction: column; }
  ```
  不声明背景（首帧背景归 `oc-theme-preload.js`），不写颜色字面量。
- `index.html` 去掉不生效的 Tailwind 类与 `style="background-color: var(--background-base)"`；`lang` 的初值改为 `zh-Hans`（默认界面语言；与 §4.15 `htmlLangOf("zh")` 同值，首帧到运行时不翻转），运行时由 §4.15 覆盖。
- `.ui-root.ui-app-shell.fr` 的高度从 `100vh` 改为 `100%`（`components.css:752`），跟随 `#root`。
- 不变量：任意窗口尺寸下 `document.documentElement.scrollHeight === innerHeight`、`scrollWidth === innerWidth`，外层没有白边。

### 4.2 顶级页面回到外壳主区的文档流（`#1908` F03 / R13）

- **去 Portal**：`ExtensionHub` 与 `AutomationPanel` 删除 `mount` 属性、自建宿主回退与 `<Portal>`，页面根直接作为调用方的子元素渲染。`features/extensions/extensions-page.tsx`、`features/automations/automations-page.tsx` 不再持有宿主 signal，直接 `<div class="ui-feature-host" data-feature="…"><ExtensionHub …/></div>`。遗留测试运行时 `automation-refusal-test-runtime.tsx:188` 跟着改为直接渲染。
- **页面根样式**：由主区宿主给出，两个页面各自的 CSS 里写，选择器仍以 `[data-feature="…"]` 限定（下例以定制中心为例）：
  ```css
  .ui-feature-host[data-feature="extensions"] { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
  .ui-feature-host[data-feature="extensions"] > .codepuppy-page { flex: 1; min-height: 0; display: flex; flex-direction: column; border-radius: 0; box-shadow: none; }
  ```
  页内只有一个滚动容器（定制中心 `.codepuppy-ext-scroll`，自动化页 `automation-panel.css:91` 那一个）。宿主不滚。
- **删除**：`extension-hub.css:8-26`（宿主 fixed、`:where(.codepuppy-ext-page)` fixed、`body[data-codepuppy-sidebar]` 规则）；`automation-panel.css` 中 `[data-codepuppy-automations]`、`.codepuppy-auto-page` 的定位与外框声明、`body[data-codepuppy-sidebar]` 规则；`sidebar/sidebar.css:81-99` 与 `codepuppy-ui/settings.css:3-26` 的死规则。`settings-surface-ratchet.test.ts` 的两条断言改为断言「三个模式页都是 `shell-mode` 挂载、页面根的 CSS 里没有 `position: fixed`」。
- **页内分类页签**：`extension-hub.tsx:2417-2431` 只在 `sidebarCollapsed()` 为真时渲染。左栏在时，分类只在左栏出现一组；左栏收起时页内一组。搜索框与「添加」不动。自动化页头只有标题，无重复，不改。
- **顶栏标题跟随左栏**：`.tb-title` 的 `left` 改为 `calc(var(--a-rail-w) + var(--ui-sidebar-w, var(--a-sidebar-w)) + 16px)`。`--ui-sidebar-w` 是左栏的**有效**宽度（收起时为 0），只由 §4.8 在外壳根写一处，CSS 不再按 `data-sidebar` 另行覆盖。
- **表面清单**（ADR-056 决定 5）：`FrontendSurfaceMount` 增加 `{ kind: "shell-mode"; mode: "extensions" | "automations" | "settings"; slot: "main" }`；`overlay.extensions`、`overlay.automations`、`overlay.settings` 三条的 `mount` 改为它。条目 id 不改（转移表与开发者检视器按 id 引用）。
- **门禁新增两条规则**（`scripts/assert-frontend-design-system.ts`，三个区一律 `forbid`，不进棘轮登记簿）：

  | 规则 | 判据 | 已知坏例（`ratchet-gate.test.ts` 新增夹具，必须红） |
  | --- | --- | --- |
  | `page-root-position` | 选择器列表先按深度 0 的逗号切开；任一项的**主体复合选择器**（最后一个复合选择器）里含页面根标记，且声明 `position: fixed` 或 `position: absolute`。页面根标记只有三种：`[data-top-level-page]` 属性选择器、`codepuppy-page` 类、以 `-page` 结尾的类（`codepuppy-ext-page`、`codepuppy-auto-page` 等）。共享类（`a-ui`）不算，否则会误伤一切带 `.a-ui` 的规则（R1 G7） | `.codepuppy-ext-page { position: fixed }`、`:where(.codepuppy-auto-page) { position: absolute }`、`.x, .codepuppy-ext-page { position: fixed }`；不报：`.a-ui .ui-popover { position: absolute }` |
  | `page-root-portal` | 带 `data-top-level-page` 的 JSX 元素在同一份 JSX 树里有 `<Portal>` 祖先 | 今天的 `extension-hub.tsx:2410-2412` |

  `parseCssDeclarations` 给每条声明附上所在规则的选择器文本（`selector: string`，取该规则块 `{` 之前、上一个 `}` / `;` / `{` 之后的文本，去掉注释），既有规则不受影响。
- 门禁跑的是生产扫描，所以两条规则落地的同一 PR 里，计数必须已经是 0。
- **自动化页的全局 Esc（R1 G7）**：`automation-panel.tsx:175-181` 的 `keydown` 监听第一句改为 `if (e.defaultPrevented || document.querySelector('[role="dialog"], [role="alertdialog"]')) return`。页面回到文档流以后，⌘K 与 Wave 1 的结果抽屉用 Esc 关闭时不再连带退出自动化页。

### 4.3 已安装扩展：按包投影；左栏与 ⌘K 直达（`#1908` F06、`#1973`）

- **唯一投影**放在 `features/extensions/installed.ts`，从公开入口导出：
  ```ts
  type Scope = "global" | "project"
  export type InstalledEntry =
    | { kind: "package"; key: `package:${Scope}:${string}`; packageId: string; name: string; sections: readonly HubSection[]; scope: Scope }
    | { kind: "item"; key: string; name: string; type: InstallReceiptType; sections: readonly [HubSection]; scope: Scope }

  /** 包图读不出(ok:false)时返回 undefined,调用方显示「读不到已安装列表」,不退回账本里的哈希。 */
  export function installedEntries(packages: InstalledPackagesResultV1, ledger: InstallLedgerView, projectDir?: string): InstalledEntry[] | undefined
  export function packageOwners(packages: readonly InstalledPackageV1[], projectDir?: string): Map<string, { packageId: string }>   // 键 `${scope}:${kind}:${name}`
  export function packageSections(pack: InstalledPackageV1): HubSection[]   // connectors 恒在;另加组件按 sectionOfType 落到的分区
  export function packageLabel(pack: Pick<InstalledPackageV1, "displayName" | "rootComponentName">, catalogName?: string): string
  ```
  - **作用域（R1 G1）**：包图是整台机器的。投影只留 `!pack.effect || pack.effect.projectPath === projectDir`（`PackageEffectV1` 没有 `"global"` 一种，全局就是没有 `effect`），`scope` 由此得出。归属键与条目键都带作用域，同名的全局包与项目包互不顶替。
  - 包条目来自过滤后的包图；单项条目 = 账本视图（global + 当前项目）去掉 `type === "bundle"`、去掉 `packageOwners` 认领的组件。名字永远不取包键。
  - `packageLabel`：`displayName` → `catalogName` → `rootComponentName`。hub 传目录名；左栏与 ⌘K 不读目录，不传。
  - hub 的 `pageOfType`（`extension-hub.tsx:119-123`）删除，改用 `sectionOfType`；`packageOwnerOf`、`orderedPackages` 的分区判定改用 `packageOwners`、`packageSections`。归属与分区规则各只留一份。
- **左栏**按 `sections` 包含当前分区过滤；数量同口径。当前项目（`projectDir`）变化时重读；订阅 `extIpc.onHubViewChanged`（`use-extensions.ts:1017` 已在用的同一通知），安装、卸载、启停之后自动刷新。**⌘K** 的扩展来源改为同一投影（`shell/app-shell.tsx:109-115` 打开时并行读两路）。
- **进入定制中心先切模式（R1 G1）**：`ext-hub-state.ts` 不能引 `shell/mode.ts`（后者引它，成环）。`openExtHubAt`、`openPackageManagement` 的第一步改调模块内的 `enterHub()`，默认 `setOpen(true)`；`shell/mode.ts` 在模块加载时调 `bindHubEntry(() => setShellMode("extensions"))`。三个开关的互斥仍只有 `setShellMode` 一处写；⌘K、左栏、连接器提示、后台问题提示、时间线安装卡这些调用方都不用改。
- **直达**：
  - `openPackageManagement(packageId, section?: HubSection)`：`section` 缺省 `connectors`；左栏传当前分区，⌘K 传条目的 `sections[0]`。
  - `ext-hub-state.ts` 增加 `hubNavigation(): number`：`openExtHubAt`、`openPackageManagement`、`setHubSection` 每调一次加一。hub 用 `on(hubNavigation, …)` 先清空本地的 `managedPackageId`、`detail`、`managedNativeKey`（`extension-hub.tsx:233`、`:468-469`），再取一次性目标。左栏换分类不会停在上一个包的管理页。
  - 包条目：管理页标题加 `tabindex="-1"`；从目标打开时，等 `managedPackage()` 真正有值、标题挂上之后再给它焦点（包图还在读时不抢）。读屏读到包名。
  - 单项条目：照旧 `openExtHubAt(section, installedRowKey(type, name))`，由 `locateRow` 滚到可见并高亮。
- 不变量：已安装列表与 ⌘K 里不出现 32 位十六进制，也不出现别的项目的包；Chrome DevTools、fetch 选中后打开的就是它们的管理页，焦点在标题上；从设置页经 ⌘K 选扩展，外壳切到定制中心。

### 4.4 自动化左栏随增删改同步（`#1908` F04）

- `rearmAutomations()` 在每条路径的末尾（含 `:69` 全部暂停的提前返回）发一次 `broadcast({ type: "tasks-changed" })`。主进程的保存、删除、启停、全部暂停都经它，左栏既有的 `onEvent → refresh` 自然更新。
- 不新增事件类型，不改左栏。

### 4.5 回收结果用回收后的数量（`#1908` 补-回收计数）

- `settings-adapters.ts:127`：`{ code: "ok", ...after, sweptCount: before.blobsTotal - after.blobsTotal, keptByGrace: 0, warningCount: collect ? after.sweepableCount : 0 }`。只检查（`collect` 为假）时 `after` 与 `before` 相同，行为不变。
- 不改展示组件，不增加字节数显示（评论里的「未显示字节」不在本票预期内）。

### 4.6 右栏：统一宽度、预览适合宽度与缩放、时间线图片（`#1926`）

- **宽度一份**：`rail-width.ts` 改为单值：`readRailWidth(storage?): number | undefined`、`rememberRailWidth(width, storage?)`，新键 `codepuppy-session-rail-width-v2`。旧键 `…-widths-v1` 不读、不迁移。`session-workspace-shell.tsx` 的 `widths()` 换成单个 signal；地板、天花板、显示时按工作区实测收敛的规则不变（`rail-width.ts:37-48`）。
- **预览缩放**（只对原生载体：html、pdf、docx、xlsx、pptx）：
  ```ts
  // shared/file-viewer.ts 里新增(与现有 RailPreviewBounds 同处,:89)
  export type RailPreviewZoom = { kind: "fit-width" } | { kind: "percent"; value: number }   // value ∈ ZOOM_STEPS
  export const ZOOM_STEPS = [50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300] as const
  // preload: railPreview.setZoom(previewId: string, zoom: RailPreviewZoom): Promise<{ ok: boolean }>
  // IPC: "rail-preview-set-zoom",在 rail-preview-host.ts 与其他 rail-preview-* 并列注册
  ```
  - 默认 `fit-width`；缩放状态属于这次打开的预览（预览 store 的当前描述符），不持久化，不进历史。
  - **工具条挂在载体组件里（R1 G5）**：缩放条放进 Wave 2 新建的唯一原生载体组件 `features/preview/native-document.tsx`（Wave 2 设计 §4.11；`4f8b08fdb0` 上还不存在），会话右栏与首页右栏（`codepuppy-ui/home-right-panel.tsx`）经它拥有同一条，首页不另写。内容：「适合宽度」切换、「−」「+」（按 `ZOOM_STEPS` 走）、当前值（`fit-width` 显示「适合宽度」，否则百分比）；「原始大小」= 100%。用设计系统的 `IconButton` / `SegmentedControl`，不新增组件。
  - **百分比模式先停自动适配（R1 G5）**：页面缩放会缩小 CSS 视口，宿主页的自适配会把它抵消（PPTX 查看器在 `ResizeObserver` 里重算 `fitScale`，`@file-viewer/pptx` `dist/viewer.js:859-897`）；DOCX 若用 `transform: scale()` 还会留下未缩放的盒宽。宿主页没有 preload，模式由 main 经 `executeJavaScript` 调宿主页挂在 `window` 上的 `__codepuppyOfficeZoom(zoom)`（与 Wave 2 的 `__codepuppyOfficeSettled` 同一条通道）；main 先校验 `RailPreviewZoom` 形状，只把 `JSON.stringify` 后的合法值拼进去。
    - pptx：`fit-width` 沿用 `fitMode: "contain"`（`office-preview/index.ts:70-72`）；百分比调查看器自己的 `setZoom(value)`（`viewer.js:246-249` 按**当时的** `fitScale` 换算）。栏宽变化时查看器自己的 `ResizeObserver` 只排一帧（`viewer.js:863-877` 的 `requestAnimationFrame`），`fitScale` 要到那一帧的 `resize()`（`:894`）才更新；宿主若在自己的 `ResizeObserver` 回调里同步再调 `setZoom`，用的是旧 `fitScale`（例如 0.5 → 0.25 时，选中的 100% 停在 50%）。所以宿主在回调里排两帧（`requestAnimationFrame` 套一层 `requestAnimationFrame`），在查看器那一帧的 `resize()` 跑完之后再对同一个值调 `setZoom(value)`；多次连续改宽只保留最后一次。判据：栏宽从 833 拖到 384，再拖回 833，`viewer.currentZoomPercent` 始终等于所选值（±1）。不改查看器内部选项（R2 #1）。
    - docx：`fit-width` 时页面按容器宽度用 CSS `zoom` 缩到 `min(1, 可用宽 / 页宽)`（`zoom` 参与布局，不留未缩放的盒宽），随 `ResizeObserver` 重算；百分比时宿主把这层 `zoom` 置 1，由 main `webContents.setZoomFactor(value / 100)`。
    - html、xlsx：`fit-width` 时缩放因子为 1（xlsx 画布不缩放）；百分比走 `setZoomFactor`。
  - **pdf（R1 G5、R2 #2）**：`#1926` 的三项契约对 PDF 一项不降：适合宽度、手动缩放、阅读位置保持。
    - 适合宽度：`loadRailPreview` 与 Wave 2 的 `stageRailPreview` 两处装载地址都用 `#toolbar=0&view=FitH`，改宽后保持适合宽度。
    - 手动缩放先按 S1 实测 `setZoomFactor`：它能驱动文档缩放，就与 html 同路，不重新装载，滚动位置由 Chromium 原生保留。
    - 必须重新装载时：同一地址只改片段会被插件忽略，所以地址加一个递增的版本查询参数；并且必须读出并精确恢复阅读位置（重载前取当前页与页内滚动偏移，装载后按 `#page=` 与偏移复位）。
    - 内置阅读器既不随 `setZoomFactor` 缩放、又读不出或复位不了阅读位置：这是 S1 的停止条件。停下回到本设计修订，改用能报告并恢复位置的渲染方式（内置阅读器的脚本接口，或在隔离视图里用 PDFium 画布渲染），三项契约照旧。**不得去掉手动缩放按钮，不得回到第 1 页。** S1 结论写回本节。
    - **S1 结论（2026-12-06，`#1926` 实现第一步实测，Electron 42.3.3，与生产同形的 `WebContentsView` + `persist:` 分区 + `plugins: true`，6 页 PDF）**：
      - `#toolbar=0&view=FitH`：833px 打开为 fit-to-width（阅读器缩放 0.9903），拖到 384px 自动重算为 0.4467，拖回 833 回到 0.9903。只用 `#toolbar=0` 时适配类型为 none，384px 下仍停在 0.9903（即 QA 看到的右侧截断）。适合宽度成立。
      - `webContents.setZoomFactor(2 / 0.5 / 1)`：`getZoomFactor()` 随之变化，但阅读器缩放停在 0.4467、页面宽度不变 —— **不驱动文档缩放**（阅读器反过来把自己的缩放写进因子）。
      - 内置阅读器的脚本接口（扩展 frame `chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/` 内 `pdf-viewer` 的 `viewport_`）：滚到第 3 页（y 1500）后 `setZoom(1.5)` ⇒ 适配类型 none、仍在第 3 页（y 按比例变为 5037）；此时改宽 700px 缩放与位置不变；`setFittingType("fit-to-width")` ⇒ 0.8293、仍在第 3 页，再改宽 384 ⇒ 0.4467、仍在第 3 页。**能缩放、能保留阅读位置、不需要重新装载。**
      - 因此 PDF 走本节第 4 条点名的「内置阅读器的脚本接口」：main 经 `executeJavaScript` 在该扩展 frame 里调 `viewport_.setZoom(value / 100)` / `setFittingType("fit-to-width")`，只拼校验后重新序列化的 `RailPreviewZoom`；接口或位置读不到 ⇒ `{ ok: false }`，缩放条留在原值。不加版本参数、不重新装载；三项契约不变。
  - 预览 host 没有在打开的视图时，`setZoom` 返回 `{ ok: false }`，工具条恢复为当前视图的值。
- **时间线图片**（R19）：`cards.css` 给直出图片与渲染器图片同一条规则：`.a-ig-pic > img, .a-ig-pic .a-wb-image img { width: 100%; height: 100%; object-fit: contain }`。点图进预览已有（`.a-ig-pic` 的点击，Wave 2 §4.11 把「查看大图」并进预览），不改。
- 不在本票：浅色外壳下 PDF 阅读器下方的深灰底（留档）。

### 4.7 右栏页签铺满高度（`#1929`）

- `Tabs`（`design-system/primitives/tabs.tsx`）增加 `fill?: boolean`。为真时根元素 `class="ui-tabs-root fill"`，CSS：
  ```css
  .ui-tabs-root.fill { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .ui-tabs-root.fill > [role="tabpanel"] { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; }
  ```
- `SessionRightRail` 传 `fill`；`preview.css:3` 的选择器删除（由设计系统负责）。终端的 `height: 100%` 因此有了确定高度。
- 不变量：窗口从 800 放大到 1187 高，终端底边跟随右栏底边。

### 4.8 对话左栏：调宽、收起单个项目、同名消歧（`#1927`）

- **宽度（R1 G8）**：
  - 权威在 `sidebar/sidebar-state.ts`：`sidebarWidth(): number`、`setSidebarWidth(width: number): void`、`commitSidebarWidth(width: number): void`。下限 200、默认 248（令牌 `--a-sidebar-w`），不设固定上限。
  - **按窗口记**：宽度是每个渲染进程自己的 signal（窗口级状态，ADR-056 决定 4），不订阅 `storage` 事件，一个窗口拖动不影响另一个。`localStorage` 键 `codepuppy.sidebar.width` 只保存最后一次提交的值，作新开窗口与重启后的初值。不引入窗口身份键：`main/windows.ts:178` 的产品窗口集合没有跨重启稳定的身份。
  - 两种夹法：存储只夹下限，窄窗口不改写用户选的值；显示宽度按窗口收敛为 `min(存储宽, max(200, 窗口宽 − 窄轨宽 − SESSION_MIN_WIDTH))`，`SESSION_MIN_WIDTH` 复用 `rail-width.ts:17` 的 480。读不出用默认。
  - `useDragWidth`（`design-system/spatial/layout.tsx:53-78`）改为受控并导出：`useDragWidth({ width: () => number; min: number; max: () => number; onMove(width: number): void; onCommit(width: number): void; invert?: boolean })`；分隔条输出 `aria-valuemin`、`aria-valuemax={max()}`、`aria-valuenow`。`ResizableRail`（`:81-102`）改用同一形状。
  - 分隔条由 `AppShell`（设计系统）挂在左栏右缘：`role="separator"`，键盘左右键每步 16px。拖动中 `onMove` → `setSidebarWidth`（实时），松手与按键 → `commitSidebarWidth`（写存储）。
  - **有效宽度只写一处**：`AppShell` 增加 `sidebarWidth?: number`，在根元素写内联 `--ui-sidebar-w`，值为 `sidebarCollapsed() ? 0 : 显示宽`（私有变量，不是 `--a-*`，门禁允许）。`.cs` 的宽度与 §4.2 的顶栏标题都读 `var(--ui-sidebar-w, var(--a-sidebar-w))`。`ContextualSidebar` 不管宽度。
  - 四个模式共用这一个宽度（左栏是外壳的一部分）。
- **收起项目**：`sidebar-state.ts` 中没人用的「展开集合」（`EXPANDED_KEY` 与三函数，`:119-142`）换成「收起集合」：`isProjectCollapsed(worktree)`、`setProjectCollapsed(worktree, value)`，默认全部展开；旧键不读、不迁移。
  - `SidebarSection` 增加 `collapsible?: { collapsed: boolean; onToggle: () => void }`。**只有标题区**变成带 `aria-expanded` 的按钮（`design-system/spatial/sidebar.tsx:47` 的标题 `span` 换成按钮，设计系统区允许）；`actions`（项目菜单的触发按钮，`shell/chat-sidebar.tsx:137`）仍是标题按钮的兄弟，不嵌套（R1 G8）。收起时不渲染子项。
  - 打开一个会话（左栏、⌘K、活动回跳、通知）时，它所在的项目若收起就展开，并把那一行 `scrollIntoView({ block: "nearest" })`。
- **同名消歧**：把 `archivedProjects` 的规则抽成 `disambiguateProjectNames(entries: { worktree: string; name: string }[])`，重名时显示「名称 · 父目录名」，父目录也重名再退到完整路径；可见项目与已归档共用。完整路径作为标题按钮的 `Tooltip`。
- **区分项目与会话**：`.cs-sec` 的项目标题加图标与更重的字重，会话行缩进（`.cs-item.sub` 已有，会话行改用 `sub`）。只动 `components.css` 的这两处令牌化样式。

### 4.9 输入框工具条不换行（`#1928`）

- `.a-comp-bar`：`flex-wrap: nowrap`。发送按钮 `flex: none; margin-left: auto`，永远在最右。
- 收缩顺序：模型标签先截断（`min-width: 84px; text-overflow: ellipsis`，不会被压没，R1 G6）；工具条所在容器（输入框根，`container-type: inline-size`）窄于断点 S4 时，权限、计划、推理档三个芯片隐藏，出现一个「更多」芯片。
- **「更多」与芯片同一套行为（R1 G6）**：
  - 用设计系统 `DropdownMenu`：三组，每组一个 `label` 加若干选项，当前值带勾（与 `shell/rail-menu.tsx:58-66` 的写法相同）。
  - 选项调与芯片相同的处理函数：权限组走 `pickPerm`（含「全部批准（无沙盒）」的确认）；计划组带 `PlanChip` 的 `permLocksAgent` 禁用原因与自定义助手的显示名；推理组带 `EffortChip` 的 `disabledReason`。没有第二份状态，也没有绕过确认的路径。
  - 无沙盒的确认 `Dialog` 从 `PermChip` 上提到 `CodePuppyComposer`，芯片与「更多」共用一个实例；确认关闭后焦点回到**当前可见**的那个触发按钮。
  - 触发按钮的可访问名写出当前三个值，例如「更多：请求审批 · 计划关 · 推理 中」。
  - 输入框里弹出的菜单与选择器 `max-width: calc(100vw - 24px)`，窄窗口也不越界。
- 不变量：主窗口不设最小宽度（§2.3）。视口窄到 S4 断点以下（含左栏收起）时，工具条单行，发送按钮可见可点，模型标签不窄于 84px；键盘能到达每个选项；从「更多」选无沙盒档同样先确认。

### 4.10 卡片路径、时间输入、自动化行（`#1940`、`#1966`、`#1948`）

- **技能卡**（`extension-hub.css`）：`.codepuppy-ext-kit-ttl { min-width: 0 }`；名称 `b { flex: 0 1 auto }`；`.codepuppy-ext-kit-ttl > .ui-tip-anchor { flex: 0 10 auto; min-width: 0 }`；`.codepuppy-ext-st[data-native-directory] { flex: 0 1 auto; min-width: 0; max-width: 45%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap }`（R1 G10：标签自身有上限，名称至少留一半）。路径先收缩、名称后收缩；完整路径已在 `Tooltip` 里。卡片网格不再撑出横滚，两列到一列的容器查询（`:290-301`）不变。
- **时间输入**（`automation-panel.css:420-422`）：去掉 `width: 90px`，改为 `width: auto; min-width: max-content`。不变量：zh-CN 下 09:00、21:00 完整可读，选择入口在。
- **自动化行**（`automation-panel.tsx:461` 起）：改用 `DirectoryRow`：`name` = 任务名，命中按钮打开详情（`startEdit(task)`），「立即运行」与启停开关放 `action` 槽（并列，不嵌套）。`DirectoryRow`（`design-system/patterns/catalog.tsx:17`）今天没有状态位，增加可选 `meta?: JSX.Element` 放状态（R1 G9）。行是 `role="listitem"`，列表容器 `.codepuppy-auto-list`（`automation-panel.tsx:456`）加 `role="list"`。Tab 顺序为任务名 → 立即运行 → 开关。立即运行的 `e.stopPropagation()` 不再需要。同一 PR 下调棘轮里 `automation-panel.tsx` 的计数。

### 4.11 离开对话时冻结时间线（`#1970`）

- 「隐藏」的判据只有一个：滚动容器 `clientWidth === 0 && clientHeight === 0`（祖先 `display: none`）。行在 `content-visibility: auto` 下仍有布局尺寸，不会被误判。
- **引擎窗口**：`observeEngineWindow` 的回调里，`isIntersecting === false` 且 `boundingClientRect` 宽高都为 0 的条目视为「隐藏」，不卸载引擎、不改占位高。重新显示时观察器会按真实矩形再报一次。
- **高度变化入口**：`ResizeObserver` 回调与 `handleScroll` 在隐藏时直接返回：不做 settling、不重捕获锚、不贴底跟随、不改 `atBottom`。恢复显示后的第一次回调按当时的 `atBottom` 照常处理（在底部的继续贴底；不在底部的不动）。
- 不变量：生成中的回答读到中段，经定制中心、自动化、设置三个模块返回，首个可见段落与段内偏移不变；读旧历史、原地追加、贴底跟随三组对照保持。S3 是残余偏移时的有界补救。

### 4.12 命令面板排组与焦点；引导打开模型选择（`#1959`、`#1947`）

- **排组**：`rankItems` 在查询非空时按「组内最高分」降序排组，同分按 `GROUP_ORDER`；空查询仍按 `GROUP_ORDER`。异步来源（项目文件）的条目用同一 `matchScore` 参与组排序，组内顺序仍保留来源给的相关度。默认高亮仍是第一项，于是完全相同的会话标题排在最前。
- **关闭时的焦点（R1 G2）**：`props.open` 变真时记下 `opener = document.activeElement`。`onCloseAutoFocus` 一律 `preventDefault()`，然后：
  - 选中的结果会自己接管焦点（`PaletteItem` 增加可选 `claimsFocus?: true`，打开会话的结果带它）：不动，交给目标；
  - 其余（Esc、点遮罩、原地执行的动作）：`opener?.isConnected` 时 `opener.focus({ preventScroll: true })`。
- **窗口级输入框通道**：新增 `stores/composer-channel.ts`（窗口级，ADR-056 决定 4）：
  ```ts
  export type ComposerTarget = { kind: "session"; sessionID: string } | { kind: "home" }
  export type ComposerHandle = { target: ComposerTarget; focus(): void; openModelPicker(): void }
  /** 输入框挂载时登记;返回注销函数(只撤自己那一份)。 */
  export function registerComposer(handle: ComposerHandle): () => void
  /** 请求绑定目标:只有 target 相同的输入框会执行;已登记就立即执行,否则等它登记。同一时刻只保留最后一个请求。 */
  export function requestComposer(action: "focus" | "openModelPicker", target: ComposerTarget): void
  ```
  - **绑定目标（R1 G2）**：⌘K 打开会话要先 `await recordWorkspaceOpen`（`renderer/index.tsx:330-336`），这段时间里旧会话的输入框仍登记着。请求带上目标会话，只有新会话的输入框执行，旧的不会把它吃掉。
  - `CodePuppyComposer` 首页与会话页都登记（会话页的 target 取当前 `sessionID`，首页为 `home`）。会话工作区内既有的两个通道（`session-workspace-core.ts:85-116`）不变，继续服务时间线的「修改后再试」与「换模型」。
  - 挂起的请求在 `setShellMode` 离开对话模式时丢弃，避免回到对话时意外抢焦点。
- **⌘K 打开会话**：`openSearchResult`（`renderer/index.tsx:330-336`）在 `navigate` 之后 `requestComposer("focus", { kind: "session", sessionID })`。设置、文件、扩展结果不请求，按上面的规则把焦点还给 opener。
- **引导（R1 G2）**：已登录时「继续」= `finish()` 后 `requestComposer("openModelPicker", { kind: "home" })`。`ModelChip` 登记给通道的回调与按钮点击合成一个函数（今天 `codepuppy-composer.tsx:573-579` 与 `:596-602` 各写一份，登记的那份在没有工作区时什么也不做）：没有工作区走 `onNeedWorkspace`，有就打开选择器。没有工作区时点「继续」同样先引导选工作区，不会静默无响应。未登录时的「登录」与「跳过」不变。

### 4.13 账户菜单与设置同源（`#1934`）

- **一份取值（R1 G3）**：
  - 账号身份只有一个写法：`account-summary.ts` 导出 `accountIdentityKey(state: AuthState | undefined): string | undefined`，已登录时为 `${identityEpoch ?? ""}\u0000${account?.email ?? ""}`，否则 `undefined`（与输入框模型链按 `identityEpoch` 判换号同一口径，`codepuppy-composer.tsx:1264-1266`）。
  - `AccountUsagePage` 的摘要改读 `accountSummary()`，进页面时 `refreshAccountSummary()`；`services/account.ts` 的 `summary` 只剩 `readAccountSummary` 一个调用点。
  - 登出与换号（`accountIdentityKey` 变化）时 `clearAccountSummary()`。由 `account-summary.ts` 自己订阅 `subscribeAuthState`（`auth-recovery.ts:292`），与它已有的窗口焦点监听同处，不挂在某个组件上；文件头 `:7` 的过时说法一并改掉。
  - **账本与七日用量随账号（R2 #3）**：`AccountUsagePage.tsx:43-44` 的两个资源今天没有任何账号依赖，未登录时的结果与 A 账号的数据换号后会留在页上。改为以 `accountIdentityKey(auth())` 为资源的来源：键为 `undefined`（未登录、尚未读到登录态）时不取，并 `mutate(undefined)` 清掉已显示的值；键变化时先 `mutate(undefined)` 再取；取值回来时只在发出时的键仍等于当前键时采纳，否则丢弃（与 `readAccountSummary` 的代号规则同一不变量）。这两份数据不进共享现值。
  - 打开订阅或充值页（`accountIdentity.openRecharge`、「查看套餐」）之前 `markAccountSummaryStale()`，付款回来下一次回到窗口一定重取。
- **菜单**：`RailAccountMenu` 的登录态初值为 `undefined`（尚未读到）；`DropdownMenu` 增加可选 `onOpenChange?: (open: boolean) => void`，菜单打开时 `refreshAccountSummary()`。条目由纯函数 `accountMenuEntries(auth: AuthState | undefined, summary: AccountSummary | null, actions)` 给出（便于单测）：

  | 状态 | 条目 |
  | --- | --- |
  | 尚未读到 | 标签「正在读取账户…」；不出登录 / 退出 |
  | 未登录 | 标签「未登录」；「登录」 |
  | 已登录 | 标签：邮箱，缺邮箱时「已登录」；标签：计费方式（`mode === "platform"`「平台计费」，`"byok"`「自带密钥」）；摘要行见下；「账户与用量」→ `openSettingsSection("account")`；「退出登录」 |

  摘要行只在 `summary` 非空时出现，三类分开：会员（`plan.status === "active"`：「<套餐名> · 7 天 剩余 <limit − used> 额度 · <resetText>」，有 `window5h` 再加一行 5 小时；`"none"`：一个「查看套餐」条目 → `markAccountSummaryStale()` 后 `openBillingPage("subscription")`）、钱包（「余额 <yuan(balanceFen)>」）、用量（「今日 <compactTokens(todayTokens)> token」）。格式函数复用 `features/account/account-format.ts`。
- **设置「账户与用量」（R1 G3）**：
  - 未登录时整页只出一张登录引导卡（`EmptyState` + 「登录」→ `window.api.auth.start()`），不再出三张各带重试的 `not-authenticated` 错误卡。
  - `plan.status === "none"` 时页头动作加「查看套餐」（同菜单），与「充值」并列。
  - 额度表去掉重复的标题：`QuotaMeter` 只留 `label`（`AccountUsagePage.tsx:78-82` 今天 `label` 与 `footStart` 写同一句），脚注写「剩余 <N> 额度」与重置时间，与菜单同口径。
- 头像首字母：已登录无邮箱时显示「我」（现状），不再把它当未登录。
- 不变量：菜单、设置「账户与用量」、模型选择器读同一份登录态与同一份 `accountSummary`；登出或换号之后，任何一处都不再显示上一个账号的数。

### 4.14 开关的可访问名（`#1941`）

- `Switch`、`Checkbox`：`ariaLabel` 落到 `KSwitch.Input` / `KCheckbox.Input`；新增 `ariaLabelledBy?: string`，同样落到 Input。根元素不再带 `aria-label`。说明也落到 Input（R1 G10）：`DisabledReasonTip` 交出的 `describedBy`（`tooltip.tsx:64`）与 `SettingRow` 说明行的 id 合成 `aria-describedby`。
- `SettingRow` 通过上下文提供标题 id 与说明 id（`SettingRowLabelContext`；说明行加 id）。行内 `Switch` / `Checkbox` 既没有 `label`、也没有 `ariaLabel` / `ariaLabelledBy` 时，取上下文里的 id 作 `aria-labelledby`。
- 不变量：设置页每个开关的 `<input role="switch">` 有与画面一致的名字；`ToggleRow`（`sections-personal.tsx:35`）与 `SchemaForm`（`form.tsx:180`）不用改。

### 4.15 文档语言随界面（`#1953`）

- `i18n/index.ts` 增加纯函数 `htmlLangOf(locale: Locale): string`：`zh` → `zh-Hans`，`zht` → `zh-Hant`，`br` → `pt-BR`，其余原样（`en`、`ko`、`de`、`es`、`fr`、`da`、`ja`、`pl`、`ru`、`uk`、`ar`、`no`、`bs`）。
- 模块初始化定下 `state.locale` 后、以及 `setLocale` 内，写 `document.documentElement.lang`；写之前判 `typeof document !== "undefined"`，没有 DOM 的单测照常加载本模块（R1 G10）。不改 `dir`；局部外语内容仍可在自身元素上声明 `lang`。
- 首帧的初值由 §4.1 的 `index.html` 给出（`zh-Hans`）。

### 4.16 运行组件下载：主动取消与按次计时（`#1974`、`#1976`）

- `RuntimeInstallResult` 增加 `{ ok: false; code: "cancelled" }`。`installOrUpdate` 在 `delivery.result.error === "cancelled"` 时返回它（`failures` 不记）。`RuntimesPage` 收到 `cancelled` 时 `toast.info("已取消下载<组件名>")`，不报错；真正的失败仍走 `toast.error`。
- 活动 id 改为「组件 + 本次尝试」：`runtime-download:${id}:${attempt}`，`attempt` 是 `createRuntimes` 闭包里每个组件单调递增的计数。每次尝试是独立的活动条目：开始时间是这次的开始，取消的那一次以 `cancelled` 终态留在「最近完成」。
- 活动中心的 `upsert` 语义不改。

### 4.17 活动弹层：宽度与来源（`#1975`、`#1908` 补-活动来源）

- `.cp-activity` 去掉 `min-width: 320px` / `max-width: 400px`，宽度跟随设计系统弹层（300px，内容 276px），另设 `max-width: calc(100vw - 24px)`：主窗口不设最小宽度，极窄时也不越出视口（R1 G6）。行内 `.cp-activity__body` 已有 `min-width: 0`，标题截断、meta 换行，动作列 `.cp-activity__actions` 加 `flex: none`，留在弹层内。弹层贴视口的避让由 Kobalte 的定位负责（`placement="bottom-end"`），内容不再比弹层宽，按钮就不会越出窗口。不给 `Popover` 加尺寸参数。
- 来源：有 `origin.directory` 时，在 meta 里加项目名（`sidebar/route.ts` 的 `projectLabel(directory)`）。同名任务由此可分。不显示会话标题（活动条目不带标题，不为它另取一次）。
- 不变量：1440×900 与 480 宽的窗口下，弹层与全部动作按钮都在窗口内。

### 4.18 时间线基准（`#1939`）

- 就绪判据改用时间线自己的属性：`'[data-codepuppy-timeline-row="markdown"][data-engine="live"] .rich-md > *'`，不依赖 Markdown 引擎的内部标记。
- 子进程在每个阶段完成后把已有结果写进 `rawPath`（`{ run, completedPhases, …已量指标 }`）；失败时追加 `{ failedPhase, error }` 并以非零退出。父进程不在第一轮失败时抛出：三轮跑完，`summary.json` 写入成功轮的中位数与 `failures[]`（轮次、阶段、错误），有失败则最后以非零退出。
- 只改 `benchmarks/timeline/`，不改产品代码。

### 4.19 旧版更新记录交给更新器判定并留日志（`#1559`）

- **R1 G4 订正**：清理在已有包账本或清理标记时直接返回（`layout-cleanup.ts:24-25`），也拿不到当前版本；在清理里补日志既覆盖不全，又写不出版本比较。改为：
  - `layout-cleanup.ts` 不再删 `opencode.updater`（从 `:83-96` 的旧文件清单里拿掉这一项）。
  - `main/updater.ts` 的 `persistence.get()`（`:128-135`）先读当代记录（`settings.json` 的 `updater.ready`）。没有时读根目录旧文件 `join(app.getPath("userData"), "opencode.updater")` 里同一个键 `ready` 的 `version`：形状对就先用现有的 `store.set(key, { version })` 写进当代位置，紧接着 `rmSync(旧文件, { force: true })`，再返回这条记录；读不出或形状不对也删旧文件，返回 `undefined`。当代记录在、而旧文件还在（上次在两步之间中断）时，顺手删旧文件。`persistence.clear()` 只管当代位置。
  - 判定与日志全部沿用 `updater.start()` 里的恢复控制器（`updater-controller.ts:153-163`）：`isNewer` 比较，`logger.log("updater restore decision", { version, currentVersion, decision })`。三个分支都不再见到旧文件：`clear-not-newer` 由现有 `clear()` 删当代记录；`restore-ready`（新于当前版本、恢复成就绪）与 `keep-disabled` 保留当代记录。旧格式只读，不回写（R2 G4 澄清：`restore-ready` 分支旧文件同样已删）。
- 不变量：旧物理存储与当代格式各有一条同形的恢复决策日志；新旧判定只有更新器一份。

### 4.20 历史工具卡的旧名显示（`#1669` 子观察）

- `tool-card-model.ts` 增加纯函数 `legacyToolDisplayName(technical: string): string`，表是封闭的：
  - `alpha_` 前缀 → `codepuppy_`
  - `cloud_cloud_` 前缀 → `cloud_`
  - 其余原样
- 只用于无快照分支（`:380-391`）的 `name`，结果仍经 `sanitizedName`。
- 表里的两个旧前缀是识别旧名的常量，旧名扫描（`main/old-name-scan.test.ts`）会把它们判为残留。在 `scripts/old-name-exceptions.tsv` 为 `tool-card-model.ts` 登记 `migration-source` 两行（`alpha_`、`cloud_cloud_`），理由写「历史工具卡的显示别名」（R1 G9）。分类仍是 `unknown`、仍是 metadata-only，来源仍显示「来源未知」。不推断来源，不查实时目录（ADR-041 决策 4）。
- 开发者详情的 technical-id 是快照里的持久事实，不改（§10 R28）。

### 4.21 接缝图

「开口」指本设计新增或改变的可调用面；其余都是可以合法调用的既有符号。

| 依赖的能力 | 消费方 | 现有符号（file:line） / 开口 |
| --- | --- | --- |
| 根复位与外壳高度 | renderer 入口 | `renderer/styles.css`、`index.tsx:40`、`index.html:2-18`、`components.css:752`；**开口**：`styles.css` 内容（§4.1） |
| 页面挂载 | features / 遗留页面 | `extension-hub.tsx:852-858`、`:2410-2412`；`automation-panel.tsx:168-173`、`:175-181`（全局 Esc）、`:369-370`；`extensions-page.tsx`、`automations-page.tsx`；**开口**：两组件删除 `mount` 属性（§4.2） |
| 页面根门禁 | scripts | `assert-frontend-design-system.ts:157-200`、`:63-73`；**开口**：`CssDeclaration.selector`、规则 `page-root-position` / `page-root-portal`（§4.2） |
| 表面清单 | shared / dev | `frontend-surface-manifest.ts:15-19`、`:156-180`、`:228`；**开口**：`{ kind: "shell-mode" }`（§4.2） |
| 已安装投影与进入定制中心 | features/extensions、shell、extensions | `installed.ts:15-21`；`ext-installed-packages`（`ext-ipc.ts:375`）；`preload/types.ts:610-647`、`:637`；`shared/plugin-install.ts:19`；`use-extensions.ts:1017`（`onHubViewChanged`）；`ext-hub-state.ts:53-58`、`:68`、`:73-78`、`:81`；`shell/mode.ts:15-19`；`stores/native-view.ts:21-26`；`extension-hub.tsx:233`、`:468-490`；**开口**：`installedEntries(…, projectDir)`、`packageOwners(…, projectDir)`、`packageSections`、`packageLabel`、`openPackageManagement(packageId, section?)`、`hubNavigation`、`bindHubEntry`（§4.3） |
| 自动化变更通知 | main | `automation-scheduler.ts:49`、`:65-82`；`shared/automation-types.ts:90-93` |
| 回收结果 | main | `settings-adapters.ts:124-127` |
| 右栏宽度 | codepuppy-ui | `rail-width.ts:37-80`；`session-workspace-shell.tsx:398-422`、`:515-545`；**开口**：`readRailWidth` / `rememberRailWidth(width)`（§4.6） |
| 预览缩放 | features/preview → preload → main；office 宿主页 | `rail-preview-host.ts:551-556`、`:598-604`、`:689-703`；Wave 2 的 `stageRailPreview`、`features/preview/native-document.tsx`；`codepuppy-ui/home-right-panel.tsx`；`preload/index.ts:500-511`；`office-preview/index.ts:45-80`；`@file-viewer/pptx` `viewer.js:246-249`；**开口**：`RailPreviewZoom`、`railPreview.setZoom`、IPC `rail-preview-set-zoom`、宿主页 `window.__codepuppyOfficeZoom`（§4.6） |
| 页签铺满 | features/preview | `tabs.tsx:40-78`；`session-right-rail.tsx:62-66`；**开口**：`Tabs` 的 `fill`（§4.7） |
| 左栏宽度与收起 | shell、design-system | `sidebar-state.ts:97-142`；`layout.tsx:53-78`、`:81-102`；`sidebar.tsx:8-55`（`:47` 标题）；`chat-sidebar.tsx:128-150`；`app-shell.tsx`（设计系统）`:37-80`；**开口**：`sidebarWidth` / `setSidebarWidth` / `commitSidebarWidth`、`isProjectCollapsed` / `setProjectCollapsed`、`SidebarSection.collapsible`、`AppShell.sidebarWidth`、受控并导出的 `useDragWidth`、`disambiguateProjectNames`（§4.8） |
| 输入框通道 | stores → codepuppy-ui、renderer 入口、onboarding | `session-workspace-core.ts:85-116`；`codepuppy-composer.tsx:569-579`、`:596-602`、`:2268`；`renderer/index.tsx:330-336`、`:418`；**开口**：`stores/composer-channel.ts`（§4.12） |
| 命令面板排序与焦点 | features/command-palette | `search.ts:8`、`:10`（`PaletteItem`）、`:41-58`（`matchScore`）、`:74-85`（`rankItems`）；`command-palette.tsx:65-90`；**开口**：`PaletteItem.claimsFocus`（§4.12） |
| 账户菜单与设置页 | shell、features/account、services | `rail-menu.tsx:46-81`；`account-summary.ts:18`、`:32`、`:39`、`:66`、`:75`；`auth-recovery.ts:292`（`subscribeAuthState`）；`AccountUsagePage.tsx:42`、`:78-82`；`services/account.ts`；`account-format.ts`；`openBillingPage`（`preload/types.ts:1269`）；`openSettingsSection`（`shell/mode.ts`）；**开口**：`DropdownMenu.onOpenChange`、`accountMenuEntries`（§4.13） |
| 开关可访问名与说明 | design-system | `toggles.tsx:21-60`；`tooltip.tsx:64`（`describedBy`，不改）；`settings.tsx:26-60`；**开口**：`ariaLabelledBy`、`SettingRowLabelContext`（§4.14） |
| 文档语言 | i18n | `i18n/index.ts:161-164`、`:178-182`；**开口**：`htmlLangOf`（§4.15） |
| 下载取消与计次 | main / shared / features/runtimes | `runtimes-ipc.ts:148-177`；`activity-ipc.ts:50-68`；`domain-services.ts:77`；`RuntimesPage.tsx:33-37`；**开口**：`RuntimeInstallResult` 的 `cancelled`（§4.16） |
| 活动弹层 | features/activity | `ActivityPill.tsx:34-58`；`activity.css:2`、`:10`；`components.css:175`（不改）；`sidebar/route.ts`（`projectLabel`） |
| 基准 | benchmarks | `harness.tsx:66-85`；`run.ts:58-86`、`:155-168` |
| 旧更新记录 | main | `layout-cleanup.ts:24-25`、`:83-96`；`updater.ts:128-139`；`updater-controller.ts:153-163` |
| 历史工具名 | codepuppy-ui、scripts | `tool-card-model.ts:205-208`、`:380-391`；`scripts/old-name-exceptions.tsv`（`migration-source`）；`main/old-name-scan.test.ts`；**开口**：`legacyToolDisplayName`（§4.20） |
| 自动化行与目录行 | design-system、automations | `catalog.tsx:17-38`；`automation-panel.tsx:456`、`:461`；**开口**：`DirectoryRow.meta`（§4.10） |

## 5. 数据与失败

- **本地存储键**：右栏宽度新键 `codepuppy-session-rail-width-v2`（单值）、左栏宽度 `codepuppy.sidebar.width`（只存最后一次提交的值，各窗口运行时各自一份）、项目收起集合（新键）。读不出、不合法一律回默认，不抛到界面。旧的分面板宽度键与「展开集合」键不读、不迁移、不删除（原则 6）。
- **已安装投影**：包图读不出（`ok: false`）时左栏显示「读不到已安装列表」、⌘K 不列扩展，不退回账本记录（否则哈希回来）。账本读失败沿用现状。
- **预览缩放**：`setZoom` 对已关闭或不存在的预览返回 `{ ok: false }`；宿主页还没挂上 `__codepuppyOfficeZoom`（仍在渲染）时也返回 `{ ok: false }`，工具条留在原值。PDF 走重新装载时，装载失败沿用现有失败呈现（Wave 2 §4.11 的加载态推送）；某次取不到阅读位置时，这一次缩放不执行、`setZoom` 返回 `{ ok: false }`，工具条留在原值（不跳回第 1 页）。缩放不持久化。
- **自动化广播**：`broadcast` 只给存活窗口发；`rearmAutomations` 抛错的路径沿用现状，不额外重试。
- **输入框通道**：没有目标相同的输入框登记时请求挂起；离开对话模式即丢弃。不设超时。
- **账户现值**：登出、换号时清空；清空之后仍在途的取值不写回（`account-summary.ts` 既有的代号）。账户页的账本与七日用量按同一个 `accountIdentityKey` 清空、重取，旧键的回复丢弃。
- **下载计次**：`attempt` 只在进程内递增，不持久化；重启后从 1 开始，与上一进程的条目 id 不同（上一进程的条目已随进程消失）。
- **旧更新记录**：旧文件读不出或形状不对就当没有，同样删除；删除失败不影响启动（`force: true`），下次读取再删。清理本身的「失败继续」语义（`layout-cleanup.ts:26-32` 的 `attempt`）不变。
- **基准**：子进程被杀（无结果文件）时，父进程把该轮记为 `failedPhase: "unknown"`。

## 6. 架构落点

| 改动 | 层 / 模块 | 复用的权威 | 说明 |
| --- | --- | --- | --- |
| 根复位 | renderer 入口 `styles.css` | 令牌源 `design-system/tokens.css` | 不声明 `--a-*`、不写颜色 |
| 页面回到文档流、门禁两条规则 | 遗留 `extensions/`、`automations/`；`features/*/` 页面；`scripts/` | ADR-056 决定 4（隐藏槽保活）；ADR-057 决定 4（门禁） | 不新增目录；遗留文件只减违规 |
| 表面清单 `shell-mode` | `shared/` | ADR-056 决定 5 | 演进现有清单，不另立 |
| 已安装投影 | `features/extensions`（公开入口导出） | 包图投影 `ext-installed-packages` | shell 与遗留 hub 都经公开入口取；归属、分区规则各一份 |
| 自动化广播、回收计数、旧更新记录、下载计次 | `main/` | 既有事件 `tasks-changed`；活动中心；更新器的恢复控制器 | 无新 IPC；新旧判定只在更新器 |
| 预览缩放 | `features/preview` → `preload` → `main/rail-preview-host.ts`；`office-preview/` | 原生视图协调器（ADR-058 决定 3） | 新 IPC 一条，挂在现有 rail-preview 组里 |
| `Tabs.fill`、`AppShell` 左栏分隔条与受控 `useDragWidth`、`SidebarSection` 收起、`DirectoryRow.meta`、`DropdownMenu.onOpenChange`、开关名字与说明 | `design-system/` | ADR-057 Tier 1 / Tier 2 | 只给原语加可选属性，不新增组件 |
| 输入框通道 | `stores/composer-channel.ts` | 会话工作区内的两个通道（不动） | 窗口级状态（ADR-056 决定 4）；stores 不引 features / shell |
| 左栏宽度与收起 | 遗留 `sidebar/sidebar-state.ts` | 已有的左栏收起权威 | 不另立第二份 |
| 账户菜单与设置页 | `shell/rail-menu.tsx`、`features/account/AccountUsagePage.tsx`、`account-summary.ts` | `readAccountSummary` 唯一取值点；`subscribeAuthState` | 不新取数；登出清空 |
| 文档语言 | `i18n/index.ts` | `setLocale` 唯一入口 | — |
| 历史工具名 | `codepuppy-ui/session-timeline/cards/` | ADR-041 快照规则 | 只影响无快照分支 |

**依赖方向检查**：
- `features/activity` 引 `sidebar/route.ts`、`features/extensions` 引 `extensions/ext-hub-state.ts`：都是 features 消费过渡目录（门禁 `importViolation` 只禁 features → shell，`scripts/assert-frontend-design-system.ts:333-357`）。
- 遗留 `extensions/extension-hub.tsx` 经 `features/extensions` 的公开入口取 `packageOwners` 等，不深引内部文件。
- `stores/composer-channel.ts` 不引任何上层；`codepuppy-ui` 的输入框与引导、`renderer/index.tsx` 消费它。
- `ext-hub-state.ts` 不引 `shell/mode.ts`：进入定制中心的模式切换经 `bindHubEntry` 由 `shell/mode.ts` 注入，没有引用环。
- `account-summary.ts` 引 `auth-recovery.ts`（同在 renderer 根，`auth-recovery.ts` 不引它）。
- 门禁两条新规则对三个区一律 `forbid`，不留棘轮余量。

**`constraints.md` 已知偏离**：不新增偏离。K2（单一权威）在三处变好：已安装的分区规则合为一份（删 `pageOfType`）、包归属表合为一份、项目名消歧合为一份。

**棘轮计数**：本批删掉的违规（页内页签的 `<button>` 与 `role="tab(list)"`、自动化行的 `div[onClick]` 等）在同一 PR 下调 `frontend-design-ratchet.tsv`；只减不增。Wave 1 / 2 也会改这几个文件的计数，以它们合入后的登记为基底。

**被否决的方案**（各一条理由）：
- 保留 Portal，只把复位选择器的 `>` 改成后代选择器：页面仍在 Portal 包装里、仍可被 fixed 规则拉出，门禁也无从判定；Portal 在这里没有任何用途。
- 用一份 fixed 定位计算出外壳内容区：复制外壳的几何（窄轨、左栏、边距），左栏改宽或收起即错位，正是今天的缺陷。
- 只靠运行时测试防复发：happy-dom 不做布局，几何断言要真浏览器；静态规则在每次门禁都能拦，且有已知坏例。
- 左栏显示账本记录、把包键映射成名字：账本没有显示名，只能再查一次包图，等于两份投影。
- 右栏宽度按面板保留、切页时动画过渡：跳变仍在，只是变慢了。
- 撤掉 PDF 的 `toolbar=0`、用阅读器自带工具栏缩放：会同时露出阅读器的下载与打印，ADR-032 勘误把这一项留作未决的呈现题。
- 输入框工具条允许换行但把发送钉在右下：两行高度挤占时间线，且推理档仍会掉行。
- 时间线在离开对话时直接卸载、回来重建：丢草稿与终端之外的全部视图状态，违反 ADR-056 决定 4。
- 账户菜单另调一次 `account.summary()`：渲染层的取值只经 `readAccountSummary`（`account-summary.ts` 文件头的约定）。
- 活动中心的 `upsert` 在终态后重置 `startedAt`：中心不知道「重试」与「迟到的更新」的区别；尝试身份由来源给出最准。
- 历史卡开发者详情也改写 technical-id：那是不可覆盖的持久证据，排障面不能显示一个从未发生过的名字。

**安全面**：本设计不涉及凭据、出网与执行边界。账户菜单只显示既有共享现值，登出即清空。预览缩放只作用于已打开的隔离视图，IPC 参数按 `previewId` 查表并校验 `RailPreviewZoom` 形状，非法值返回 `{ ok: false }`；传给 Office 宿主页的只有校验后再 `JSON.stringify` 的值，不拼任何来自页面或文件的字符串。

## 8. 拆分决定

- **alpha-code**：本设计全部在本仓实现。为并行开发拆两批，**文件集合不相交**，可以同时开工、各自合入。批内的提交顺序由实现会话的执行计划决定。

| 产出方（批） | 产出与小节 | 独占的文件 | 开工依赖 | 集成 / 验收依赖 |
| --- | --- | --- | --- | --- |
| **W3-A** 外壳流、复位、几何、阅读位置、命令面板 | §4.1、§4.2、§4.3、§4.6、§4.7、§4.8、§4.9、§4.10、§4.11、§4.12 | `renderer/{index.html, index.tsx, styles.css}`；`design-system/components.css`、`design-system/spatial/{app-shell.tsx, sidebar.tsx, layout.tsx}`、`design-system/primitives/tabs.tsx`、`design-system/patterns/catalog.tsx`；`shell/{app-shell.tsx, chat-sidebar.tsx, palette-sources.ts, mode.ts}`；`sidebar/{sidebar-state.ts, project-display.ts, sidebar.css}`；`stores/composer-channel.ts`（新）；`features/extensions/*`；`features/automations/{automations-page.tsx, automations-page.css}`；`features/command-palette/{search.ts, command-palette.tsx}`；`features/preview/{preview-pane.tsx, preview-store.ts, preview.css, session-right-rail.tsx, native-document.tsx}`；`extensions/{extension-hub.tsx, extension-hub.css, ext-hub-state.ts}`；`automations/{automation-panel.tsx, automation-panel.css, automation-refusal-test-runtime.tsx}`；`codepuppy-ui/{settings.css, settings-surface-ratchet.test.ts, codepuppy-composer.tsx, codepuppy-composer.css, CodePuppyOnboarding.tsx, home-right-panel.tsx}`；`codepuppy-ui/session-workspace/{rail-width.ts, session-workspace-shell.tsx}`；`codepuppy-ui/session-rail/terminal/terminal-rail.css`；`codepuppy-ui/session-timeline/session-timeline-view.tsx`、`…/cards/cards.css`；`i18n/{zh.ts, en.ts}`；`shared/frontend-surface-manifest.ts`、`shared/` 的 rail-preview 线形状；`dev/surface-map-*`；`preload/{index.ts, types.ts}`；`main/rail-preview-host.ts`；`src/office-preview/*`；`scripts/assert-frontend-design-system.ts`、`scripts/frontend-design-ratchet.tsv` 及门禁测试 | Wave 1、Wave 2（W2-A、W2-B）合入 alpha：它们改过 `extension-hub.tsx`、`automation-panel.tsx`、`shell/app-shell.tsx`、`session-workspace-shell.tsx`、`session-right-rail.tsx`、`preview-pane.tsx`、`rail-preview-host.ts`、`office-preview/index.ts`、`codepuppy-composer.tsx`，并新建 `native-document.tsx` | `#1908` 整体复验需 W3-B 同时合入 |
| **W3-B** 无障碍、账户、活动、收尾 | §4.4、§4.5、§4.13、§4.14、§4.15、§4.16、§4.17、§4.18、§4.19、§4.20 | `design-system/primitives/{toggles.tsx, menu.tsx}`、`design-system/patterns/settings.tsx`；`shell/rail-menu.tsx`；`renderer/account-summary.ts`；`services/account.ts`；`features/account/AccountUsagePage.tsx`；`i18n/index.ts`；`features/activity/{ActivityPill.tsx, activity.css, format.ts}`；`features/runtimes/RuntimesPage.tsx`；`shared/domain-services.ts`；`main/{runtimes-ipc.ts, automation-scheduler.ts, settings-adapters.ts, layout-cleanup.ts, updater.ts}`；`codepuppy-ui/session-timeline/cards/tool-card-model.ts`；`scripts/old-name-exceptions.tsv`；`packages/ui-mac/benchmarks/timeline/{harness.tsx, run.ts}` | 同上（Wave 2 改过 `runtimes-ipc.ts`、`tool-card-model.ts`） | 同上 |

- **不重叠的约束**：
  - W3-B 不新增 i18n 字典键。账户菜单、活动、下载提示沿用所在文件今天的直写中文；需要字典键的只有 W3-A 的输入框「更多」。
  - W3-B 不碰 `components.css` 与 `overlay.tsx`：活动弹层的修正只在 `features/activity/activity.css`（§4.17）。
  - W3-B 不碰棘轮登记簿：它改的都是 strict 区、design-system 区与 main，没有遗留 JSX 计数变化。
- **同仓的批次关系**：W3-B 的 §4.17 引 `sidebar/route.ts`，W3-A 不改这个文件；W3-A 的 §4.12 新建 `stores/composer-channel.ts`，W3-B 不引它。W3-B 的 `rail-menu.tsx` 只引 `shell/mode.ts` 的 `openSettingsSection`，`mode.ts` 的改动（`bindHubEntry` 注入）只在 W3-A。`index.html` 的 `lang` 初值（§4.1）属 W3-A，运行时的写入（§4.15）属 W3-B。两批之间没有开工依赖。
- **R1 后的不相交复核**：W3-A 新增 `index.tsx`、`mode.ts`、`catalog.tsx`、`native-document.tsx`、`home-right-panel.tsx`；W3-B 新增 `account-summary.ts`、`services/account.ts`、`AccountUsagePage.tsx`、`updater.ts`、`old-name-exceptions.tsv`。两张清单逐项比对无交集；`layout-cleanup.ts` 仍只在 W3-B。

## 9. 回滚

不适用。没有数据迁移、没有不可逆的数据变更。新增的本地存储键都可删，删后回默认；旧键原样留在磁盘上不再读。`RuntimeInstallResult` 只多一个分支，`FrontendSurfaceMount` 只多一种挂载，均为加法。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| **R0** 输入：已批规格 v1、ADR-056 / 057 / 058、原则 1 与 6（零新增限制、零 v1 复活、不做向后兼容）。本设计不新增任何用户要多走的步骤、确认或等待 | 派发书「Hard Constraints」；CLAUDE.md 原则 1、6 |
| **R1（订正审计）** `#1908` 的覆盖不是「用了 fixed」这么简单：主区宿主已经写了 `position: static` 的复位，但 Solid `Portal` 先包一层 `div`，`>` 选择器一次也没命中，fixed 规则始终生效 | `extension-hub.tsx:2410-2412`；`extensions-page.css`；`solid-js` `web.js:717-739` |
| **R2** 页面根直接渲染、删 Portal；门禁新增 `page-root-position`、`page-root-portal`，三区 `forbid`，各带一个已知坏例 | ADR-057 决定 4；原则 7（判据要能失败） |
| **R3** 删死规则并改写钉着它的测试；表面清单加 `shell-mode` 挂载，id 不改 | `sidebar.css:83-99`；`settings.css:3-26`；`settings-surface-ratchet.test.ts:15-20`、`:58-68`；ADR-056 决定 5 |
| **R4** 页内分类页签只在左栏收起时出现 | #1908 评论「避免重复模块分类」；AC-02 |
| **R5** 已安装按包投影，名字永不取包键；归属、分区、标签规则各一份，hub 同用 | `queries.ts:33-63`；`extension-hub.tsx:119-123`、`:286-294`；K2 |
| **R6** F04：`rearmAutomations` 每条路径都发 `tasks-changed` | `automation-scheduler.ts:65-82`、`:207` |
| **R7** 回收结果摊 `after` | `settings-adapters.ts:127` |
| **R8** 右栏宽度一份；旧分面板键不迁移 | #1926 预期「共享用户最后拖到的宽度」；原则 6 |
| **R9** 预览缩放只对原生载体；默认适合宽度；PDF 的实现方式由 S1 实测决定 | #1926 预期；ADR-058 决定 2 |
| **R10（补充）** R19 的根因是生图卡直出图片没有尺寸约束，不是缩略图的 `object-fit: cover` | `cloud-image-card.tsx:440`；`cards.css:1271-1293` |
| **R11** 页签铺满由设计系统 `Tabs.fill` 负责，不在调用方写穿透 Kobalte 结构的选择器 | `tabs.tsx:40-78`；`preview.css:3` |
| **R12** 左栏宽度用私有变量 `--ui-sidebar-w`，因为门禁禁止内联 `--a-*`；不设固定上限，显示时按窗口给主区留 `SESSION_MIN_WIDTH`（复用既有权威，不另定数）；下限 200 是本设计的取值，送审；收起集合替换没人用的展开集合 | `assert-frontend-design-system.ts:269`、`:278`；`rail-width.ts:14-17`；`sidebar-state.ts:119-142`（`setSidebarAutoCollapsed` 也无调用方） |
| **R13** 输入框工具条不换行，低频三项收进「更多」，同一组 setter | #1928 预期原文 |
| **R14** `#1940`、`#1966` 只改 CSS；`#1948` 换 `DirectoryRow` | `extension-hub.css:443-491`；`automation-panel.css:420-422`；`catalog.tsx:17-38` |
| **R15（订正派发书）** `#1970` 的根因是对话槽隐藏时引擎窗口把视口里的行全部卸载且没有占位高，不是「隐藏时 `clientHeight === 0` 覆盖 `scrollTop`」：今天没有任何代码在隐藏时写 `scrollTop`（隐藏时 `scrollToEnd` 对没有布局盒的元素不起作用）。修法同派发书的方向：隐藏态冻结读写 | `session-timeline-view.tsx:42-61`、`:273-281`、`:708-737` |
| **R16** 账户菜单与设置页读同一份现值；尚未读到有独立表示；未订阅给「查看套餐」；登出、换号清空 | #1934 预期原文；`account-summary.ts`；R1 G3 |
| **R17** 命令面板按组内最高分排组；打开会话后经窗口级通道把焦点交给输入框 | #1959 预期；AC-13「关闭搜索后可继续原工作」 |
| **R18** 包目标进管理页并聚焦标题；单项目标沿用定位高亮 | `ext-hub-state.ts:53`；`extension-hub.tsx:305-314`、`:479-490` |
| **R19** 开关的名字落在 Input 上；设置行兜底引用标题 | Kobalte `PYSNB6I6.jsx:166-167`；`settings.tsx:26-60` |
| **R20** `<html lang>` 用 BCP 47 映射，不改 `dir` | #1953 预期 |
| **R21（订正派发书）** 派发书把 `#1974` 写成「`{ id, attempt }` 身份」、`#1976` 写成「独立的 `cancelled` 终态」，与两张票的正文正好相反：`#1974` 是主动取消被报成失败，`#1976` 是重下沿用上一轮用时。本设计按票的正文承接，两项修法都在 §4.16 | 两张票正文；`runtimes-ipc.ts:148-177`；`activity-ipc.ts:50-68` |
| **R22** 活动弹层内容去掉自定的最小宽度，跟随设计系统弹层的 300px，不给原语加尺寸参数；来源显示项目名 | `components.css:175`；`activity.css:2`；#1908 补-活动来源；原则 6（最简正确） |
| **R23** 引导「继续」打开模型选择；`#1947` 因为要登记输入框通道而进 W3-A | #1947 预期；§8 文件不相交 |
| **R24** `#1948` 因为与页面流改同一个 `automation-panel.tsx` 而进 W3-A；派发书示例把它列在 B，示例让位于「零重叠」这条硬约束 | §8 |
| **R25** 基准就绪判据用时间线自己的属性；部分结果保留 | #1939 预期「保留已经量到的结果；测试退出失败可独立定位」 |
| **R26（R1 改写、R2 澄清）** 旧更新记录不在清理时删，交给更新器：读出后移进当代位置并删除旧文件，再由恢复控制器按 `isNewer` 判、写同形决策日志；三个分支（清掉、恢复成就绪、更新停用时保留）都不留旧文件；旧格式只读不写 | #1559 评论；`layout-cleanup.ts:24-25`；`updater-controller.ts:153-163`；R1 G4 |
| **R27** 历史工具名只做显示别名，表封闭两条 | W07.3（`historical-tool-names-three.csv`）；ADR-041 决策 4 |
| **R28** 开发者详情的 technical-id 不改写；W07.3 里「开发者详情可见旧前缀」这一半不在本设计闭合 | ADR-041 决策 4（快照不可覆盖）；该面是排障面 |
| **R29（订正派发书）** `dialog-core.ts` 的 `MODAL_EXEMPT_ATTR` 在 `4f8b08fdb0` 上不存在，由 Wave 1 §4.2 引入；本设计不改 `dialog-core.ts`。页面去掉 Portal 后仍在 `#root` 内，与 Wave 1 在 `body` 下的非模态宿主互不影响 | `grep MODAL_EXEMPT_ATTR` 为空；DESIGN-v033-plugins-preview-office R4 |

**审查**：R1 由编排器并行派两个非作者模型族做对抗审查，合并为 G1–G10 一次吸收（「R1 吸收表」）。R2 由同两族做确认审查：R1 全部关闭，Codex 另提 3 处细化，连同 Gemini 的一行澄清一次吸收（「R2 吸收表」），随后冻结为 `approved`。

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 @ `9632bb55c6`，全文 | Codex `gpt-6-astra` / xhigh：8 Major、4 Minor；Google Antigravity `gemini-4-carbon` / high：4 Blocker、5 Major、3 Minor。编排器合并去重为 G1–G10 | 全部采纳；G1、G5、G6、G8、G10 五组按事实订正后采纳（见吸收表「订正」列） | §2.2–§2.6 订正与补行；§4.1–§4.3、§4.6、§4.8–§4.10、§4.12–§4.15、§4.17、§4.19–§4.21、§5、§6、§8、R16、R26；文档检查（索引、NUL、相对链接）通过 | 无；S1（PDF 缩放机制）仍在实现第一步实测，结论写回 §4.6 |
| R2 @ `2029312e48`，R1 改动面 | Google Antigravity `gemini-4-carbon`：`RECOMMEND: MERGE`，R1 的 Blocker、Major、Minor 全部关闭，另提 G4 一行澄清；Codex `gpt-6-astra`：R1 全部关闭，新写入的 R1 文本里 3 处 Major 细化 | 4 项全部采纳 | §4.6 PPTX 缩放时序与 PDF 三项契约、§2.7 S1、§4.13 账本与用量随账号、§4.19 旧文件在三个分支都删、§5、R26、R1 吸收表 G5 行；冻结 `approved`，重生 `docs/README.md`；文档检查（索引、NUL、相对链接）通过 | 无 |

**R1 吸收表**

| 组 | 发现（合并后） | 处置与落点 | 订正 |
| --- | --- | --- | --- |
| G1 已安装与进入定制中心 | 投影不分项目，会列出别的项目的包；归属键不带作用域；包条目固定进 `connectors`；从设置页打开扩展时模式不切；hub 本地管理态不随外部导航清空；左栏不随项目与安装变化刷新；标题聚焦早于管理页挂载 | §2.2 补两行；§4.3 重写：`projectDir` 过滤、`${scope}:${kind}:${name}` 键、`package:${scope}:${id}`、`openPackageManagement(packageId, section?)`、`hubNavigation` 清空本地态、左栏订阅 `projectDir` 与 `onHubViewChanged`、等 `managedPackage()` 后聚焦；模式切换经 `bindHubEntry` 由 `setShellMode` 写 | 审查建议的过滤条件 `effect.kind === "global"` 与类型不符：`PackageEffectV1` 只有 `project` 一种，全局是「没有 `effect`」。按 `!effect \|\| effect.projectPath === projectDir` 落地。`ext-hub-state.ts` 直接调 `setShellMode` 会与 `shell/mode.ts` 成环，改为注入 |
| G2 命令面板焦点与引导 | 受控对话框没有触发器，关闭后焦点落到 `BODY`；异步打开会话时旧输入框会先吃掉焦点请求；引导「继续」在没有工作区时静默无响应 | §2.4 订正；§4.12：记 opener 并在 `onCloseAutoFocus` 还焦点，`claimsFocus` 的结果除外；通道请求绑定目标会话；`ModelChip` 登记回调与点击合成一个函数（含 `onNeedWorkspace`）；`renderer/index.tsx` 进 §4.21 与 W3-A | — |
| G3 账户同源 | 设置页绕过共享现值；登出不清空；付款回来不重取；未登录出三张错误卡；无会员没有「查看套餐」；额度表标题重复 | §2.4 订正；§4.13：设置页读 `accountSummary()`，`account-summary.ts` 订阅 `subscribeAuthState` 清空，打开付款页前 `markAccountSummaryStale()`，一张登录引导卡，「查看套餐」，脚注「剩余 N 额度」；三个文件进 §4.21 与 W3-B | — |
| G4 旧更新记录 | 清理在已初始化的目录里不跑、也拿不到当前版本，在清理里补日志覆盖不全且无法比较版本 | §2.6 订正；§4.19 重写：清理不再删旧文件，更新器 `persistence.get/clear` 兼读兼删旧文件，判定与日志沿用恢复控制器；`updater.ts` 进 W3-B；R26 改写 | — |
| G5 预览缩放 | 页面缩放会被宿主页的自适配抵消（PPTX `fitScale`、DOCX `transform`）；PDF 只改了一处装载；重新装载会回到第 1 页；工具条位置没定，首页右栏会漏 | §4.6：百分比先停自动适配（PPTX `setZoom`、DOCX CSS `zoom` 置 1 + `setZoomFactor`），宿主页经 `__codepuppyOfficeZoom` 收模式；PDF 两处装载都 `#view=FitH`，重载须带版本参数并真实恢复阅读位置（R2 #2 收紧：不得去掉手动缩放，做不到即 S1 停止条件）；工具条挂在 `native-document.tsx`；两个文件进 W3-A | `native-document.tsx` 在 `4f8b08fdb0` 上不存在，是 Wave 2 新建的文件；本批开工依赖 Wave 2 合入（§8 已写） |
| G6 输入框「更多」 | 「更多」绕过无沙盒确认，也丢了禁用原因与自定义助手名；模型标签可被压成 0；弹层在窄窗口越界 | §4.9 重写：确认 `Dialog` 上提到 `CodePuppyComposer` 共用，选项走 `pickPerm` 并带禁用原因；模型标签 `min-width: 84px`；输入框与活动弹层 `max-width: calc(100vw - 24px)` | 原稿的「窗口最小 420×520」引的是恢复窗口；主窗口不设最小宽度。§2.3、§4.9、§4.17 已改 |
| G7 门禁精度与 Esc | `page-root-position` 把带 `.a-ui` 的规则也当页面根；选择器列表没切开；自动化页的全局 Esc 会被 ⌘K 与抽屉的 Esc 连带触发 | §4.2：页面根标记限三种，按深度 0 逗号切开，补一个不报的例子；Esc 监听先判 `defaultPrevented` 与在场对话框 | — |
| G8 左栏几何 | 非受控拖拽与 `aria-valuemax` 缺失；有效宽度在内联变量与 CSS 覆盖两处写；整行标题做按钮会把菜单按钮嵌进去；宽度应按窗口 | §4.2、§4.8：受控 `useDragWidth`，`onMove` 实时、`onCommit` 落盘；有效宽度只在 `AppShell` 写一处；只有标题区是按钮，菜单为兄弟；宽度每个窗口一份 signal，存储只作初值 | 产品窗口没有跨重启稳定的身份（`windows.ts:178`），所以不造窗口键，按「运行时各窗口一份、存储存最后一次提交」落地 |
| G9 自动化行与旧名扫描 | `DirectoryRow` 没有 `meta`；行是 `listitem` 而列表不是 `list`；旧前缀常量会被旧名扫描判红 | §4.10：`DirectoryRow.meta`、`.codepuppy-auto-list` 加 `role="list"`，`catalog.tsx` 进 W3-A；§4.20：`old-name-exceptions.tsv` 登记两行 `migration-source`，进 W3-B | — |
| G10 无障碍收尾 | 开关的说明与禁用原因没落到 Input；`<html lang>` 首帧是 `en`；无 DOM 的单测加载 i18n 会抛；卡片路径标签没有上限 | §4.14：`aria-describedby` 合成两类 id；§4.1 `index.html` 初值、§4.15 加 `document` 判断；§4.10 路径标签 `max-width: 45%` | 首帧取 `zh-Hans` 而不是建议的 `zh-CN`：与运行时 `htmlLangOf("zh")` 同值，首帧到运行时不翻转；意图（首帧即中文）不变 |

**R2 吸收表**

| 项 | 发现 | 处置与落点 |
| --- | --- | --- |
| Codex R2 #1 PPTX 缩放时序 | 查看器的 `ResizeObserver` 把 `fitScale` 的更新排到下一帧（`viewer.js:863-877`、`:894`），宿主在回调里同步调 `setZoom` 用的是旧值，100% 会停在 50% | §4.6：宿主排两帧，等查看器那一帧 `resize()` 跑完再对同一值调 `setZoom`；判据按 `currentZoomPercent` 写明 |
| Codex R2 #2 PDF 手动缩放 | R1 文本允许「做不到就只给适合宽度、不出百分比按钮」，违反 `#1926` | §4.6、§2.7 S1、§5：三项契约（适合宽度、手动缩放、阅读位置）一项不降；先 `setZoomFactor`，重载须精确恢复位置，都不行即 S1 停止条件、回到设计换能保持位置的渲染方式；单次取不到位置时这一次缩放不执行，不跳回第 1 页 |
| Codex R2 #3 账户页账本与七日用量 | `AccountUsagePage.tsx:43-44` 的两个资源与账号身份无关，换号后会显示上一个账号的账本与用量 | §4.13：`accountIdentityKey` 一个写法；两个资源以它为来源，未登录不取并清空，键变化先清后取，旧键的回复丢弃；§5 同步 |
| Gemini R2 G4 澄清 | 旧文件只在 `clear-not-newer` 分支被删，`restore-ready` 分支会留下它 | §4.19：读出旧记录即写进当代位置并删旧文件，三个分支都不留旧文件，判定与日志仍只在恢复控制器；R26 同步 |

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| 浅色外壳下窄栏 PDF 下方的深灰底 | 内置阅读器自己的底色，嵌入方改不了样式（#1926 额外复验） | 不在 #1926 的通过条件里；改它要换阅读器或撤 `toolbar=0`，后者是 ADR-032 勘误的未决题 | 预览呈现题有了结论时 |
| 存储页显示可回收的字节数 | 评论提到「未显示已用及可释放字节」 | 不在「回收后数量未刷新」的预期里 | 有人把它立为需求时 |
| 账户菜单里显示会话标题、活动行显示会话标题 | 活动条目不带标题，要另取一次 | 项目名已足以区分同名任务 | QA 发现同项目内同名任务仍分不清时 |
| 开发者详情的 technical-id 显示别名 | W07.3 的另一半 | 违反快照不可覆盖（R28） | owner 明确要求排障面也换名时 |
| 时间线行的引擎窗口改用滚动容器作根 | 今天用视口作根，隐藏时靠零矩形判别 | §4.11 已足够；换根要重测窗口化的全部性能基线 | S3 的残余偏移出现时 |
