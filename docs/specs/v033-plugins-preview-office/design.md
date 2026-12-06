---
id: DESIGN-v033-plugins-preview-office
title: 0.3.3 审批 / 插件 / 自动化与产物 / 预览 / 办公保真（Wave 1 + Wave 2）技术设计
summary: 冻结 Wave 1 与 Wave 2 的跨层契约：窗口级待答请求投影（父会话汇总子会话提问与审批、未知表单走通用表单），出网批准按「谁在看」投影且拒绝分态；插件包安装前后同一份能力视图、云表单按输入契约生成、安装渠道与上游来源正交；视频可信准备关联三态、绝不静默发空；自动化运行记录区分本机会话与云作业；失败码保留主机名与平台登记码；交付集合合并本机写成与运行产物和云清单；首页与会话共用唯一预览、正文相对链接与生图卡进预览；PPTX 双引擎（原生补图表与字符引用、LibreOffice 就绪时转 PDF 并按内容哈希缓存）；Excel 重建透视时按值身份重映射切片器；审查行内评论进会话级状态并随发送序列化。
kind: tech-design
status: approved
spec: SPEC-desktop-ux-standardization
spec_version: 1
review:
  rounds: 2
  reviewed_sha: 015131e043
  verdict: "approved — R1 fix-then-freeze (10 groups absorbed); R2 dual-model confirmation (Codex gpt-6-astra + Gemini gemini-4-carbon) closed all R1 findings and raised 3 contract defects (§4.2 focus exemption, §4.9 artifact opener host and server identity), all absorbed (§10 R2 absorption table)"
owners: [owner]
last_reviewed: 2026-12-06
---

# DESIGN-v033-plugins-preview-office｜审批、插件、自动化与产物、预览、办公保真 技术设计

本文只记决定：跨 `packages/core`、`packages/ext`、`packages/ui-mac`（main、renderer、`resources/`）的契约、落点、失败语义及送审前裁决。改哪些文件、先后顺序和具体用例由实现会话按 `delivery-spec` §1 选定的执行计划决定。§3、§7 已退役，编号不复用。下文 `file:line` 均在本 worktree 上读过：初稿读于 `9416ca7f66`，R1 吸收时对 `287fbe9a6e` 逐条复核（本 worktree 只改文档，两者的代码相同）。路径省略 `packages/ui-mac/src/` 前缀时写作 `main/…`、`renderer/…`、`shared/…`。

## 1. 基线

- **性质**：0.3.2 正式包真机 QA 后的结构性修复，Wave 1 + Wave 2，由总跟踪 `impharaon/alpha-work#303` 授权。产品可见行为的权威是下列已批规格，加上 owner 2026-12-06 的两项裁决（PPTX 双引擎、审查行内评论，§10 R0）。不另立规格。规格链接均钉在 `9416ca7f66ba`：
  - [SPEC-desktop-ux-standardization v1](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/desktop-ux-standardization/spec.md)：AC-01（加载、空、失败、内容可区分）、AC-03、AC-05、AC-06、AC-07、AC-10、AC-13、AC-14。frontmatter 的 `spec` 指向它。
  - [SPEC-tool-network-egress v4](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/tool-network-egress/spec.md)：出网批准与拒绝说明。
  - [SPEC-plugin-package-v2-and-config-4layer v1](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/plugin-package-v2-and-config-4layer/spec.md)：安装、更新、包账本。
  - [SPEC-office-content-preview v1](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/office-content-preview/spec.md)、[SPEC-office-layout-preview v1](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/office-layout-preview/spec.md)：办公预览。
  - 交付面沿用 [DESIGN-local-session-artifacts（draft）](https://github.com/impharaon/alpha-code/blob/9416ca7f66ba/docs/specs/local-session-artifacts/design.md) 的本机产物识别（§4.1、§4.2），不重定。
  - `alpha-platform#657` 只承接客户端侧。
- **覆盖票**：

  | 票 | 轨 | 本设计承接的小节 |
  | --- | --- | --- |
  | `#1954` 子助手等待回答时父、子对话都无法作答 | W1 | §4.1 |
  | `#1956` 定制中心 Supabase 登录的出网批准落在隐藏的对话里 | W1 | §4.2 |
  | `#1757` 出网拒绝、过期、不可用共用一句文案 | W1 | §4.2 |
  | `#1572` 联网失败卡不说是哪个服务 | W1 | §4.3 |
  | `alpha-platform#657` 线路停收码在客户端被丢失或误判（客户端侧） | W1 | §4.3 |
  | `#1931` 非 Git 文件夹的连接器「不适用」进了全局问题条 | W1 | §4.4 |
  | `#1955` 已安装云任务包看不到三个云表单 | W1 | §4.5 |
  | `#1724` 已安装包只显示组件个数，不显示名字 | W1 | §4.5 |
  | `#1949` 市场卡片截断凭据与授权前提 | W1 | §4.5 |
  | `#1945` `cloud:docs` 表单写死只有代码输入 | W1 | §4.6 |
  | `#1950` 来源搜索失败没有重试 | W1 | §4.6 |
  | `#1935` 目录安装的包检查更新时被误判为「连不上」 | W1 | §4.7 |
  | `#1775` 视频理解可信准备未关联时静默发空 `_meta` | W1 | §4.8 |
  | `#1951` 打开自动化运行记录到不了那段会话 | W1 | §4.9 |
  | `#1965` 云端自动化也显示「本机任务消耗平台额度」 | W1 | §4.9 |
  | `#1592` 中文逗号分隔的自动化描述解析失败 | W1 | §4.9 |
  | `#1922` 本次产出只列中间截图、漏掉实际交付 | W2 | §4.10 |
  | `#1967` 「未落盘」产物重下只带 `{ id }` | W2 | §4.10 |
  | `#1968` 下完一件后同一任务的其他云产物从列表消失 | W2 | §4.10 |
  | `#1971` 云清单连不上却显示「还没有产出文件」 | W2 | §4.10 |
  | `#1921` 正文相对链接把整个窗口导航走、生图卡「查看大图」外开 | W2 | §4.11 |
  | `#1933` 首页与会话的文件预览能力不同 | W2 | §4.11 |
  | `#1938` 导出会话文件后文件列表不刷新 | W2 | §4.11 |
  | `#1936` 原生预览首帧前只有空白 | W2 | §4.11 |
  | `#1964` PPTX 柱图、折线图整块空白 | W2 | §4.12 |
  | `#1977` 项目符号 `&#x2022;` 显示成 `&` | W2 | §4.12 |
  | 231 页 PPTX 被拒（随 `#1964` 一并处理） | W2 | §4.12 |
  | `#1962` 聊天生成的 PPTX 缺母版、版式、主题，Keynote 打不开 | W2 | §4.13 |
  | `#1937` `{reason}` 单花括号不替换 | W2 | §4.13 |
  | `#1972` 网页分页自检截图带滚动条 | W2 | §4.13 |
  | `#1952` 源数据排序后切片器选中项错位 | W2 | §4.14 |
  | `#1958` 审查行「添加评论」点了没反应 | W2 | §4.15 |

## 2. 地面真相

只列本设计依赖的行为。审计综合（`audit-synthesis-72-tickets.md`）中的结论，凡与下表不符者，以下表为准。§10 逐条记录了订正。

### 2.1 Wave 1：审批、插件、自动化、失败码

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 子助手里的提问工具以**子会话** id 建表单，经 Location 总线发 `form.created` | `packages/core/src/tool/plugin/subagent.ts:186-195`（子会话 `parentID = context.sessionID`）；`packages/core/src/tool/plugin/question.ts`（`permission.assert({ action: "question" })` 后 `forms.ask({ sessionID: context.sessionID, metadata: { kind: "question" } })`）；`packages/core/src/form.ts:124-150` | 提问挂在子会话 id 上；父会话的停靠区按自己的 id 读，结构上看不到 |
| 停靠区的提问与审批只按当前会话 id 取 | `renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx:73-77`（permission）、`:85-88`（question）、`:90-94`（elicitation） | 父会话需要一份「本会话及其后代」的投影 |
| 目录引导只列根会话；子会话不在 `state.session` 里；重连（`server.connected`）对每个已知目录重新引导，同样整体替换 | `renderer/stores/engine-sync.tsx:201`（`roots: true`）、`:220`（整体替换）、`:316-333`（`apply` 收到 `server.connected` 即重新引导） | 停靠区的子助手卡（`session-composer-dock.tsx:106-120` 按 `parentID` 过滤 `state.session`）在重新引导后看不到子会话；后代读取若不进引导的同一代次，重连会把它冲掉（§10 R2） |
| 审批卡的「谁在请求」从**已载入的消息**里找；子会话的消息没载入时找不到，审批面按未知助手自动拒绝 | `renderer/codepuppy-ui/permission-watcher.tsx:32-35`（`resolveApprovalAgent(messages, …)`，`messages` 取自本目录 store 的 `state.message[request.sessionID]`）；`PermissionDialog.tsx:507-508`（主体须是 `agent`）、`:538`（`verified`）、`:145-147`（未核实即拒） | 父会话代答子会话审批时，必须先有会话记录上的 `agent`（§4.1） |
| 停靠区的连接器提问同时合并本会话与 `"global"` 桶 | `session-composer-dock.tsx:89-94` | 改成树投影时不能丢掉 `"global"` 桶 |
| 引擎表单字段带条件显示（`when`）与 `hidden`；引擎拒绝不活跃字段的答案；桌面的两个表单解析器都不认 `when` | `packages/schema/src/form.ts:28-40`（`When`）、`:42-51`（`FieldBase.hidden`/`when`）、`:112-120`（`Field` 联合）；`packages/core/src/form.ts:236-262`（`isActive`，不活跃字段带答案即拒）；`renderer/design-system/schema-form.ts`（`parseFormSchema` 只认平铺 JSON Schema）；`renderer/features/session-dock/elicitation.ts:8`（`elicitationSchema` 忽略 `when`） | 把 `Form.Info.fields` 直接交给 `SchemaForm` 会显示不该显示的字段，提交即被引擎拒；需要按 `Form.Field` 渲染并按 `when` 动态过滤（§10 R3） |
| 引擎的表单事件只有 `form.created` / `form.replied` / `form.cancelled`；引导已经列出全部表单；回复与取消目前只翻译成提问与连接器提问的落定 | `packages/schema/src/form.ts:173-177`；`engine-sync.tsx:204`（`api.form.list(at)`）、`:225-228`（只分出 question、elicitation）、`:140-141`（`SETTLES`）；`engine-events.ts:194-198` | 通用表单的「已落定」要在 renderer 内翻译成一个事件；引导时从同一次 `form.list` 重建，不另读 |
| 会话 id 为 `"global"` 的连接器提问，回复时带 `x-opencode-directory` 头；提问与取消不带 | `renderer/services/engine-mcp-signin.ts:38-45`（`located`）；`renderer/services/engine-approvals.ts:247-252` | 通用表单的 `"global"` 回复要带同一个头 |
| 引擎会话列表可按父会话过滤 | `packages/schema/src/session.ts:79-89`（`parentID: ID \| null`）；包装层只暴露 `roots`：`renderer/services/engine-client.ts:233-240` | 「列出某会话的子会话」已有协议能力，只需在包装层放开 |
| 提问卡提交前要求请求属于当前绑定会话 | `renderer/codepuppy-ui/session-workspace/session-question-card.tsx:65` | 父会话代答子会话的提问时会被这道检查拦下，规则需扩到「本会话或其后代」 |
| 提问卡在子会话页不被隐藏 | `session-composer-dock.tsx:231-240` 在 `:263` 的 `<Show when={childSession()}>` 之外 | 审计说「子会话页隐藏提问卡」不成立（§10 R1） |
| `form.created` 只认两种表单，其余**静默丢弃** | `renderer/services/engine-events.ts:188-193`；`renderer/services/engine-approvals.ts:14-30`（`metadata.kind === "question"`）；`renderer/services/engine-mcp-signin.ts:22-33`（`"mcp-elicitation"`） | 其他 `metadata.kind` 的表单没有任何呈现面 |
| `form.created` 的会话 id 在 `data.form.sessionID`，不在顶层 | `engine-events.ts:175-177` 只读 `data.sessionID` | 这类事件的目录只能来自帧上的 `location`，`directories.remember` 不会登记该会话 |
| 出网批准的「列出」会把**所有调用者**记成没有收件会话的卡片的观看者 | `main/network-egress-approval.ts:126-141`（`:132` `group.viewers.set`）；`main/network-egress-ipc.ts:19-24` | 隐藏的对话停靠区（`display: none`，`renderer/shell/app-shell.tsx:202` `keepAlive`）也在列出。定制中心发起的 OAuth 批准因此显示在看不见的对话里，这是 `#1956` 的根因 |
| 卡片的收件会话不是归属：等待期间把**当时所有在跑的活动**所在会话都并进 `recipients`；归属恒为 `{ kind: "unknown" }` | `main/network-egress-approval.ts:49-61`（`collect`）；`shared/network-egress-wire.ts:20` | 「有收件会话就只给收件会话」会把 OAuth 卡交给一个碰巧在跑的隐藏会话；可见观看者必须**无论 recipients 如何**都能看到（§10 R4） |
| `listApprovals` 返回 `Result`，且要求调用会话在活动集合里 | `shared/network-egress-wire.ts:47`（`Result<T>`）、`:51`；`main/network-egress-approval.ts:127`（`activity.contains(input.session)` 不在即 `unavailable`） | 首页（没有会话）与非对话模式无法以会话身份列出；契约须如实写成 `Result` |
| 通知（`codepuppy.network.notice`）只带五态，不带原因；ext 侧给模型的说明是同一句常量 | `shared/network-egress-wire.ts:66-72`；`main/network-egress-approval.ts:44-48`；原因来源：`:67`（`user-denied`）、`main/network-egress-proxy.ts:399`（`non-public`）；`packages/ext/src/network-egress.ts:105-160`、`packages/ext/src/context-injection.ts:635-636`（`NETWORK_EGRESS_NOTE`） | 「你拒绝了」与「不是公网地址」在模型与卡片上分不开（§10 R5） |
| 拒绝详情只取出权威方，没有取出原因类别 | `shared/egress-denial.ts:52-64`（`egressPolicyDenialOf`）；`EgressDenialDetail` 与 `egressDenialDescription` 已有四类（`:67-69`） | 原因类别存在却没有传到卡片，所以 `#1757` 的四态只显示一句文案 |
| 模态对话框把 `body` 下除自身宿主外的每个子节点都标成 `inert` + `aria-hidden`，并把焦点拉回对话框 | `renderer/codepuppy-ui/dialog-core.ts:185-208`（`updateLayers`）、`:162-165`（`onFocusIn`）、`:248`（`portalHost`）；层级令牌 `design-system/tokens.css:143-144`（`--a-z-modal: 900`、`--a-z-toast: 1000`） | 定制中心的安装确认框开着时，窗口级出网卡若挂在普通层里会被一起禁用，OAuth 等不来批准 |
| 引擎把网络层写进失败码前缀时**不带主机** | `packages/core/src/session/to-session-error.ts:57-60`；`packages/schema/src/codepuppy-net-failure.ts:208-220` | 回合失败卡 `turnNetCopy` 调 `netFailureCopy(row.netLayer)` 不传主机（`renderer/codepuppy-ui/session-timeline/cards/tool-cards.tsx:906-907`）；工具卡已经传主机（`:790`） |
| 前缀读回只留网络层码，非网络登记码被丢弃 | `renderer/services/engine-shapes.ts:343-347` | 平台登记码不经这条前缀（见下行），`#657` 的根因不在这里，但前缀里的非网络码确实丢了 |
| `route_usage_stopped` 走 `[failure_code=…]` 尾标与 JSON `code`，已被识别；但只在状态为 402 或缺失时才算数，且这一原因只给「换模型」一个动作 | `renderer/allowance-presentation.ts:21`、`:93`（`platformFailureOf`）；`renderer/codepuppy-ui/session-timeline/timeline-model.ts:1167-1174`；`tool-cards.tsx:947` | 线路停收以其他状态返回时被当成普通错误；停收恢复后没有重试入口（§10 R6） |
| 连接器 `workspace` 类失败（含 `not-git`）一律算问题 | `renderer/extensions/connector-launch-presentation.ts:62-71`；`renderer/codepuppy-ui/background-problem-watcher.tsx:82-126` | 非 Git 文件夹进了全局问题条 |
| 已安装包详情没有云表单；「包含」一栏只有分类计数 | `renderer/extensions/extension-detail.tsx:150-379`（`InstalledPackageDetail`）、`:330-340`；安装前分支 `:606-618` 渲染 `CloudFormBox`、`:654-660` 渲染前提 | 安装前后是两份实现，`#1955` 与 `#1724` 是同一个缺口 |
| `packageDetail` 只在**已载入的目录视图**里按 `catalogId` 找；已下架或经来源安装的包得到 `null` | `main/remote-catalog.ts:27-34`；已安装的权威另在包账本：`main/packages-store/queries.ts:17-26`（`installedPackages()` 解码 `manifest_json`，每个组件带 `entry.kind` 与 `hostName`） | 安装后的能力视图不能只靠目录；目录里没有时由账本合成同一形状（§10 R8） |
| 市场卡片只显示描述，不显示前提 | `renderer/extensions/extension-hub.tsx:1498-1530`；`shared/catalog-package-view.ts:41-63` 有 `prerequisites.items` | `#1949` |
| 云流水线表单写死 docs 只收 `{ code }`；字段名在契约里带 `input.` 前缀；code-review 有自己的文件 / 改动选择；office-report 的格式由目录身份决定 | `renderer/extensions/cloud-form-box.tsx:283`（`PipelineEntryForm`）、`:401-409`；code-review：`:342-350`、`:440-466`；office-report：`:397-400`（`cloud:word/excel/powerpoint` → `docx/xlsx/pptx`）、`:477`；契约 `packages/codepuppy-kernel/src/plugin-package.ts:194-201` 的 `inputContract`（`:196`）；官方样例字段名为 `input.code`、`input.type`：`packages/codepuppy-kernel/test/official-cloud-samples.json:120-135` | 表单按 `inputContract` 生成，载荷键去掉 `input.` 前缀；code-review 与 office-report 的现有控件保留（§10 R9） |
| 来源搜索的资源没有取出 `refetch`，失败分支无重试 | `renderer/extensions/plugin-source-results.tsx:30`、`:50-52` | `#1950` |
| 非策展的目录安装包，来源被推导成 marketplace | `main/packages-store/queries.ts:40`（`origin` 按 `ownership.curated` 判）、`:54`（`source` 同样按 `ownership.curated ? catalog : sourceOf(...)`）；`main/package-source.ts:13-40`；更新检查只有 `unreachable \| no-source` 两种未知：`main/package-updates.ts:39-56`、`:68-81`（目录里查不到版本也记 `unreachable`）；`main/install-from-source.ts:113-131` 返回 `{ kind: "catalog" }` 但不落库 | 「从哪个渠道装的」与「上游是谁」混在一个字段里；下架与连不上分不开 |
| marketplace 包的更新按显示名推出来的本地键找候选 | `main/package-updates.ts:60`（`"local:" + displayName…`）；`main/plugin-sources.ts:58`（marketplace 条目只有 `id`、`displayName`、`description`、`source`） | 改名即对不上；需要条目上的稳定插件键 |
| 安装与升级**整份替换**安装元数据：调用方给了 `installMetadata` 就不读旧值 | `main/packages-store/packages.ts:186`（`input.installMetadata ?? readInstallMetadata(current)`）；来源安装只带 `mcpVersions` 与 `commandSource`：`main/install-from-source.ts:222-230`；`upgradePreservingPreferences` 经同一个 `installPackage` 写入：`packages.ts:360-372` | 新增的 `installChannel` 若沿这条路写，会在下次来源安装或升级时被冲掉；合并只需在 `packages.ts:186` 一处做（§10 R10） |
| 可信准备关联未成立时，调用**照常发出但 `_meta` 为空** | `packages/core/src/mcp/codepuppy-pinned-files.ts:118-143`（`withCall`：`!matched \|\| !input.preparation` 时 `run({})`）、`:114-117`（`listed()` 一旦驳回就再也翻不回来）、`:88-112`（ensure 无关联即 `INVALID_REQUEST`）；比对要求完全相等：`packages/core/src/mcp/codepuppy-first-party-mcp.ts:183-189`；MCP Apps 路径调用不带 preparation：`packages/core/src/mcp/index.ts:1635-1645` | 媒体服务在 `resources/video-mcp/assets.ts:98-104` 才以 `component_download_failed` 失败，已经远离根因 |
| **`#1775` 的确定根因**：随包第一方 MCP 被当成第三方插件注入了 `CLAUDE_PLUGIN_ROOT` / `CLAUDE_PLUGIN_DATA`，环境摘要与声明不等，第一方绑定不成立，固定文件处理器根本没注册，调用于是走 `run({})` | `shared/plugin-mcp-config.ts:135`（只看 `input.description.provider === "bundled"`）；激活时 `provider` 存在 description 之外：`main/package-mcp-activation.ts:131`（快照 `description: { entries, options }`）、`:232`（`bindPluginMcp({ description, provider, … })`）；同文件 `:120` 已经用 `input.provider ?? input.description.provider`；`packages/core/src/mcp/codepuppy-first-party-mcp.ts:95`（环境摘要不等即跳过）；`packages/core/src/mcp/client.ts:422-423`（无第一方声明不注册）、`:828`（`pinned ? pinned.withCall(…) : run({}, signal)`） | 关联三态（上一行）只在绑定成立后才有意义；先修绑定，再保证所有随包第一方 MCP 都有绑定（§10 R11） |
| MCP Apps 视图调受管工具时不带会话与准备 | `main/mcp-app-bridge.ts:77-81`（`tools/call` → `services.callTool(owner, name, args, signal)`）；`main/mcp-app-services.ts:41-50`；`packages/core/src/mcp/index.ts:1636-1645`（`authorizeApp({ sessionID: owner.sessionID, … })` 之后 `service.callTool({ server, name, args })`，`:1644`）；`:1366-1369`（`callTool(input, progress, preparation)` 原样转给连接）；固定文件的关联令牌由 `withCall` 自己生成（`codepuppy-pinned-files.ts:117-142`，`randomUUID`），`preparation.callID` 只作身份与日志 | 应用调用没有 Tool.Context，准备进度无处上报；`callID` 由 core 在这一处生成 |
| 云自动化的运行记录把作业 id 写进 `sessionID` | `main/codepuppy-cloud-schedules.ts:203-209`；类型 `shared/automation-types.ts:15-26` | 打开历史时把作业 id 当会话 id 去找 |
| 本机自动化在独立引擎上跑（随机端口）；打开运行记录时把它加成一台服务器并设为活动 | `main/automation-engine.ts:30-37`（`listen(0)`）；`main/index.ts:1086`（连接口返回 `serverKey: connection.url`）；`renderer/shell/root.tsx:195-199`；`renderer/stores/engine-server.tsx:74-83`（`setActive`；`add` 即 `setState("active", key)`）；鉴权头由 main 补：`main/windows.ts:263-269` | 路由带了 `serverKey`，但 `renderer/index.tsx:266-269` 只判它是否存在，不判它是否等于活动服务器，`:465-469` 的 `gone` 仍读活动服务器 |
| 切活动服务器会**卸载整个路由**：路由挂在按同步 store 键控的 `<Show keyed>` 里；重挂后的 `MemoryRouter` 只在**页面重载**时才从存下的位置起步 | `renderer/stores/engine-server.tsx:106-112`（`<Show when={props.server.sync()} keyed>`）；`renderer/index.tsx:218-228`（`RestoredRouter` 在 `RootShell` 之内）；`renderer/reload-place.ts:9-14`、`renderer/reload-place-store.ts:33-59`（`reloaded()` 判 `navigation.type === "reload"`；`restoredRoute()` 只在重载时返回） | `root.tsx:198` 在 `server.add` 之后才 `navigate`，那时发起导航的路由已被卸载，新路由从 `/` 起步：这是 `#1951`「到不了那段会话」的确定因果（§10 R28） |
| 左栏打开会话、新对话、⌘K 都用**活动**服务器的键 | `renderer/index.tsx:300-327`（`serverKey()` = 活动服务器） | 看过一次自动化会话后，左栏的普通会话会被拼成自动化引擎的地址；需要回到主服务器 |
| 面板在点击那一刻读自动化引擎连接 | `renderer/automations/automation-panel.tsx:348-361`（`window.api.automations.connection()`） | 这一点已经成立，设计保留，不缓存连接 |
| 云定时任务的结果按作业 id 落进目标项目的 run 目录；renderer 没有按作业 id 打开结果的界面 | `main/codepuppy-cloud-schedules.ts:176-189`（`saveRun(projectDir, job.job_id, …)`）、`:203-205`（`runDir`）；`preload/index.ts:427`、`:429`（`cloud.status(jobId)`、`cloud.artifacts(jobId)`）；运行行现有「打开文件夹」：`renderer/automations/automation-panel.tsx:835-836` | 云作业结果是一个以 `jobId` 为 `runId` 的运行产物 run，宿主要新建（§4.9） |
| 首页右栏只在首页路由挂着：`ChatMain` 是互斥的 `<Switch>`，在会话页时 `HomeRightPanel` 不存在；「外壳投递、右栏取走」的一次性预览请求已有先例 | `renderer/index.tsx:459-533`（`<Switch>` 在 `:471-531`）；`codepuppy-ui/CodePuppyHome.tsx:182`；`features/preview/file-request.ts:5-20`（⌘K 文件结果由 `index.tsx:369-373` 投递，`home-right-panel.tsx:35-39`、`codepuppy-session-workspace.tsx:138`、`session-workspace-shell.tsx:718` 取走） | 云作业交付项的「打开」不能登记在首页右栏，改由始终挂着的 `Window` 登记，经同一个一次性请求投递（§4.9，§10 R28） |
| 左栏、⌘K「对话」、系统通知的数据源都是**活动**服务器；活动胶囊的来源只有目录与会话 id，没有服务器；`EngineGate`「换到 …」直接改活动服务器 | `renderer/index.tsx:241-264`（`serverInfo` 取 `server.current`，事件用 `sync.on`）；`shell/app-shell.tsx:130-158`；`shell/root.tsx:106`、`:131-146`（通知监听活动的 `useServerSync()`）；`shared/domain-services.ts:16` | 只把入口的键换成主引擎，会把自动化引擎列出的会话 id 拼到主引擎地址上。数据源与键必须一起绑定（§4.9） |
| 模态焦点只在面板内循环；面板 DOM 一变就把焦点拉回面板 | `codepuppy-ui/dialog-core.ts:57-70`（`focusGuard` 只取面板内可聚焦项）、`:71-77`（`containFocus`）、`:142`、`:223`（观察栈顶面板）；`codepuppy-ui/Dialog.tsx:92-97`、`:119-124`（首尾守卫） | 只豁免 `inert` 与 `onFocusIn`，批准卡点得到却 Tab 不到，安装确认框的进度更新还会把焦点抢走（§4.2） |
| 费用提示不分本机与云 | `renderer/automations/automation-panel.tsx:416`、`:792`；`renderer/i18n/zh.ts:273` | `#1965` |
| 一句话解析的分隔符集合里没有全角「，；：」 | `shared/automation-nl.ts:66`（`od -c` 实测只有 ASCII `,` `;` `:`） | `#1592` |

### 2.2 Wave 2：产物、预览、办公

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 本机产物提取器已写好，但没有接到界面上 | `renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts:127-148`（`readLocalArtifacts`，已排除 `.document-output`，`util/src/codepuppy-document.ts:59`）；全仓唯一的引用是 `artifacts-core.ts:36` 的注释 | 「本次产出」只读运行产物（`renderer/features/preview/files-panel.tsx:144-231`），漏掉模型在本机写成的交付件 |
| 时间线回合尾部把每个工具的媒体附件都挂成预览行，包括文档工具自检阶段的截图 | `renderer/codepuppy-ui/session-timeline/timeline-model.ts:1354-1366`（`toolMediaOf(part).forEach(… trailing.push({ kind: "media" … }))`）；阶段字段：`cards/tool-card-model.ts:125`（`documentStage`）、`packages/util/src/codepuppy-document.ts:59`（`DOCUMENT_WORK_DIR = ".document-output"`）、`:64-67` | `#1922` 里「只列中间截图」的另一半在时间线：自检截图被当成交付展示 |
| 文档工具的元数据无论成败都带同一个产物记录，没有「检查通过」这一位；工作区文件状态只返回大小 | `packages/util/src/codepuppy-document.ts:163-170`（`documentMetadata`：`rendered ? receipt : artifact`）；`shared/file-viewer.ts:59`（`WorkspaceFileStatResult` 只有 `size`） | 「有文档工具回执」不等于「检查通过」，也不等于「检查的是现在这份」（§10 R20） |
| 云清单只在本地清单为空时才去拉，且拉取失败被吞掉 | `files-panel.tsx:238`（`entries.length === 0` 短路，`.catch(() => undefined)`） | 下完一件后本地清单不再为空，兄弟云产物随之消失（`#1968`）；网络失败显示成空态（`#1971`） |
| 卡片派生已经按 id 合并本地与云（本地优先、云补缺） | `renderer/codepuppy-ui/artifact-workbench/workbench-core.ts:47-104`（`deriveCards`） | 合并规则现成，问题只在「拉不拉云清单」 |
| 「未落盘」重下只带 `{ id }` | `renderer/features/preview/preview-pane.tsx:189`（missing 态只回传名字和大小）、`:354`（`cloudMeta ?? { id }`）；`files-panel.tsx:249-252` 只在 cloud-only 时附 `cloudMeta` | `#1967`；描述符本在清单条目里（`deriveCards` 已把它放进 `downloadPayload`） |
| 正文里的 http 链接被全局拦截外开；相对链接没有拦截，按 renderer 地址解析后**在窗口内导航**，main 放行 renderer 地址 | `renderer/services/markdown-stream.ts:85-91`（只给 http(s) 加 `external-link`）；`renderer/index.tsx:179-185`；`main/windows.ts:257-261` | `#1921` R01「解析为 `oc://renderer/…`、整个对话消失」的确定因果 |
| 正文点击只处理 `[data-seek]`；快照预览里的 `RichMarkdown` 不带任何回调；路径证明函数不解码、拒绝 `.` 段 | `renderer/features/timeline/rich-markdown.tsx:123-128`；`renderer/features/preview/preview-pane.tsx:497-504`（`RichSnapshotPreview`）；`renderer/codepuppy-ui/session-timeline/timeline-model.ts:1084-1096`（`reviewPathOf`） | `./report.md`、`file://…`、`%20` 编码的链接都证明不了；快照预览里的链接同样会在窗口内导航 |
| 生图卡「查看大图」进的是**审查**页签，不是预览；第三个按钮「用『预览』打开」才外开 | `renderer/codepuppy-ui/session-timeline/cards/cloud-image-card.tsx:241-251`（`focus`：`intents.openFile` 或 `focusArtifact`）、`:490`（「查看大图」）、`:272-284`、`:496`（外开）；`session-timeline.tsx:326-336`（`openFile` → `rail.jumpToReview`） | 订正初稿「查看大图直接外开」；`#1921` R18 的修法是让「查看大图」进预览 |
| 会话右栏里，审查等面板拿到的是**内层**右栏对象，它的 `openFileViewer` 还在写旧的 `fileViewerTarget`；外层那个会开预览 | `renderer/codepuppy-ui/session-workspace/session-workspace-shell.tsx:643`（`SessionPreviewRail` 内 `const rail = state.rail`）、`:428`、`:347`、`:452-456`（旧 `fileViewerTarget`）；外层：`:758-781`（`openFileViewer` → `preview.open`）；`SessionRightRail` 的 `review` 是必填：`renderer/features/preview/session-right-rail.tsx:14` | 审查卡「查看整份文件」等入口打不开预览；首页挂 `SessionRightRail` 时没有审查页签可给 |
| 导出会话的保存框默认只给文件名，落到系统默认目录 | `main/session-inspector-ipc.ts:167-168`（`defaultPath: defaultName`） | 导出到工作区要用户自己找；刷新判据需要 main 告诉「是否落在工作区里」 |
| 首页右栏仍是旧版：旧 `WorkspaceRightPanel` 加旧文件查看器 | `renderer/codepuppy-ui/home-right-panel.tsx:24-79`（`HomeRailFiles`）；会话页走 `SessionRightRail`：`session-workspace-shell.tsx:690` | 两套查看器，音视频能力不同（`#1933`） |
| 新文件面板列目录后不再刷新；旧面板订阅了文件变化 | `files-panel.tsx:73-85`；旧：`renderer/codepuppy-ui/session-rail/files/session-rail-files.tsx:167-171`；引擎事件翻译：`renderer/services/engine-events.ts:95-97`、`:199` | 导出由 main 直接写盘（`main/session-inspector-ipc.ts:124-142`，返回 `savedTo`），是否触发引擎监视取决于路径；面板需要两条刷新来源 |
| 原生预览开出来之前和装载过程中，没有任何加载状态 | `renderer/features/preview/native-slot.tsx:17-44`；`main/rail-preview-host.ts:557-561`（`loadURL` 只记日志）；状态类型无装载态：`shared/file-viewer.ts:110-119` | `#1936` |
| 每个发起 renderer 至多一个右栏预览：打开新的先关掉旧的 | `main/rail-preview-host.ts:488`（`closeRecord(record, "replaced")`）；打开代数 `:449-454` | 「先开原生、后台开 PDF、再换过去」若直接调现有打开入口，PDF 一开原生就被关掉；需要一个不替换的暂存视图 |
| Office 结局只在 renderer 来读状态时才去宿主页取；宿主页没有 preload，只在 `window` 上写一个属性 | `main/rail-preview-host.ts:633-666`（`railPreviewStatusRefreshed` → `refreshOfficeOutcome` 的 `executeJavaScript`）；`src/office-preview/index.ts:27-34`（`window.__codepuppyOfficeOutcome`）；被拦路径只进数组：`rail-preview-host.ts:192-195`（`recordBlocked`） | 取消轮询之后，结局与被拦路径都需要 main 主动发现并推送 |
| LibreOffice 钉版 id 含 `/` | `resources/pinned-files.json:515`（`libreoffice/darwin-arm64/26.8.3`） | 不能直接用作缓存文件名 |
| ext 的文档渲染从调用方会话的 Location 取执行环境，并要求工作根等于该 Location 的 `.document-output`；每次渲染另有 `documentRuntimeRoot/jobs/<id>` | `packages/ext/src/document-render.ts:211-215`（`host.environment(caller)` 与工作根核对）、`:343`（`jobs/<renderId>`） | 预览转换没有调用方会话，不能走 `host.environment` |
| 结构门通过时，即使走版式画布也立刻算一遍提取内容；内容类型覆盖的重名检查逐个比较 | `renderer/codepuppy-ui/session-rail/files/file-viewer-state.ts:220`（`officeViewerContentOf`）；`shared/ooxml.ts:746`（`values.some(…toLowerCase())`）、`:13`（`maxContentTypesBytes: 256 * 1024`） | 大演示文稿打开时多做一遍没用到的提取；`[Content_Types].xml` 超 256 KiB 的正常大文件被拒 |
| 原生载体在 renderer 有两份实现 | 产物：`preview-pane.tsx:285-351`（`ArtifactRailPreview`）；工作区文件：`renderer/codepuppy-ui/session-rail/files/file-viewer-view.tsx:371`（`OverlayRegion`，`:395` 打开、`:418-420` 轮询） | 加载态与双引擎切换只能做一份（K2） |
| PPTX 宿主没注册图表加载器；库遇到图表时标 `missing-capability` 后直接返回；宿主只凭 `slideCount > 0` 判成功 | `src/office-preview/index.ts:63-80`；`node_modules/.bun/@file-viewer+pptx@3.0.0/.../dist/chart.js:1-4`（`registerPptxChartLibraryLoader`）、`:169-173`；导出：`dist/index.d.ts:5` | 能力存在，只差装配（采信 Codex，§10 R14） |
| `@file-viewer/capability-pptx-charts@3.0.0` 依赖 `@file-viewer/pptx: 3.0.0`（精确）、`billboard.js ^3.17.2`、`d3-format ^3.1.2`；最新 3.3.7 绑定 pptx 3.3.7 | `npm view`（2026-12-06） | 与现钉的 pptx 3.0.0 同版装配 |
| `&#x2022;` 的错误在 3.0.0 与 3.3.7 的 worker 里**逐字相同**：默认分支 `return "&#"+t.charCodeAt(0)+";"`，属性值未解码 | 3.0.0：`dist/worker/pptx.worker.js` 第 11 行；3.3.7：`npm pack` 解包后同函数 | 升级修不了；worker 是构建脚本「原样搬过来」的独立文件：`packages/ui-mac/scripts/build-office-preview.ts:29-39` |
| 231 页被拒的真实原因是 ZIP **条目数**上限 512，不是页数上限 | `shared/ooxml.ts:10`、`:537-538`（`ZIP_ENTRY_LIMIT`）；QA 样本 513 个条目 | 条目数已受中央目录字节上限约束（每条至少 46 字节，在 `maxCompressedBytes` 内），这个单独上限把正常文件拒之门外 |
| LibreOffice 就绪的判据在 main；实际转换只在围栏内的 ext 里跑 | `main/runtimes-ipc.ts:59-86`（`libreoffice()`）；`packages/ext/src/document-render.ts:114-131`、`:352-378`；`packages/ext/src/document-process.ts:9-21`（`runDocumentPython`）；`resources/document-runtime/render_document.py:301-405`（先转 PDF，再逐页栅格化） | 预览转换要沿用围栏内的执行，不能由 main 起 `soffice`（ADR-051） |
| main 调 ext 已有插件 RPC 通道 | `packages/ext/src/policy/index.ts:489`（`context.rpc.register`）；`main/tool-policy-client.ts:35`、`:102`（`/api/rpc/<id>/<method>`） | 预览转换沿用这一通道 |
| 隔离 PDF 预览现成 | `main/rail-preview-host.ts:551-556`（`kind === "pdf"` 加 `#toolbar=0`） | 高保真结果直接复用 `pdf` 载体 |
| 失败 PPTX 只有 5 个 ZIP 成员，没有母版、版式、主题；是 shell 用 `zipfile` 手写的，没有文档工具回执 | `#1962` 正文 | 只有文档工具的校验链能当场把这件事告诉模型 |
| 文档工具对 PPTX 只查 `presentation.xml` 与内容类型 | `render_document.py:312-316` | OPC 关系完整性没人查 |
| 字典里只有这一处单花括号 | `renderer/i18n/zh.ts:1180`、`renderer/i18n/en.ts:1200`；解析器只认 `{{name}}`：`renderer/i18n/index.ts:167` | `#1937` |
| 分页截图逐屏 `capturePage`，没有隐藏滚动条 | `main/document-chromium.ts:244-256` | `#1972` |
| 排序写盘时，编辑事务按源快照差异重建透视；重建换了缓存共享项的顺序，但切片器缓存仍按旧下标选中 | `resources/office-excel/codepuppy_office/excel.py:231-236`（sort）、`:79-101`（`prepare_save` → `pivot_rebuild.rebuild`）；`resources/office-excel/excel_mcp/operations/pivot_rebuild.py:35-49`（沿用 `cacheId`）；`pivot_cache.py:17`（`build_cache`）；`slicer_manage.py:64`（按下标取值）；另一调用方：`slicer_pivot.py:185-192` | 透视按值重算是对的（仍是 Q2+Q4=15,000），错的是切片器下标（显示成 Q3+Q1）。`#1952` 的期望是「保持原来选的季度」 |
| openpyxl 每个工作表各读一份透视缓存；合并成一份的函数现成，但保存前的重建不调用它；共享同一 `cacheId` 的透视在保存前各自重建；不能重建的透视在保存前直接记失败，而切片器路径对同样情形改为请 Excel 打开时刷新 | `excel_mcp/operations/slicer_pivot.py:211-218`（`share_caches`）；`codepuppy_office/excel.py:79-101`（逐个 `pivot_rebuild.rebuild`，`:89` 不能重建即抛错）；`slicer_pivot.py:182-189`（`_apply`：`refreshOnLoad = True`）、`:191-196`（`_rebuild_all` 一组共用 `made[0].cache`） | 逐个透视各自映射会让共享同一缓存的切片器被重写多次、互相覆盖；映射要按缓存为单位一次完成（§10 R22） |
| 透视项的显示顺序、空项、按需补齐共享项的规则现成；文本比较不分大小写 | `slicer_pivot.py:45-60`（`ensure_items`）、`:71-82`（`slicer_order`）、`:84-103`（`empty_items`）；`excel_mcp/operations/pivot_fields.py:78-80`（`sort_key`，文本 `casefold`） | 值身份应按 `sort_key` 判等（与 Excel 一致），不另写比较规则 |
| 排序只搬单元格，不重算行的隐藏状态 | `excel_mcp/operations/sorting.py:46-61`（`sort_range` → `write_rows`） | 已筛选的表格或自动筛选区域排序后，被筛掉的行与留下的行错位显示 |
| 审查行的「添加评论」按钮只调可选回调，生产挂载没有接 | `renderer/codepuppy-ui/session-rail/review/review-panel-view.tsx:106-111`、`:36`；`renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx:218-219`；行形状：`review-core.ts:24-29` | `#1958` |
| 发送时非 synthetic 的文本 part 按 `\n` 拼接成一段正文；提及的位置相对用户正文的起点 | `renderer/services/engine-shapes.ts:63-80`（`toPrompt`）；`renderer/codepuppy-ui/composer-state.ts:362-373`（`buildPromptRequest` 的 `extraParts`） | 评论块作为追加在后面的文本 part，不会移动提及的位置 |
| 输入框的发送要求正文非空；内容审核只查正文；请求在 `await` 之前一次拼好；发送成功判据是 `promptAsync` | `renderer/codepuppy-ui/codepuppy-composer.tsx:1805`（`if (!text().trim() …) return`）、`:1286`（`canSend`）、`:1888-1890`（`buildPromptRequest` 与 `extraParts`）、`:1917`（`moderation.check(body)`）、`:2033-2035`（`promptAsync`）；附件条：`:2106`（`ComposerAttachmentStrip`） | 只有评论、正文为空时发不出去；评论内容绕过审核；发送等待期间新增的评论若按发送时再读，会被误清 |
| 审查面只认「最后一个用户消息」的 diffs，没有回合身份；文件卡只能按文件定位；拆分视图没有评论入口；未改动段默认折叠 | `renderer/codepuppy-ui/session-rail/review/review-turn-diffs.ts:22-35`（`turnDiffsOf`）；`review-panel-view.tsx:42`（`focusTarget?: { file }`）、`:120-150`（`SplitCell` / `SplitRun`）、`:262-281`（折叠与展开）；`ReviewFileChange.patch`：`review-core.ts:14-22`；`AttachmentChip` 只有 `onRemove`：`renderer/design-system/rich/composer.tsx:59` | 评论需要记下它评的是哪个回合的哪份改动；跳回某一行要能展开折叠 |

### 2.3 停止条件（尚未实测，影响有界）

- **`#1954` 子会话页为什么也是空的**：§4.1 消除了所有能从代码推出的原因：父会话看不到、未知表单丢弃、子会话未登记目录。另一个可能是子会话页的 store 键与事件落点不一致，静态读不出来。实现时在 `form.created` 投影与停靠区读取两处各记一行诊断，内容是表单 id、`sessionID`、`metadata.kind`、事件目录、读取目录，不记正文。用同一 QA 步骤复现一次即可判定。若仍为空，只回改 §4.1 的路由小节。
- **`#1938` 导出是否触发引擎监视**：§4.11 用两条来源刷新（监视事件与导出回执），不依赖这一项答案。

## 4. 接口契约

### 4.1 窗口级待答请求与子会话表单路由（`#1954`）

**归属**：window 级派生投影，位于 `renderer/stores/`，ADR-056 决定 4。它不持有请求，请求仍由各目录 store 持有（`engine-sync.tsx:115-129`）。投影只是把这些请求按会话树汇总起来。

```ts
// renderer/stores/pending-requests.ts（新）
export type PendingRequestKind = "permission" | "question" | "elicitation" | "form"
export type PendingRequestRef = {
  kind: PendingRequestKind
  requestID: string
  sessionID: string       // 发起请求的会话，可能是子会话；连接器与通用表单可为 "global"
  directory: string       // 请求所在目录 store
  createdAt: number
}
export interface PendingRequests {
  /** 本会话及全部后代上的待答请求，加上本目录 "global" 桶里的连接器提问与通用表单；按 createdAt 升序。 */
  forTree(rootSessionID: string): readonly PendingRequestRef[]
  /** 会话的后代 id（深度优先，自身除外）。 */
  descendants(sessionID: string): readonly string[]
  /** 本会话是否为 ancestor 的后代或本身（提交前校验用）。 */
  within(ancestorID: string, sessionID: string): boolean
}
export function createPendingRequests(sync: EngineSync): PendingRequests

// renderer/stores/engine-sync.tsx 增（同一目录 store 的引导代次内）
export interface EngineSync {
  /** 停靠区绑定某会话时登记；引导（含重连后的重新引导）会把登记过的会话的整棵子树一起读回。 */
  trackTree(directory: string, sessionID: string): () => void
}
```

- **后代索引**：唯一来源是会话记录上的 `parentID`，由 `session.created`、`session.updated` 事件和显式子会话读取共同维护。
  - 子会话读取**并进引导**：`engine-sync.tsx` 的引导 `run`（`:198-232`）在列根会话的同一个 `Promise.allSettled` 之后，对本目录登记过的每个会话用 `client.session.list({ directory, parentID })` 逐层读子会话。深度沿用 `SCOPE_ANCESTRY_MAX_DEPTH`（现值 16，`codepuppy-ui/session-rail/artifacts/artifacts-core.ts:204`），访问集合防环。为了不让 `stores/` 反向引用过渡目录，这个常量移到 `stores/` 一侧导出，`artifacts-core.ts` 改为从那里取，值不变。整轮读完再做一次 `generation !== target.generation` 检查，过期整轮丢弃。
  - 写入时 `draft.session` = 根会话 ∪ 子树会话（按 id 去重），不再只放根列表（`:220`）。`server.connected` 触发的重新引导（`:316-333`）走同一条路，所以重连后子树仍在，`:106-120` 的子助手卡也成立。
  - `engine-client.ts:233-240` 的包装层放开可选参数 `parentID?: string`，协议能力见 `schema/src/session.ts:79-89`。子会话记录合并进同一目录 store 的 `session` 列表，不另开字段。
- **停靠区**：`question`、`pendingApprovals`、`elicitations` 与新的通用表单四个 memo 改读 `forTree(bound.sessionID)`；`"global"` 桶照旧并入（`session-composer-dock.tsx:89-94` 的现状），树投影不丢它。显示顺序沿用现状：提问在前，连接器提问与通用表单其次，普通审批再次。子会话页照常只显示自己这棵子树。
- **来源标注**：子会话的请求在卡头标出来源，文案复用 `codepuppy.session.childTitle` 加子会话标题，不另建文案键。审批卡与提问卡同一处理。
- **审批的「谁在请求」**：`PermissionWatcher` 的 `approval`（`permission-watcher.tsx:32-35`）按顺序取助手身份，取到即止：
  1. 已载入消息里的 `resolveApprovalAgent(messages, messageID)`（现状，`engine-approvals.ts:49-55`）；
  2. 同一目录 store 里该会话记录的 `agent`（`schema/src/session.ts:40`，`toSession` 已带上：`engine-shapes.ts:27`）——子树并进引导后，子会话记录就在这里；
  3. 仍没有时，调一次 `client.session.get(sessionID)`（`engine-client.ts:242`）取记录上的 `agent`。

  三步都取不到才按现状判为未核实、自动拒绝（`PermissionDialog.tsx:145-147`）。核实规则（`:507-508`、`:538`）不放宽，只是不再因为消息没载入而误判。
- **提交校验**：`session-question-card.tsx:65` 从 `request.sessionID !== bound.sessionID` 改为 `request.sessionID !== "global" && !within(bound.sessionID, request.sessionID)`。回复仍按 `request.sessionID` 发（`engine-approvals.ts:247-252`）。审批、连接器提问与通用表单的提交函数做同样的放宽。
- **通用表单**：
  - **投影**：`engine-events.ts:188-193` 的顺序是 `toQuestion`，再 `toMcpElicitation`，最后是通用表单。通用表单发出 renderer 内事件 `form.asked { id, sessionID, form: Form.Info }`：`id`、`sessionID` 抄自 `form`，因为 `engine-sync.tsx:328-330` 按顶层的 `id` / `requestID` 与 `sessionID` 记账；`form` 原样携带引擎的 `Form.Info`，不改协议。落进目录 store 的新键 `state.form[sessionID]`。`form.created` 的会话 id 取 `data.form.sessionID`，用于 `directories.remember`；目录仍以帧上的 `location` 为准。
  - **落定**：引擎只有 `form.replied` / `form.cancelled`（`schema/src/form.ts:173-177`）。`engine-events.ts:194-198` 在现有翻译之外再发一个 renderer 内事件 `form.settled { sessionID, requestID }`；`engine-sync.tsx:140-141` 的 `ASKS` / `SETTLES` 各加 `form.asked` / `form.settled`，沿用同一套「已落定的不再回来」规则。
  - **引导恢复**：引导已经列出全部表单（`engine-sync.tsx:204` `api.form.list(at)`）。`:225-228` 在分出提问与连接器提问之后，把余下的表单（两个转换器都不认的）放进 `state.form`，与 `fresh` 合并规则相同。重连时随引导重建，不另读。
  - **渲染**：用专门的 `FormFieldsForm`（`features/session-dock` 内部组件）直接渲染 `Form.Field[]`，**不**把 `fields` 交给 `SchemaForm`。每次值变化都按引擎同一语义重算 `when`（`schema/src/form.ts:28-40`）：不活跃的字段不显示，提交时也不带它的答案（引擎会拒，`core/src/form.ts:236-262`）；`hidden` 字段不显示，答案按引擎默认处理。控件只组合 ADR-057 的现有原子与 `FormField`。字段类型认不出时显示「这个请求暂时无法在这里填写」，配一个取消按钮，不静默丢弃。
  - **回复**：走 `api.session.form.reply` / `cancel` 的现有路径；`sessionID === "global"` 时带 `x-opencode-directory` 头，与 `engine-mcp-signin.ts:38-45` 的 `located` 同一写法。
- **不做**：不新建审批状态机，不改引擎表单协议，不把子会话的请求复制到父会话的 store。

### 4.2 出网批准按「谁在看」投影，拒绝分态（`#1956`、`#1757`）

**原则**：main 只持有一份批准状态机，即 `main/network-egress-approval.ts`，不为 OAuth 另建一份（brief 约束）。改动只在 main 判定「谁在看」的方式、通知带不带原因，以及 renderer 的呈现位置。

```ts
// shared/network-egress-wire.ts 改
export type EgressViewer =
  | { kind: "window" }                                   // 窗口级宿主：非对话模式，或对话模式下没有路由会话（首页）
  | { kind: "session"; session: SessionRef; tree: SessionRef[] } // 正在看这段会话的停靠区；tree = 本会话及其后代（§4.1 descendants）
export interface NetworkEgressApi {
  listApprovals(input: { viewer: EgressViewer }): Promise<Result<EgressApproval[]>>   // 取代 { session }；返回值仍是 Result（:47）
}
export type EgressNotice = {
  /* 现有字段不变 */
  detail?: "user-denied" | "non-public"   // 只在 state === "denied" 时出现
}
```

- **观看者规则**（`listApprovals`，`network-egress-approval.ts:126-141`）：
  - 归属恒为 `{ kind: "unknown" }`，`recipients` 只是等待期间碰巧在跑的会话（`:49-61`），不是归属。所以**等待中的卡片一律交给当前可见的观看者，不看 `recipients`**：`:132` 去掉 `!group.approval.recipients.length` 这个条件，其余不变（仍只在未落定且有人等待时登记）。
  - 另外，session 观看者还能看到 `recipients` 落在自己 `tree` 里的卡片，即本会话与子助手发起的出网（`within`，§4.1）。
  - 落定的卡片照现状只交付一次就退场（`:136`）。
  - `contains` 核对（`:127`）只对 session 观看者做，核对的是 `viewer.session`；window 观看者没有会话，不做这项核对。
- **谁调用**：
  - 对话停靠区只在 `shellMode() === "chat"` 且本会话是当前路由会话时，以 session 观看者列出，`tree` 取 `descendants(session)` 加自身；其他时候不列。这样 `display: none` 的停靠区不会再登记为观看者。
  - `AppShell` 增加一个窗口级出网宿主，在「不是对话模式下的路由会话」时（含首页）以 window 观看者列出。两处在同一时刻只有一处列出。
  - 两处都解开 `Result`：`ok: false` 时这一处什么也不画，等下一次变化通知再列；不新增错误文案。
  - 两处都复用 `NetworkEgressCard`（`renderer/codepuppy-ui/network-egress-card.tsx`），不新增批准步骤，卡片和按钮不变。
- **窗口级宿主的层级**：
  - 宿主是 `document.body` 下的顶层**非模态** Portal，带标记 `data-codepuppy-modal-exempt`，固定在窗口上沿居中，`z-index: var(--a-z-toast)`，高于模态层与 `.a-dialog-backdrop`（`--a-z-modal`）。
  - **豁免在 `dialog-core.ts` 里只有一个判据，四处都用它**：

    ```ts
    // renderer/codepuppy-ui/dialog-core.ts 增
    export const MODAL_EXEMPT_ATTR = "data-codepuppy-modal-exempt"
    function modalExempt(node: EventTarget | null): boolean       // node 是 Element，且 closest(`[${MODAL_EXEMPT_ATTR}]`) 存在
    function exemptHosts(document: Document): HTMLElement[]       // 文档顺序的全部豁免宿主（带标记、已挂载）
    /** 豁免宿主自己的焦点守卫调用：把焦点交回栈顶对话框。1 = 面板第一个可聚焦项，-1 = 最后一个；栈空时什么也不做。 */
    export function returnFocusToDialog(document: Document, direction: 1 | -1): void
    ```

    1. **层级**：`updateLayers`（`:185-208`）遍历 `body` 的直接子节点时，它自己或它的直接子节点带标记（Solid `Portal` 的容器下第一层就是宿主根）就按「没有对话框」处理，还原原有的 `inert` / `aria-hidden`，不加。同一处顺带设宿主里 `[data-dialog-focus-guard]` 的 `tabindex`：栈非空为 `0`，栈空为 `-1`。没有对话框时宿主不多出 Tab 停靠点。
    2. **焦点进入**：`onFocusIn`（`:162-165`）对 `modalExempt(event.target)` 直接返回，不拉回对话框。
    3. **Tab 遍历**：`focusGuard`（`:57-70`）在跨出面板边界的那一步，也就是向前 Tab 落到 `end` 守卫、向后落到 `start` 守卫（`Dialog.tsx:92-97`、`:119-124`），先去豁免宿主：向前取 `exemptHosts` 里第一个可聚焦项，向后取最后一个。没有可聚焦的豁免项时照现状在面板内回绕。宿主的首尾各有一个守卫（与 `Dialog.tsx` 同一写法），`onFocus` 调 `returnFocusToDialog(document, 1 | -1)`：从宿主末尾向前回到面板第一项，从宿主开头向后回到面板最后一项。键盘焦点因此按「面板 → 批准卡 → 面板」循环，背景照旧够不到。
    4. **对话框更新不抢焦点**：`containFocus`（`:71-77`）在活动元素满足 `modalExempt` 时直接返回。栈顶面板一有 DOM 变化，`:142` 的观察者（`:223` 起观察面板）就调 `containFocus`；有了这一条，安装确认框里的进度更新不会把焦点从批准卡上拉走。
    5. **卡片退场**：宿主里最后一张卡落定退场、而焦点正在宿主内时，宿主先调 `returnFocusToDialog(document, 1)`，焦点不掉回 `body`。

    非豁免的节点模态行为不变：仍然 `inert` + `aria-hidden`，焦点进入仍被拉回。
  - 这样定制中心的安装确认框开着时，OAuth 批准卡仍然看得见、点得动，键盘也能 Tab 进去（`#1956` 的另一半）。
- **拒绝分态**：
  - **通知带原因**：`notice`（`:44-48`）增加可选 `detail`。用户拒绝的落定（`settle`，`:66-67`）发 `detail: "user-denied"`；通行证因目标不是公网地址被撤回（`denyPass`，`:207-209`，由 `network-egress-proxy.ts:398` 在 `ENONPUBLIC` 时触发）发 `detail: "non-public"`。
  - **给模型的说明**：ext 侧 `NETWORK_EGRESS_NOTE` 常量（`packages/ext/src/context-injection.ts:635-636`）拆成下表五种情形各一句，每句都像现在一样在注入清单里登记（`:693-694` 的 `defineText` 写法，两个 sink 各一条）；`networkEgressNote(state, detail)` 只在已登记的句子里选，不拼字符串。`packages/ext/src/network-egress.ts` 三处追加点（`:132`、`:150`、`:159`）按该请求最后一次通知的 `state`、`detail` 取句。`context-injection-inventory.snapshot.txt` 随之更新。
  - **卡片与失败卡**：`egressPolicyDenialOf`（`shared/egress-denial.ts:52-64`）的返回值增加 `detail: EgressDenialDetail | undefined`，从同一行文本里解析，不另开通道。工具卡（`ToolCard` 的失败正文）与回合失败卡按 `detail` 选文案；出网卡按通知的 `state`、`detail` 选文案。文案键在 `codepuppy.network.*` 下按态补齐，不新增界面元素。

  | 事实 | 态 | 用户看到的意思 |
  | --- | --- | --- |
  | 批准待答 | `waiting` | 等你允许连接 `site` |
  | `user-denied` | `denied` | 你拒绝了连接 `site` |
  | `non-public` | `denied` | `site` 不是公网地址，按规则不连接 |
  | `approval-timeout` | `timed-out` | 这次连接等待批准超时，可重新发起 |
  | `approval-unavailable` / 传输失败 | `unavailable` | 批准服务暂时不可用 |

- **与「全部批准」档的关系**：档位不改变出网批准语义（tool-network-egress v4）。文案中不出现档位名，避免让人误以为切换档位就能绕过。

### 4.3 失败码保真：主机名与平台登记码（`#1572`、`alpha-platform#657`）

```ts
// packages/schema/src/codepuppy-net-failure.ts（alpha 自有，ADR-043）
// 前缀文法：`[codepuppy:<code>] ` 或 `[codepuppy:<code>|<host>] `
export function withFailureCode(code: CodepuppyFailureCode, text: string, host?: string): string
export function parseFailureCode(text: string): { code: CodepuppyFailureCode; host?: string; text: string } | undefined
// host 只接受 RFC 1123 主机名或 IP 字面量（含 [v6]），长度 ≤ 253；不合文法 ⇒ 整个前缀按无 host 写入/读回。
```

- **引擎侧**：只改已接管的 `to-session-error.ts:57-60` 那个 `codepuppy(#1572)` 块，把 `new URL(cause.reason.url).hostname` 作为 `host` 写入。不新增接管文件。URL 解析失败时不带 host。
- **桌面侧**：
  - `errorData`（`engine-shapes.ts:343-347`）的投影：网络层码写入 `metadata.codepuppyNetLayer`，`host` 写入 `metadata.codepuppyNetHost`；**其余登记码**写入 `metadata.codepuppyFailureCode`，不再丢弃。
  - `turnNetCopy`（`tool-cards.tsx:906-907`）把 `codepuppyNetHost` 传给 `netFailureCopy(layer, host)`，与工具卡（`:790`）一致。
- **平台登记码**：
  - `timeline-model.ts:1167-1174` 的 `registered` 判定**去掉状态码门**。`route_usage_stopped` 与 `account_allowance_exhausted` 是平台登记的稳定码，出现即按登记原因呈现。
  - 围栏拒绝和分层联网失败仍然优先（现有顺序不变）。
  - `routeStopped` 的动作从「换模型」扩为「换模型、重试」：重试复用回合失败卡已有的继续入口，不新增动作。
- **不做**：不在客户端维护平台登记码的第二份表。`platformFailureOf`（`renderer/allowance-presentation.ts:93`）仍是唯一读法。

### 4.4 连接器「不适用」不算问题（`#1931`）

- `connector-launch-presentation.ts:62-71` 中 `workspace` 类失败按子原因区分：`not-git` 判为**不适用**（`problem: false`），其余 workspace 失败仍判为问题。
- 不适用只在该连接器的详情或审查面板内说明（现有文案），不进 `background-problem-watcher.tsx:82-126` 的全局问题条。

### 4.5 插件包能力视图：安装前后同一份（`#1955`、`#1724`、`#1949`）

```ts
// shared/catalog-package-view.ts 增：已安装包从包账本得到的能力视图（main 产出）
export type InstalledPackageCapabilitiesV1 = {
  packageId: string
  scope: "global" | { project: string }
  presentation: { displayName: string; description?: string; version: string }
  components: Array<{ componentId: string; kind: "skill" | "agent" | "command" | "mcp" | "cloud"; name: string }> // name = 账本 hostName
  cloudEntries: Array<{ id: string; behavior: CloudBehaviorV1 | CloudPipelineBehavior }>
  secretNeeds: Array<{ needId: string; label: string; componentId: string }>
}
// preload：window.api.ext
installedCapabilities(packageId: string, scope: "global" | { project: string }): Promise<InstalledPackageCapabilitiesV1 | null>

// renderer/extensions/package-capabilities.tsx（新，features 内部组件，不出包）
export type PackageCapabilitiesInput = {
  packageId: string
  /** extIpc.packageDetail(packageId)：目录视图；目录里没有（已下架、经来源安装）时为 null。 */
  view: CatalogPackageViewV1 | null
  /** 已安装时传：包账本的能力视图。 */
  installed?: InstalledPackageCapabilitiesV1
  /** 已安装时传：工具策略清单（tool-policy inventory），用于 MCP 发现的工具名。 */
  inventory?: ToolPolicyInventoryV1
  directory?: string
}
export function PackageCapabilitiesSection(props: PackageCapabilitiesInput): JSX.Element
```

- **两个读口，各管一件事**：
  - 目录视图仍来自 `extIpc.packageDetail(packageId)`（`main/remote-catalog.ts:27-34`），管安装前的判定、前提与说明。
  - 已安装的能力来自包账本，不来自目录：main 新增 `ext-installed-capabilities`，从 `installedPackages()`（`main/packages-store/queries.ts:17-26`）取这一行的 `manifest_json` 与组件行，产出 `InstalledPackageCapabilitiesV1`：组件的 `kind` 与 `name`（账本的 `hostName`）、`kind === "cloud"` 的条目连同 `behavior`（`packages/codepuppy-kernel/src/plugin-package.ts:204`）、`manifest.secrets`（`:227`）。只读，不写账本。
  - 账本是已安装事实的唯一权威（ADR-052），目录不是。所以包下架或经来源安装、`packageDetail` 返回 `null` 时，组件名与云表单仍然完整。
- **单一视图**：`InstalledPackageDetail`（`extension-detail.tsx:150-379`）与安装前的包详情分支（`:482` 起）都渲染这一个组件。已安装详情不再依赖 `extension-hub.tsx:2507` 从目录列表里找出的 `view`。
- **内容**（有 `installed` 时以它为准，没有时用 `view`）：
  - **云表单**：`installed.cloudEntries`，没有时 `view.cloudEntries ?? view.cloud`，全部条目都渲染（`#1955`），沿用 `CloudFormBox`。
  - **组件**：按类型分组列出**名字**（skill、agent、command、MCP 服务），替代计数（`#1724`）。名字取 `installed.components[].name`；安装前取目录组件的 `componentId`。
  - **MCP 工具**：已安装时列出 `inventory` 里归属该包的工具名，读口是现有的 `window.api.toolPolicy.inventory({ directory })`（`:177-191`）；未连上时显示服务名与状态。
  - **前提**：安装前用 `view.prerequisites.items`，`required` 区分「必需」与「可选」；已安装用 `installed.secretNeeds`，都是必需项（`SecretNeed` 没有可选之分，`plugin-package.ts:67-72`）。全部列出，每项一个徽标，**不截断**。
  - 目录里已没有这个包时，说明区显示「目录里已没有这个包的说明」，其余照常。
- **市场卡片**（`extension-hub.tsx:1498-1530`）：描述下方加一行前提徽标，复用同一个徽标组件。徽标超出卡片宽度时换行，不截断（`#1949`）。

### 4.6 云表单按输入契约生成；来源搜索可重试（`#1945`、`#1950`）

- `PipelineEntryForm`（`cloud-form-box.tsx:283`）的**文本字段**全部由 `CloudPipelineBehavior.inputContract` 生成（`plugin-package.ts:194-201`），删除 `:401-409` 的 docs 特例：
  - **键**：契约里的 `field` 带 `input.` 前缀（官方样例 `input.code`、`input.type`）。载荷键是去掉前缀后的部分，即 `{ code, type }`；没有前缀的照原样用。
  - **标签**：用中文的自然说法，按载荷键取 i18n：沿用 `:401-403` 现有的三个键：`question` → `codepuppy.ext.cloudQuestion`、`code` → `codepuppy.ext.cloudCode`、`topic` → `codepuppy.ext.cloudTopic`；新增 `type` →「文档类型」。字典里没有的键，标签显示键名本身。`description` 作为字段下方的说明。
  - **必填**：`required` 字段为空时提交按钮禁用，并显示 ADR-057 的 `DisabledReason`。
  - **可选**：留空就不出现在提交载荷里，平台用自己的默认值（官方样例 `input.type` 的说明「未指定时使用 readme」就是这个语义）。
- **两类现有控件保留，不由契约生成**：
  - **code-review** 的改动 / 文件选择与上传（`:342-350`、`:440-466`）原样保留，它不是文本输入。
  - **office-report** 的 `format` 由目录身份决定（`:397-400`：`cloud:word/excel/powerpoint` → `docx/xlsx/pptx`），照现状作为固定值放进载荷。契约里若出现 `input.format`，不渲染成输入框，以目录身份的值为准。`:477` 的「没有格式就不能提交」不变。
- 想要下拉选择的发布方改用 cloud@1 的 `fields`（`CloudFieldV1` 的 `select`），由已有的 `DescribedForm` 渲染。客户端不按字段名猜控件类型。
- 来源搜索（`plugin-source-results.tsx:30`）从 `createResource` 取出 `refetch`。整体失败（`:50-52`）与单个来源失败（`:53-59`）的提示都带「重试」，重试同一查询。

### 4.7 安装渠道与上游来源正交（`#1935`）

```ts
// shared/package-install-metadata.ts 增（严格解码，未知键仍拒；:16 的键表加上 installChannel）
export type PackageInstallChannel =
  | { kind: "catalog"; catalogId: string }   // 经 /catalog/v2 目录安装
  | { kind: "source"; source: PackageSourceV1 } // 经来源搜索 / 本机目录安装
export type PackageInstallMetadata = {
  commandSource?: …; mcpVersions?: …; linkView?: …   // 现有字段不变
  installChannel?: PackageInstallChannel
}

// shared/plugin-install.ts —— PackageUpdateCheckV1 的未知原因
export type PackageUpdateUnknownReason = "unreachable" | "no-source" | "not-listed"

// main/plugin-sources.ts:58 —— marketplace 条目增稳定插件键
{ id: string; pluginKey: string; displayName: string; description: string; source: … }
// pluginKey = 该 marketplace 清单里插件条目自己的 name（MarketplaceEntry.name，packages/codepuppy-kernel/src/plugin-package.ts:251），不随显示名变化
```

- **写入**：
  - 目录安装提交时（`main/packages-store/catalog.ts:59` `commitCatalogPackage`，经 `main/package-admission.ts:147-155`），在同一事务里写入 `installChannel: { kind: "catalog", catalogId }`。来源安装（`main/install-from-source.ts:222-230`）写入 `{ kind: "source", source }`。
  - **安装元数据按键合并，不整份替换**：`installPackage`（`main/packages-store/packages.ts:186`）把 `input.installMetadata ?? readInstallMetadata(current)` 改成 `{ ...readInstallMetadata(current), ...input.installMetadata }`。`upgradePreservingPreferences`（`:360-372`）经同一个 `installPackage` 写入，所以这一处同时覆盖安装与升级。`mcpVersions` 等调用方没给的键因此保留。
  - 唯一例外：写入的渠道是 `catalog` 时，属于来源检出的 `commandSource`、`linkView` 一并去掉（它们描述的是来源目录，换成目录安装后不再成立）。
- **读出**：
  - `queries.ts:40` 的 `origin` 与 `:54` 的 `source` 都从 `installChannel` 推导：catalog 渠道一律是 `catalog`，不再看 `ownership.curated`。
  - 没有 `installChannel` 的行，读出时再分一次类：manifest 的 `source.kind === "listing"` 视为 catalog 渠道，与 `:40` 现有的 `listing` 判断一致；其余沿用现推导。这是读侧判断，不改写旧行。
  - 上游来源（manifest 的 `source`）另外作为 `upstreamOrigin` 字段只用于展示。
- **更新检查**（`main/package-updates.ts`）：
  - catalog 渠道一律对照目录检查。`catalogVersion`（`main/ext-ipc.ts:739-744`，现在两种情况都返回 `undefined`）改为返回 `{ listed: true; version } | { listed: false } | undefined`。
  - `:70-77` 按返回值分类：目录里没有这个包记 `not-listed`（「目录里已下架」）；目录取不到（`undefined`）才记 `unreachable`。
  - marketplace 来源不再按显示名推出的本地键找候选（`:60`），改按条目的 `pluginKey` 与来源身份比对；改名不影响更新检查。
- **不做**：不迁移旧行（CLAUDE.md 原则 6）。旧行在下次重装或更新时自然写入渠道。

### 4.8 视频可信准备：关联三态，绝不静默发空（`#1775`）

- **核验不放宽**：main 侧 `prepareFiles`（`main/connector-launchers.ts:190-225`）对绑定代际、`declarationSha256`、`recipeSha256`、pins 的逐项核验一字不改。first-party 声明比对仍要求完全相等（`codepuppy-first-party-mcp.ts:183-189`）。

```ts
// packages/core/src/mcp/codepuppy-pinned-files.ts（已接管，ADR-047 L4 清单内）
type Association = "unlisted" | "matched" | "refuted"
// 每个连接（client 实例）一份，随 listed(tools) 推进：
//   unlisted —（listed 且与声明一致）→ matched
//   unlisted —（listed 且不一致）   → refuted   ;  refuted —（同一连接再次 listed 且一致）→ matched
// withCall(input):
//   matched  & preparation 在     ⇒ 按现状签发关联，带 _meta 调用
//   matched  & preparation 缺     ⇒ 拒绝本次调用：McpToolError { code: "trusted_preparation_missing" }
//   unlisted                       ⇒ 先等本连接的首个 tools/list 完成（与调用同一 signal），再按上两行判
//   refuted                        ⇒ 拒绝：McpToolError { code: "trusted_preparation_refuted", tools: string[] }
```

- **状态可恢复**：`refuted` 不再是终态（`:114-117` 现状是一次驳回、永远翻不回来）。同一连接的下一次 `tools/list` 与声明一致时回到 `matched`，例如服务器热更新后。
- **具名失败**：两个拒绝码都以 `McpToolError` 结算到工具卡，并带上对应的人话说明（「视频组件和应用登记的不一致」与「这次调用缺少应用的授权准备」），不进媒体服务，不触发下载。`refuted` 时把与声明不一致的工具名记一行日志，不含参数与路径。
- **先修绑定**（`#1775` 的确定根因，§2.1）：
  - `shared/plugin-mcp-config.ts:135` 判「是否随包」改用与 `:120` 同一个表达式 `(input.provider ?? input.description.provider) === "bundled"`。随包第一方 MCP 不再注入 `CLAUDE_PLUGIN_ROOT` / `CLAUDE_PLUGIN_DATA`，环境摘要与声明相等，`codepuppy-first-party-mcp.ts:95` 的比对成立，`client.ts:422-423` 才会注册固定文件处理器。第三方插件的环境变量不变。
  - **必有的核验项**：对每一个随包第一方 MCP，经真实激活路径（`main/package-mcp-activation.ts:232` 的 `bindPluginMcp`）得到的条目，`declaredFirstPartyBinding`（`packages/core/src/mcp/codepuppy-first-party-mcp.ts:74`）都不为空。新增的随包 MCP 自动纳入，不另列名单。
- **MCP Apps 路径**（`packages/core/src/mcp/index.ts:1636-1645`）：
  - `service.callTool`（`:1644`）改为带上会话与准备：`{ server, name, args, sessionID: owner.sessionID }`，并传第三个参数 `preparation = { callID: appCallID, report: async () => {} }`，经 `:1366-1369` 原样交给连接。
  - `appCallID` 在这同一个闭包里生成：`"mcp-app:" + owner.toolCallID + ":" + randomUUID()`。它只作身份与日志；固定文件的关联令牌仍由 `withCall` 自己生成（`codepuppy-pinned-files.ts:117-142`）。
  - 应用调用没有 Tool.Context，准备进度无处上报，所以 `report` 是空操作；取消仍由 `mcp-app-bridge.ts:77-81` 交下来的 `AbortSignal` 负责。
  - 由此「preparation 缺」只会出现在真正没有准备的调用上，届时照上表拒绝，不发空 `_meta`。
- **不做**：不放宽 `listsDeclaration` 的完全相等比对，不放宽第一方声明的环境摘要比对，不在媒体服务里补关联，不新增接管文件。

### 4.9 自动化：运行记录寻址、费用文案、中文分隔符（`#1951`、`#1965`、`#1592`）

```ts
// shared/automation-types.ts
export type AutomationRunTarget =
  | { kind: "local-session"; engine: "automation"; sessionID: string }
  | { kind: "cloud-job"; jobId: string }   // 结果是目标项目里 runId = jobId 的运行产物 run（codepuppy-cloud-schedules.ts:176-189）
export type AutomationRunRecord = {
  at: number; status: …; durationMs?: number; runDir?: string; summary?: string; reasonCode?: string
  target?: AutomationRunTarget        // 取代 sessionID / enginePurpose；缺席 = 这次没有可打开的结果
}

// renderer/reload-place.ts 增：一次性的路由交接（不是重载恢复），绑定目标服务器
export function handOffRoute(serverKey: string, href: string): void
// restoredHistory()（:9-14）在每次路由挂载时决定起点，依次：
//   1. 有交接且 handOff.serverKey === 挂载时的 server.key ⇒ 用 href；
//   2. 有交接但键不等 ⇒ 丢弃交接（不回跳到那台服务器），落到下一条；
//   3. 本页第一次挂载路由 ⇒ 用重载前的位置（restoredRoute，现状）；之后的挂载不再用它；
//   4. 否则从 "/" 起步。
// 交接与重载位置都是用一次即清。

// renderer/stores/engine-server.tsx 增
primaryKey: Conn.Key            // 用户在浏览的服务器：初值 input.defaultServer（:19-25）；只由 choose 改，自动化引擎的加入与打开不改它
choose(key: Conn.Key): void     // 用户明确选服务器：同时设 primaryKey 与活动服务器；EngineGate「换到 …」（shell/root.tsx:106）改调它
// setActive（:74-75）保留，只给下面「路由定服务器」的规则用

// renderer/features/preview/file-request.ts 改：一次性预览请求，从「工作区文件」放宽到预览来源
export type PreviewRequest = {
  directory: string
  // = PreviewSource 的这两种去掉 workspace（preview-history.ts:11-13；cloudMeta 按 §4.10 放宽）；取走的一方用自己的工作区身份补上
  target:
    | { kind: "WorkspaceFile"; relPath: string }
    | { kind: "RunArtifact"; runId: string; artifactId: string; cloudMeta?: CloudArtifactMeta | ArtifactDescriptor }
}
export function requestPreview(request: PreviewRequest): void
export const pendingPreview: Accessor<PreviewRequest | undefined>
export function takePreview(directory: string | undefined): PreviewRequest["target"] | undefined   // 目录相符才取走，取走即清
// 现有 requestWorkspaceFile / pendingWorkspaceFile / takeWorkspaceFile（:5-20）并入这一组，⌘K 文件结果改调 requestPreview

// renderer/automations/automation-state.ts 增（与 registerAutomationRunOpener 同一写法）
export type RunArtifactOpener = (input: { directory: string; target: Extract<PreviewRequest["target"], { kind: "RunArtifact" }> }) => void
export function registerRunArtifactOpener(opener: RunArtifactOpener): () => void
export function runArtifactOpener(): RunArtifactOpener | undefined

// renderer/automations/cloud-job-result.tsx（新，automations 内部组件）
export function CloudJobResultSheet(props: {
  open: boolean
  onOpenChange: (open: boolean) => void
  directory: string        // 任务的 target.projectDir
  jobId: string            // 同时是该结果 run 的 runId
  title: string            // 任务名 + 运行时间
}): JSX.Element
```

- **写入**：`main/automation-scheduler.ts:322`、`:347` 写 `local-session`。`main/codepuppy-cloud-schedules.ts:203-209` 写 `cloud-job`，不再把作业 id 写进会话字段。旧记录不迁移，缺 `target` 即不可打开（原则 6）。
- **一条规则：路由所指的服务器就是活动服务器**。
  - 切活动服务器会卸载并重挂整个路由（§2.1）。所以凡是要换服务器的导航，都先 `handOffRoute(目标键, href)`，再改活动服务器；重挂后的路由从 `href` 起步。不在旧路由里调 `navigate`，那时它已被卸载。
  - `RouteOutlet`（`root.tsx:185` 起）增加一个 effect，按路由定活动服务器：会话地址用它的 `serverKey`，新对话草稿用草稿的 `server`，首页用 `primaryKey`。这个键在 `server.list` 里、且不等于活动服务器时，`handOffRoute(那个键, 当前地址)` 后 `server.setActive(那个键)`。不在清单里的键照现状交给 `gone` 处理。
  - 交接绑定目标服务器（上面代码块的挂载规则）。目标服务器连不上时，`EngineGate`（`root.tsx:69-121`）不挂路由；用户若点「换到 …」，`choose` 把活动服务器换走，下一次挂载时键不等，交接即丢弃，不会再跳回那台连不上的服务器。用户点「重试」且目标恢复时，交接照常生效。
  - 重载前的位置只给本页第一次路由挂载用。之后因换服务器而重挂，不会再把人送回重载前的那段会话。
  - `renderer/index.tsx:266-269` 的 `sessionId` 只在 `route.serverKey` 等于活动服务器时才给出；不等时说明正在切换，不解析。`:465-469` 的 `gone` 同样只在两者相等、且引导完成后才判定。
- **会话条目的服务器身份与数据源一致**：
  - **不变式**：任何「打开会话」的入口，拼进地址的服务器键都取自**列出或发出这个会话的那个数据源**，不取「当前活动服务器」，也不凭空补 `primaryKey`。由此自动化引擎的会话 id 不会被拼到主引擎的地址上，主引擎的会话也不会被拼到自动化引擎上。
  - **左栏与 ⌘K「对话」**：数据源从「活动服务器」改为 `primaryKey`。`renderer/index.tsx:257-264` 的 `serverInfo` 改用 `primaryKey` 那台的连接，事件与鉴权用 `server.sync(primaryKey)`。`useCodePuppyProjects(serverInfo)` 因此始终列用户在浏览的那台服务器的项目与会话；`shell/app-shell.tsx:154` 的「对话」结果来自同一份 `projects`。这两处的条目一律用 `primaryKey` 打开（`index.tsx:308-327`）。看自动化会话时，左栏照样是用户自己的项目与会话，点任何一条都按上面的规则切回。
  - **首页、新对话、打开项目**：`index.tsx:289-306`、`:329` 用 `primaryKey`。
  - **自动化会话**：只经自动化面板打开，键取点击时读到的自动化连接（见下一条）。
  - **系统通知**：`TurnNotifications`（`root.tsx:131-146`）监听的是活动服务器的同步 store。发通知时记下当时的 `server.key`，`openSession` 改为 `(serverKey, directory, sessionID)`，按这个键打开（`index.tsx:225`、`:316-320`）。
  - **活动胶囊「回到对话」**（`app-shell.tsx:138-143`）：活动条目的来源只有目录与会话 id，没有服务器（`shared/domain-services.ts:16`）。会话在 `projects` 里就用 `primaryKey`；不在（例如归档项目）时，先用 `server.client(primaryKey).session.get(id)` 核实：存在才用 `primaryKey` 打开；不存在而自动化引擎在跑、且它那里有这个会话，就经自动化会话的打开方式打开；两边都没有，才在来源目录开新对话。
  - ⌘K 文件结果与工作区目录照旧跟当前活动服务器走，它们不拼会话地址。
- **打开本机会话**：`AutomationRunOpener`（`automation-state.ts:62-76`）的实现（`root.tsx:195-199`）对 `local-session` 依次做：
  1. `setShellMode("chat")`（`shell/mode.ts:15-19`，唯一写入口）；
  2. 由面板在点击那一刻读到的连接算出键 `ServerConnection.key({ type: "http", http: { url } })`，得到 `href = hrefFor.session(key, sessionID)`；
  3. 键已是活动服务器时直接 `navigate(href)`；否则先 `handOffRoute(key, href)`，再 `server.add(…)`（`add` 会设为活动，不改 `primaryKey`）。

  连接永远在点击时读（`automation-panel.tsx:348-361` 现状），opener 不缓存地址：自动化引擎每次启动换端口（`automation-engine.ts:30-37`），换了端口就是另一个键。鉴权头仍由 main 的 `onBeforeSendHeaders` 补（`main/windows.ts:263-269`），renderer 不持有口令。
- **打开云作业**：
  - 运行行对 `cloud-job` 显示「查看结果」，点开 `CloudJobResultSheet`，挂在自动化面板里，由面板的本地状态持有 `{ directory, jobId }`。外壳是 ADR-057 的 `Sheet`（`renderer/design-system/spatial/surfaces.tsx:9`，右侧）。
  - 内容有两部分：
    - 状态一行：`window.api.cloud.status(jobId)`（`preload/index.ts:427`），用 `StatusIndicator` 显示；
    - 交付清单：与 §4.10 的 run 读取同一个实现，`runId = jobId`。也就是本地 manifest 并上云清单，按 `deriveCards` 合并，云清单失败可重试。
  - **「打开」的登记点是始终挂着的 `Window`**（`renderer/index.tsx:237` 起），不是首页右栏：`ChatMain`（`:459-533`）里是互斥的 `<Switch>`（`:471-531`），从一段会话进入自动化时 `HomeRightPanel`（`codepuppy-ui/CodePuppyHome.tsx:182`）根本没挂。`Window` 用 `registerRunArtifactOpener` 登记，写法与 ⌘K 文件结果的 `openFile`（`index.tsx:369-373`）相同：
    1. `requestPreview({ directory, target })`，`target` 就是这张交付卡的产物来源（`runId = jobId`，云端独有的项带清单描述符，§4.10）；
    2. `setShellMode("chat")`；
    3. 当前工作区目录已是 `directory` 时到此为止；否则 `startChat(directory)`，它用 `primaryKey`。
  - 请求由绑定到同一 `directory` 的右栏挂上后取走：首页右栏（`codepuppy-ui/home-right-panel.tsx:35-39` 现有的那段，见到本目录的请求先展开右栏）与会话工作区（`codepuppy-session-workspace.tsx:138`、`session-workspace-shell.tsx:718`）。取走的一方补上自己的工作区身份，交给本页的 `PreviewStore.open`。取走即清，换目录不会让别的项目的预览打开它；目录先变、右栏后挂也不丢，因为请求等的是目录相符的那一个。
  - 因为登记点始终在，只要这个 `jobId` 有交付项，每一项都显示「打开」。
  - 「用其他应用打开」走现有的 `runArtifacts.openExternal`。运行行原有的「打开文件夹」（`automation-panel.tsx:835-836`）保留。
- **费用文案**：`automation-panel.tsx:416`、`:792` 按任务的 `execution` 选文案，`local` 用 `codepuppy.auto.platformCost`，`cloud` 用 `zh.ts:351-355` 已有的云端键；全局提示行在两种任务都有时两句都显示。
- **分隔符**：`shared/automation-nl.ts:66` 的 `stripPrompt` 字符集补全角的「，」「；」「：」，与已有的「。」「、」并列。

### 4.10 交付集合：本机写成 ∪ 运行产物 ∪ 云清单（`#1922`、`#1967`、`#1968`、`#1971`）

```ts
// renderer/features/preview/turn-deliveries.ts（新，features/preview 内部纯核 + 资源）
export type DeliveryEntry =
  | { origin: "local-write"; path: string; name: string; writtenAt: number; sessionID: string; partID: string; checked: boolean } // checked 见下文「已检查」
  | { origin: "run"; runId: string; card: ArtifactCard }          // deriveCards 的结果，含 cloud-only
export type CloudListState = { status: "ok" } | { status: "failed"; message: string; retry: () => void }
export type TurnDeliveries = {
  local: { status: "ok"; entries: readonly DeliveryEntry[] } | { status: "failed"; message: string }
  runs: ReadonlyArray<{ runId: string; entries: readonly DeliveryEntry[]; localFailure?: string; cloud: CloudListState }>
}
```

- **本机写成**：「本次对话」范围接上 `readLocalArtifacts`（`local-artifacts.ts:127-148`）。刷新触发器用 `localArtifactsRevision`（`:154-178`），数据仍读全量（不把分页窗口当数据源，沿用该模块的约定）。
  - `.document-output` 下的自检图在提取器里已经排除，本设计不改这条规则。
  - 「项目全部」范围不扫会话（成本不可控），只列运行产物，与现状一致。
- **「已检查」只认核实过的成功检查**（`checked`）：
  - 文档工具的元数据补一位结局：`documentMetadata`（`packages/util/src/codepuppy-document.ts:167-170`）写入 `codepuppyDocument.outcome: "rendered" | "failed" | "pending"`，取自 `RenderResult.status`；`documentArtifactFromMetadata`（`:163-166`）旁边增加读它的函数。`schemaVersion` 仍为 1，`outcome` 缺席按「未检查」读。
  - `scanLocalArtifacts`（`local-artifacts.ts:84-110`）给每个本机写成的条目带上它最后一次文档工具回执：`outcome` 与 `artifactSha256`。之后同一路径若又被 `write`、`patch` 写过，回执作废。
  - 当前内容的摘要由 main 算：新增 `window.api.workspaceFile.digest(directory, relPaths)` → `Array<{ ok: true; sha256: string } | { ok: false; code: FileViewerRefusal }>`，路径证明与 `workspace-file-stat` 同一个 `resolveWorkspaceFile`，只读、流式计算。
  - `checked === true` 当且仅当：回执 `outcome === "rendered"`，且 `artifactSha256` 等于当前摘要。其余一律 `false`，卡片显示「未经结构检查」（§4.13）。只有回执、没有成功结局，或文件之后被改过，都不算已检查。
- **时间线不把自检截图当交付**：回合尾部挂媒体行的循环（`timeline-model.ts:1324` 起的 `pushToolTrailing`，媒体行在 `:1354-1366`）跳过两类附件：所在工具的 `documentStage === "inspect"`（`cards/tool-card-model.ts:125`），或附件路径落在 `.document-output`（`DOCUMENT_WORK_DIR`）下。同一回合若有本机写成的交付件，挂一张本地交付卡（`DeliveryEntry` 的 `local-write`），点开与「本次产出」同一个 `PreviewSource`。
- **云清单**：
  - `loadRun`（`files-panel.tsx:233-239`）对**每个** run 都拉云清单，不再以本地清单为空作为条件；合并仍用 `deriveCards`（本地优先、id 去重）。下完一件后，同一任务的兄弟云产物不会消失（`#1968`）。
  - 云清单拉取失败（含 `{ error }` 结果与异常），本地卡片照常列出，run 组内显示 `InlineNotice`「云端产出暂时取不到」并带重试（`#1971`）；不再显示「还没有产出文件」。
  - `localFailure` 指该 run 的本地清单读不出，即现状 `RunGroup.failure`。这种情况下云清单仍然照拉照列，两个失败分开提示。
  - 空态只在本地与云**都成功且都为空**时出现。
- **未落盘重下**（`#1967`）：
  - `artifactSource` 对 `missing` 卡也附上清单描述符：`PreviewSource.RunArtifact` 的 `cloudMeta` 放宽为 `CloudArtifactMeta | ArtifactDescriptor`，两者都是 `downloadArtifact` 已接受的形状（`preload/types.ts`）。
  - `resolveArtifact` 的 missing 分支（`preview-pane.tsx:189`）返回 `descriptor`，`CloudArtifactDelivery`（`:353-354`）优先用它，不再退化为 `{ id }`。
- **入口一致**：回答正文链接、时间线文件卡与「本次产出」打开的是同一个 `PreviewSource`。本机写成的文件开成 `WorkspaceFile`，运行产物开成 `RunArtifact`。

### 4.11 单一预览权威：首页、正文链接、生图卡、刷新、加载态（`#1933`、`#1921`、`#1938`、`#1936`）

「在预览里打开一个工作区文件」是一个动作，各接口按自己的命名惯例各有一个名字，全部落到同一个 `SessionRailApi.openFileViewer`（外层，`session-workspace-shell.tsx:771`）：组件属性叫 `onOpenWorkspaceFile(relPath)`（`RichMarkdown`，与现有 `onSeekMedia` 同一惯例）；时间线意图叫 `openWorkspaceFile({ path })`（`TimelineIntents`，与现有 `openFile`、`openSession` 同一惯例）。`openFile` 仍只表示「跳到审查页签」，不复用。

- **首页**（`#1933`）：
  - `HomeRightPanel` 改挂 `SessionRightRail`，与会话页同一个组件。`SessionRightRail` 的 `review` 属性改为可选（`features/preview/session-right-rail.tsx:14`），缺席时不出审查页签；首页不传。
  - `PreviewStore` 由首页按项目身份持有，换项目就 `reset`。首页右栏不登记任何打开函数：⌘K 文件结果与 §4.9 的云作业交付项都经一次性预览请求（`features/preview/file-request.ts` 的 `requestPreview`）投递，首页右栏见到本目录的请求先展开，再由右栏取走、`preview.open(…)`。
  - 旧的 `WorkspaceRightPanel`、`HomeRailFiles` 以及二者与新页签之间的双向同步退役（`session-workspace-shell.tsx:646-667` 的面板↔页签 effect 只剩会话页内部这一处）。
  - ⌘K 文件结果仍由 `Window` 发请求（`index.tsx:369-373`），首页取走后改为 `preview.open({ kind: "WorkspaceFile", … })`，不再交给 `HomeRailFiles`。
- **会话页右栏用外层的右栏对象**：`SessionPreviewRail`（`session-workspace-shell.tsx:634` 起，渲染在 `:840`）增加属性 `rail: SessionRailApi`，由外层传入 `:758-781` 那个会开预览的对象，面板渲染（`:693-694` 的 `rendererFor(kind)?.(rail)`）改用它，不再用 `:643` 的 `state.rail`。旧查看器的 `fileViewerTarget`（`:90`、`:347`、`:452-456`）及其读方随之删除。这样审查卡「查看整份文件」等入口都进预览。
- **正文链接**（`#1921`）：
  - `RichMarkdown` 增加属性 `links?: { directory: string; onOpenWorkspaceFile(relPath: string): void }`。点击处理（`rich-markdown.tsx:123-128`）判定顺序固定：
    1. `[data-seek]` 时间点，现状；
    2. `a.external-link`（http/https）交给全局拦截（`index.tsx:179-185`），现状；
    3. `mailto:` 交给 main 外开；
    4. 纯锚点（`href` 以 `#` 开头）：`preventDefault`，不当文件处理，不导航；
    5. 其余 `href` 一律 `preventDefault`，**没有 `links` 也照样阻止**。规范化依次是：去掉 `?`、`#` 之后的部分；`file://` 取 URL 的路径；`decodeURIComponent`，解码失败即解析失败；去掉开头的 `./`。之后交给 `reviewPathOf(path, links.directory)`（`timeline-model.ts:1084-1096`），它同时接受相对路径与工作区内的绝对路径，并拒绝越出工作区。成功就 `links.onOpenWorkspaceFile(relPath)`；
    6. 解析失败或没有 `links` 时不导航，在链接旁显示一次性提示「这个链接指向的文件不在当前项目里」。
  - 时间线与 `RichSnapshotPreview`（`preview-pane.tsx:497-504`）都传 `links`。快照预览来源带工作区时，`onOpenWorkspaceFile` = `store.open({ kind: "WorkspaceFile", workspace, relPath })`；不带时不传 `links`，第 5 步仍然阻止导航。
  - 不再让任何链接在窗口内导航。`main/windows.ts:257-261` 的放行规则不改，由 renderer 侧兜住（§10 R12）。
- **生图卡**：
  - 「查看大图」（`cloud-image-card.tsx:490` → `focus`，`:241-251`）对工作区生成路径改调 `intents.openWorkspaceFile?.({ path: rel })`，不再调 `intents.openFile`（那是审查页签，`session-timeline.tsx:326-336`）。时间线把它接到外层右栏的 `openFileViewer(reviewPathOf(…))`，与 `:315-319` 的媒体分支同一写法。运行产物分支照旧 `focusArtifact`。
  - 「用『预览』打开」（`:272-284`、`:496`）保留，仍外开。
- **文件列表刷新**（`#1938`）：`WorkspaceFiles` 有两条刷新来源。
  - 订阅 `sync.on` 的 `file.watcher.updated`（`engine-events.ts:95-97`、`:199`）；
  - 订阅会话导出回执。main 侧（`main/session-inspector-ipc.ts`）：
    - `chooseSavePath` 改为同时接收会话目录，保存框的 `defaultPath = path.join(ref.directory, defaultName)`（`:167-168`）；用户仍可另选位置。
    - 写成后，main 用 `realpathSync` 取实际路径与工作区路径，`path.relative` 不以 `..` 开头且不是绝对路径时，回执 `{ ok: true; savedTo; savedInWorkspace?: { relPath } }` 带上 `savedInWorkspace`。
    - renderer 只在有 `savedInWorkspace` 时广播 `{ directory, relPath }` 窗口事件，renderer 不自己比较路径。
  - 刷新只重读受影响的**当前目录**，保留路径、滚动和选中（以节点路径为键）。同一帧里的多个事件合并成一次重读。
- **原生载体单一实现与加载态**（`#1936`）：

  ```ts
  // shared/file-viewer.ts —— RailPreviewStatus（ok 分支）增
  load: "loading" | "ready" | "failed"   // main 由 did-finish-load / did-fail-load 维护
  loadFailure?: { code: number; description: string }
  // RailPreviewOfficeOutcome 的 rendered 分支增
  | { status: "rendered"; detail: string; missing?: string[] }   // 宿主页上报的缺失能力名（§4.12），每项与 code 同样截到 64 字符
  ```

  - 工作区文件与产物的原生载体合成一个组件：`renderer/features/preview/native-document.tsx`（新）。它负责打开、加载态、Office 结局，以及 §4.12 的双引擎切换。`ArtifactRailPreview`（`preview-pane.tsx:285-351`）与 `OverlayRegion`（`file-viewer-view.tsx:371`）都改为调用它。
  - `load === "loading"` 时，`NativeSlot` 上方叠加 `Skeleton`，原生视图在 `ready` 后才由协调器显示。`failed` 时显示 `InlineNotice`，带具体原因与重试。
  - **推送取代轮询**：main 发 `rail-preview-status-changed { previewId }`，renderer 收到后读一次状态，取代 250 ms 轮询。main 在四处发：`did-finish-load`、`did-fail-load`、Office 结局落定、`recordBlocked` 记下一条新路径时（`rail-preview-host.ts:192-195`）。
  - **Office 结局由宿主主动告知**：宿主页没有 preload（`rail-preview-host.ts` 的视图刻意不挂），所以复用现有的读通道。宿主页在写 `window.__codepuppyOfficeOutcome` 的同处（`src/office-preview/index.ts:27-34`）再挂一个 `window.__codepuppyOfficeSettled: Promise<OfficeHostOutcome>`，结局落定时兑现。main 在 `did-finish-load` 后 `await executeJavaScript("window.__codepuppyOfficeSettled", false)` 一次，兑现后照 `refreshOfficeOutcome`（`:644-666`）的同一套形状校验写入 `record.office`，再推送。视图销毁时这次等待随之失败，记录保持 `pending`。不设计时器。
  - **提取内容按需计算**：`file-viewer-state.ts:220` 不再在结构门通过时立刻算 `officeViewerContentOf`。只有右栏真的退回文字视图（`carrier: "text"`，或版式画布的结局是 `failed`）时才算一次。

### 4.12 PPTX 双引擎预览（`#1964`、`#1977`、231 页；owner 裁决 2026-12-06）

**原生基线**（隔离宿主内，未装 LibreOffice 或超大文件时使用）：

- **图表能力**：新增依赖 `@file-viewer/capability-pptx-charts@3.0.0`，与现钉的 `@file-viewer/pptx@3.0.0` 同版，两者必须一起升级（`scripts/build-office-preview.ts` 自检两者版本相等，不等即构建失败）。
  - `renderPptx`（`src/office-preview/index.ts:63-80`）在 `PptxViewer.open` 之前调用 `registerPptxChartLibraryLoader`（`@file-viewer/pptx` `dist/index.d.ts:5`）注册加载器，`billboard.js` 与 `d3-format` 打进 `app.js` 的离线 chunk。
  - CSP 不放宽：`OFFICE_PREVIEW_CSP`（`shared/office-preview.ts:51-65`）已有 `style-src 'unsafe-inline' 'self'`、`script-src 'self'`。
- **字符引用**：`build-office-preview.ts` 复制 `pptx.worker.js` 时做一次 L1 构建期改写，范围只限 `out/` 里的副本。
  - 把项目符号函数默认分支的 `"&#"+<id>.charCodeAt(0)+";"` 改成先把属性值里的 XML 数字字符引用（`&#x…;` 与 `&#…;`）以及五个预定义实体解码，再取 `codePointAt(0)`。
  - 锚点按正则匹配，必须**恰好命中一次**，否则构建失败。依赖升级时会响亮地暴露出来。
  - 磁盘上的依赖不改，不走根 `package.json` 的 `patchedDependencies`（那是上游文件）。
- **结局如实**：`OfficeHostOutcome` 的 `rendered` 分支增加两个字段：
  - `charts: "pending" | "settled"`：每个图表占位要么已经画出，要么带有 `data-file-viewer-missing-capability`，即为 settled。遍历包括 viewer 的 Shadow DOM，由 `MutationObserver` 驱动，不设计时器；
  - `missing: string[]`：缺失的能力名。

  宿主在 `settled` 后定稿。`missing` 非空时，右栏显示 `InlineNotice`「这份演示的部分内容无法在预览中显示」，配「快速查看」与「用其他应用打开」两个现有动作。
- **条目数上限**：删除 `OOXML_LIMITS.maxEntries` 这一单独的拒绝条件（`shared/ooxml.ts:10`、`:537-538`）。条目数已受 `maxCompressedBytes` 下的中央目录字节约束，解压成本受 `maxUncompressedBytes`、`maxEntryUncompressedBytes`、`maxCompressionRatio`、`maxInflateMilliseconds` 约束。
- **大文件的内容类型表**：
  - `maxContentTypesBytes` 从 256 KiB 提到 2 MiB（`shared/ooxml.ts:13`）。几百张幻灯片的 `[Content_Types].xml` 每页都有覆盖项，256 KiB 不够；这一项仍受上面那几条总量约束。
  - `parseContentTypeOverrides`（`:724-753`）的重名检查改用小写部件名的 `Set`（`:746` 现在逐个比较）。判定规则不变，只是线性。
  - 其余上限不变。

**高保真通道**（LibreOffice 就绪时）：

```ts
// shared/office-preview.ts 增
export type OfficePreviewTarget =
  | { kind: "workspace"; directory: string; relPath: string }
  | { kind: "artifact"; directory: string; runId: string; artifactId: string }
export type PptxPreviewPlan =
  | { engine: "native"; reason: "runtime-not-ready" | "huge-deck" }
  | { engine: "pdf"; cached: boolean; slides: number }
export type HighFidelityOpenResult =
  | { ok: true; previewId: string }                      // kind "pdf" 的暂存视图，已就绪、隐藏，等待认领
  | { ok: false; code: "conversion-failed" | "source-changed" | "runtime-not-ready" | "invalid"; detail?: string }
export const HUGE_DECK_SLIDES = 200   // owner 2026-12-06 原话所给的界线：「huge decks (e.g. 200+ pages)」

// preload：window.api.railPreview
plan(target: OfficePreviewTarget): Promise<PptxPreviewPlan>
openHighFidelity(target: OfficePreviewTarget, bounds: RailPreviewBounds): Promise<HighFidelityOpenResult>
```

- **计划（main，零成本）**：
  - `runtimes-ipc.ts:59-86` 的 `libreoffice().state !== "ready"` 时返回 `native/runtime-not-ready`。「已下载未解压」也算未就绪，不触发任何下载或解压。
  - 幻灯片数由 main 的 OOXML 结构门从中央目录数 `ppt/slides/slideN.xml` 得出，`≥ HUGE_DECK_SLIDES` 时返回 `native/huge-deck`。
  - 其余情况返回 `pdf`，`cached` 取自缓存查询。
- **转换（ext，围栏内）**：
  - ext 注册插件 RPC `codepuppy.document-preview`，方法 `convertPdf({ sourcePath, sourceSha256, python, soffice })`，沿用 `context.rpc.register` 与 `tool-policy-client.ts` 的调用方式。`python`、`soffice` 由 main 按它回答文档 `environment` 请求的同一套来源给出（`main/document-host.ts:87`、`:104-117` 的 `resources()` 与 `renderState`，桥接在 `main/document-host-bridge.ts:124`；LibreOffice 就绪判据仍是 `runtimes-ipc.ts:59-86`）。
  - **不走 `host.environment(caller)`**：那条路要一个会话的 Location，并要求工作根等于该 Location 的 `.document-output`（`document-render.ts:211-215`），预览没有调用方会话。转换在 `documentRuntimeRoot/jobs/preview-<uuid>`（即 main 布局里的 `documentJobs`，`main/user-data-layout.ts:52`）里建作业目录，与现有渲染的 profile 根同一个父目录（`document-render.ts:343`）。
  - 源文件只读：`render.json` 写源文件的绝对路径与 `sourceSha256`，`render_document.py` 先核对摘要再复制快照（`:303-308` 现状），之后只读快照。
  - 执行复用 `runDocumentPython`（`document-process.ts:9-21`）的 `render` 操作，仍在围栏子进程里，`render.json` 增加 `purpose: "preview"`。`render_document.py` 据此在 PDF 生成后就返回，跳过模板对照与逐页栅格化，返回 `{ status: "converted", pdfPath, pdfSha256 }`。
  - 超时沿用 `document-render.ts:175` 的现值，不另设新值。
  - main 校验 `pdfPath` 经 `realpath` 后在这次的作业目录之内、以 `%PDF-` 开头、sha256 与回执相同，校验方式照抄 `main/document-runtime.ts:105-109`。校验通过后复制进缓存，再删掉这个作业目录；校验不过也删。
- **缓存（main）**：
  - 位置是 `USER_DATA_LAYOUT.cache` 下新增的 `officePreview: "cache/office-preview"`（`main/user-data-layout.ts:4`、`:46`），属 ADR-052 的可重建层。
  - 文件名为 `<sourceSha256>.<libreofficePinSha256>.pdf`。钉版的 `id` 含 `/`（`resources/pinned-files.json:515`），所以用钉版的 `sha256`；它已经在就绪判据里（`runtimes-ipc.ts:63-77` 的 `pinSha256`）。先写临时文件，再原子改名。
  - 命中时 `openHighFidelity` 直接以 `pdf` 载体打开，不调用 ext。
  - 不设条数或容量上限，清理走现有的缓存与数据清理入口（§10 R18）。
- **暂存视图与原子换手**（main，`rail-preview-host.ts`）：
  - 现有打开入口每个发起 renderer 只留一个预览，开新的先关旧的（`:488`）。高保真不能走它，否则 PDF 一开，读者正看着的原生预览就没了。
  - 新增内部入口 `stageRailPreview(sender, { root, relPath, kind: "pdf" })`：建一个**隐藏**的暂存视图，不关当前预览。`root` 是 `cache/office-preview`，`relPath` 是缓存文件名，圈禁、预算、会话加固与现有打开同一套。每个 sender 至多一个暂存视图，再暂存时先销毁上一个暂存。
  - 暂存视图 `did-finish-load` 后转为就绪，推送 `rail-preview-status-changed`。`openHighFidelity` 在就绪后才返回 `{ ok: true, previewId }`。
  - 认领（`NativeSlot` 的 `targetId` 换到这个 `previewId`）在 main 里一步完成：暂存视图成为这个 sender 的当前预览，之后关掉原来的原生预览（`closeRecord(…, "replaced")`）。显隐仍只由协调器决定（ADR-058 决定 3）。
  - 转换失败、暂存视图 `did-fail-load`、源文件已变或被取消时，销毁暂存视图，当前预览不动。
  - 打开代数（`:449-454`）同样作用于暂存：发起暂存之后同一 renderer 若已开了别的预览或关了预览，这次暂存作废。
- **渐进切换**（`native-document.tsx` 内）：
  - `plan` 为 `pdf/cached` 时只开 PDF，没有原生这一步。
  - 为 `pdf/未缓存` 时先开原生载体，同时后台 `openHighFidelity`（转换 → 缓存 → 暂存 → 就绪）；就绪后认领换手。切换前读者一直看着原生预览。
  - 转换失败时保留原生预览，不报错卡，只记日志。只有原生结局 `missing` 非空时才显示上面的提示，提示里不提 LibreOffice。
  - 预览被关闭或替换时，以 `AbortSignal` 取消在途转换，并销毁暂存视图。
- **只做 PPTX**：docx 与 xlsx 不走本通道（裁决只覆盖 PPTX）。

### 4.13 办公交付结构检查与两处细节（`#1962`、`#1937`、`#1972`）

- **OPC 关系完整性**（`#1962`）：
  - 唯一权威是 `render_document.py`，即文档工具 `codepuppy_document` 的校验链。`kind == "pptx"` 时，在现有的部件检查（`:312-316`）之后补下列检查。「存在」一律指解析出的目标路径在 `archive.namelist()` 里，不只是 rels 里写了一行：
    1. `ppt/presentation.xml` 的 `sldIdLst` 里每一张幻灯片，经 `ppt/_rels/presentation.xml.rels` 解析出的目标都存在；
    2. `presentation.xml.rels` 至少引用一个 `slideMaster`，每个被引用的母版都存在；
    3. 每张幻灯片的 rels 引用一个 `slideLayout`，解析出的版式存在；
    4. 每个版式的 rels 引用一个 `slideMaster`，每个母版的 rels 引用一个 `theme`，解析出的目标都存在。
  - 相对目标按 OPC 规则相对所在部件的目录解析；`TargetMode="External"` 的关系不参与这几条。
  - 任一条不满足时，以 `RenderFailure('structure', '<缺少什么>')` 失败；ext 的 `RenderResult.failed.code` 增加 `structure`。模型据此当场修好，再交付。
  - 经 `write`、`patch` 写成的办公文件，在交付卡上如实显示「未经结构检查」（§4.10 的 `checked: false`）。shell 写成的文件不在本机写成的识别范围内（DESIGN-local-session-artifacts §4.1 的三条来源），只在「全部」里可见，本设计不扩大这个范围（留档）。两种情况都不拦截，也不另写一份 TS 检查（K2）。
  - 随包的办公技能里要求经文档工具交付的那一段已有，本设计不改技能。
- **i18n 模板**（`#1937`）：`zh.ts:1180` 与 `en.ts:1200` 改为 `{{reason}}`。字典的唯一占位文法是 `{{name}}`（`i18n/index.ts:167`），字典值里出现不属于 `{{ }}` 的 `{identifier}` 一律判为错误，由现有的 i18n 字典检查执行（同一测试族，不新开门）。
- **分页截图滚动条**（`#1972`）：`document-chromium.ts` 在分页分支第一次 `capturePage` 之前调用一次 `contents.insertCSS("html{scrollbar-width:none}::-webkit-scrollbar{display:none}")`。只作用于这个离屏捕获页面，不影响用户可见的预览。

### 4.14 Excel：透视重建时按值身份重映射切片器；排序后重算筛选隐藏（`#1952`）

- **先合并缓存**：`prepare_save`（`codepuppy_office/excel.py:79-101`）第一步调用 `share_caches(workbook)`（`excel_mcp/operations/slicer_pivot.py:211-218`）。openpyxl 每个工作表各读一份缓存，合并之后，同一 `cacheId` 的透视与切片器指向同一个缓存对象。
- **以缓存为单位，一次完成**：要重建的透视按 `cacheId` 分组，每组是一个事务。新函数 `rebuild_cache_group(workbook, group, change, limits, results)` 放在 `slicer_pivot.py`，取代 `_rebuild_all`（`:191-196`）的函数体。`prepare_save` 与切片器路径的 `_apply`（`:182-189`）都调它，映射规则只有这一份：
  1. **记一次**：重建前，记下引用这个 `cacheId` 的每个切片器缓存的选择，以及组内每个透视字段的隐藏项，按 `(字段名, 值身份)` 记。值身份按 `pivot_fields.sort_key`（`pivot_fields.py:78-80`）判等，文本不分大小写，与 Excel 一致；`item_text` 只用于诊断里的显示。
  2. **建一次**：组内透视各自 `pivot_rebuild.rebuild`（`pivot_rebuild.py:35-49`），共用第一个的缓存（`_rebuild_all` 现有写法）。之后对每个带切片器的字段依次调 `ensure_items`（`:45-60`）补齐共享项，用 `slicer_order`（`:71-82`）定顺序、`empty_items`（`:84-103`）定空项。这三条与新建切片器时同一套规则（`slicers.py:102`、`:207`）。
  3. **映射一次**：按值身份把记下的选择映射到新下标，写回组内**全部**透视字段的 `item.h` 与**全部**切片器缓存的 items。旧选择中有值在新缓存里已不存在时，该值从选择中移除，在编辑结果的 `diagnostics` 里记一条 `slicer-item-removed`，带字段名与值。
  4. **一起提交**：组内全部透视与切片器缓存一起生效；任一步失败，组内全部透视回滚单元格与对象（`excel.py:93-97` 的现有写法扩到整组），每个透视各记一条 `pivot-not-rebuilt`。
- **不能重建的组**：组内任一透视 `!can_rebuild`（`pivot_rebuild.py:32`）时，整组不重建，在共享缓存上设 `refreshOnLoad = True`，与 `_apply` 现有处理一致，请 Excel 打开时刷新。`prepare_save` 不再像 `excel.py:89` 那样抛错；诊断仍记 `pivot-not-rebuilt`，`detail` 写明将由 Excel 打开时刷新。
- **排序后重算筛选隐藏**：`sort_range`（`excel_mcp/operations/sorting.py:46-61`）写完行之后，对与排序区域相交的已筛选区域（工作表的 `auto_filter`，或带 `autoFilter` 的表格），重算这些行的隐藏状态。
  - 判定与写入筛选时同一个：先把该区域的数据行设为显示，再用 `hide_failing_rows`（`filters.py:68-72`）按条件隐藏。
  - 条件从已存的 `filterColumn` 读出。读出函数放在 `column_filter`（`filter_criteria.py:40`）旁边，是「请求里的条件」与「文件里存的条件」之间唯一的转换点。
  - 读不出的条件（例如 Excel 自己写的、本服务不认识的筛选）：该区域改为让每行的隐藏标记随行一起搬（`save_cells` 一并保存 `row_dimensions[row].hidden`），不重算。
- **表格切片器**（`slicer_table`）以行可见性为准、不涉及缓存下标；排序后由上一条重算行可见性，不另做。
- **结果**：排序后切片器仍选中 Q2、Q4，透视合计 15,000 不变，保存后重开一致（`#1952` 的期望）。已筛选的区域排序后，显示的仍是符合条件的行。

### 4.15 审查行内评论（`#1958`；owner 裁决 2026-12-06）

```ts
// renderer/stores/session-review-comments.ts（新，session 级；ADR-056 决定 4）
export type ReviewLineComment = {
  id: string                                  // 客户端生成，稳定
  revision: number                            // 每次 update 加一；发送按 (id, revision) 认领
  file: string                                // 工作区相对 POSIX 路径（审查卡的 file）
  side: "new" | "old"                         // add/context 行 = new，del 行 = old；拆分视图按所在列
  line: number                                // 对应侧的行号（ReviewLine.newLine / oldLine）
  kind: "add" | "del" | "context"
  snippet: string                             // 该行文本快照，原样（ReviewLine.text）
  hunk?: string                               // 所在改动块的 unified diff 片段快照（从当时的 patch 中截取）
  source: {
    turnMessageID: string                     // 当时审查面展示的那个回合：summary.diffs 所在的用户消息 id
    diffFingerprint: string                   // 当时该文件 patch 文本的 sha256（ReviewFileChange.patch）
  }
  note: string                                // 用户写的评论，非空
  createdAt: number
}
export type CommentClaim = ReadonlyArray<{ id: string; revision: number }>
export interface SessionReviewComments {
  list(sessionKey: string): readonly ReviewLineComment[]
  add(sessionKey: string, comment: Omit<ReviewLineComment, "id" | "revision" | "createdAt">): ReviewLineComment
  update(sessionKey: string, id: string, note: string): void
  remove(sessionKey: string, id: string): void
  /** 发送时拍下的认领快照。 */
  claim(sessionKey: string): CommentClaim
  /** 发送成功后只清掉快照里 (id, revision) 都还对得上的；发送期间被改过或新加的保留。发送失败不调用。 */
  consume(sessionKey: string, claim: CommentClaim): void
}
// sessionKey = 会话身份三元组键：identityKey（codepuppy-ui/session-workspace/session-workspace-core.ts:71），与草稿暂存同一个键

// renderer/codepuppy-ui/session-rail/review/review-turn-diffs.ts 增
export function latestReviewTurnOf(messages: readonly unknown[] | undefined): { messageID: string; diffs: readonly unknown[] } | undefined
// turnDiffsOf（:22-35）改为委托它、只取 diffs，三个现有调用方（review-panel.tsx:35、session-rail-files.tsx:60、
// codepuppy-session-workspace.tsx:158）不变；回合选择规则只有这一份
```

- **存放**：
  - 与草稿暂存（`renderer/stores/session-drafts.ts`）同级，单独一个 store，不塞进 `ComposerDraftSnapshot`。草稿暂存有 LRU 容量，而评论是用户写下的内容，**不设条数或容量上限**。
  - 切换页签、离开对话、重挂工作区都不丢。应用重启后不保留，与草稿一致。
- **锚点与过期**：
  - 评论记下它评的是哪一版：`source.turnMessageID` 与 `source.diffFingerprint`，外加 `snippet`、`hunk` 两份快照。
  - 审查面当前展示的回合与指纹都对得上时，评论常驻在那一行下方。
  - 任一项对不上（之后又有新回合，或该文件的改动变了），评论就是**过期**的：不删、不丢，审查面里不再挂到行上（那一行可能已经不在原处）；上下文条上的标签加「旧版本」标记。
  - 过期评论照常随发送带上，序列化时标出 `outdated`（见下），模型据快照理解用户当时看到的内容。
- **行内编辑**：
  - 生产挂载接上 `onLineComment`（`codepuppy-session-workspace.tsx:218-219`）。
  - 统一视图：点「+」（`review-panel-view.tsx:106-111`）时在该行下方展开行内编辑器（ADR-057 的 `Textarea`）：⌘/Ctrl+Enter 确认，Esc 取消，空内容不能确认。已确认的评论在行下方常驻显示，可编辑、可删除。同一行可以有多条评论。
  - 拆分视图：`SplitCell` / `SplitRun`（`:120-150`）补上同一个「+」入口与评论挂载行，`side` 取所在列（左 `old`、右 `new`）；空白格没有入口。
- **从标签跳回那一行**：
  - `focusTarget`（`review-panel-view.tsx:42`）从 `{ file }` 放宽为 `{ file; side?: "old" | "new"; line?: number }`。
  - 带 `line` 时，审查面展开该文件卡，展开包含该行的折叠段（`:262-281` 的现有展开），滚到该行并聚焦。
  - 评论过期时只定位到文件卡。
- **输入框上下文条**：
  - 位置：输入框附件条处（`codepuppy-composer.tsx:2106` 的 `ComposerAttachmentStrip`），与评论同步显示可移除标签，复用 `AttachmentChip`（`design-system/rich/composer.tsx:59`），文字为 `file.ts:42 · "<note 前 24 个字>"`。
  - `AttachmentChip` 增加可选 `onSelect?: () => void`：有它时标签主体是一个按钮，键盘可达。这是 ADR-057 组件库里的增量，不是新组件。
  - 点叉等于 `remove`，点标签本身选中审查页签并按上一条跳到那一行。
- **发送**（全部在 `codepuppy-composer.tsx` 的 `submit` 里）：
  - **可发送**：`submit`（`:1805`）与 `canSend`（`:1286`）把「本会话有评论」与「正文非空」并列为可发送的内容。只有评论、正文为空也能发。
  - **一次拍下**：在 `submit` 拍档位快照的同一处（`:1882-1887`），同时取 `claim = comments.claim(key)` 与它对应的评论，后面的序列化、审核与清除都只用这份快照。
  - **审核**：`moderation.check`（`:1917`）的入参是正文加评论块，与真正发出去的文字一致。
  - **拼装**：`buildPromptRequest` 的 `extraParts`（`:1888-1890`）末尾追加**一个**非 synthetic 文本 part，经 `toPrompt` 拼在用户正文之后，不影响提及的位置。
  - **清除**：`promptAsync`（`:2033-2035`）成功后 `consume(key, claim)`；失败或中断时不调用，评论保留，可以再发。
  - 斜杠命令发送不带评论。
- **序列化格式**固定如下（`outdated` 只在过期时出现）：

  ```text
  <review-comments>
  - path/to/file.ts:42 (new, add, outdated)
    > the line text
    hunk:
    ```diff
    @@ -40,3 +40,4 @@
    …
    ```
    note: 用户写的评论
  </review-comments>
  ```

  `hunk` 缺失时省略整个 `hunk:` 段；行文本中的反引号围栏按 Markdown 规则加长围栏，不转义内容。
- **不做**：不新增后端协议，不写进引擎，不建评论线程或回复。

### 4.16 接缝图

「开口」指本设计决定新增或改变的可调用面；其余都是消费方可以合法调用的既有符号。路径省略 `packages/ui-mac/src/` 时写作 `main/…`、`renderer/…`、`shared/…`、`preload/…`；renderer 内的短路径相对 `renderer/`。

| 依赖的能力 | 消费方 | 现有符号（file:line） / 开口 |
| --- | --- | --- |
| 目录 store 中的请求与引导 | stores | `stores/engine-sync.tsx:115-129`（reduce）、`:198-232`（引导 `run`）、`:204`（`api.form.list`）、`:140-141`（`SETTLES` / `ASKS`）、`:316-333`（重连重新引导）、`:328-330`（按 `id` / `sessionID` 记账）、`:372-375` `directory()`、`:367-370` `on`；**开口**：`trackTree`、子树并进引导（§4.1） |
| 列出与读取子会话 | stores / codepuppy-ui | 协议 `packages/schema/src/session.ts:79-89`、`:40`（`agent`）；`services/engine-client.ts:242`（`session.get`）；`services/engine-shapes.ts:27`；**开口**：`engine-client.ts:233-240` `session.list({ parentID })` |
| 待答请求树投影 | features / codepuppy-ui | **开口**：`stores/pending-requests.ts`（§4.1） |
| 审批的助手身份 | codepuppy-ui | `codepuppy-ui/permission-watcher.tsx:32-35`；`services/engine-approvals.ts:49-55`（`resolveApprovalAgent`）；`codepuppy-ui/PermissionDialog.tsx:145-147`、`:507-508`、`:538` |
| 表单投影与回复 | services | `services/engine-events.ts:188-198`；`services/engine-approvals.ts:14-30`、`:247-252`；`services/engine-mcp-signin.ts:22-33`、`:38-45`（`located`）；`packages/schema/src/form.ts:28-51`、`:112-120`、`:173-177`；`packages/core/src/form.ts:236-262`；**开口**：renderer 内事件 `form.asked` / `form.settled` 与 `state.form`（§4.1） |
| 通用表单渲染 | features/session-dock | `design-system/patterns/form.tsx:13`（`FormField`）；**开口**：`FormFieldsForm`（按 `Form.Field[]` 与 `when` 渲染，§4.1） |
| 出网批准状态机 | main | `main/network-egress-approval.ts:44-48`（`notice`）、`:49-61`（`collect`）、`:62-69`（`settle`）、`:126-141`（`listApprovals`）、`:207-209`（`denyPass`）；`main/network-egress-proxy.ts:398`；`main/network-egress-ipc.ts:19-24`；`shared/network-egress-wire.ts:15-25`、`:47`、`:51`、`:66-72`；**开口**：`listApprovals({ viewer })`、`EgressNotice.detail`（§4.2） |
| 窗口级宿主位置与层级 | shell / codepuppy-ui | `shell/app-shell.tsx:83`、`:202`（`keepAlive`）；`shell/mode.ts:13-19`；`codepuppy-ui/dialog-core.ts:57-77`、`:142`、`:162-165`、`:185-208`、`:223`、`:248`；`codepuppy-ui/Dialog.tsx:92-97`、`:119-124`；`design-system/tokens.css:143-144`；**开口**：`MODAL_EXEMPT_ATTR` 与 `modalExempt`（层级、焦点进入、Tab 遍历、`containFocus` 四处共用）、`returnFocusToDialog`、宿主自己的首尾守卫 |
| 给模型的出网说明 | ext | `packages/ext/src/context-injection.ts:635-636`、`:693-694`；`packages/ext/src/network-egress.ts:132`、`:150`、`:159`；`packages/ext/src/context-injection-inventory.snapshot.txt`；**开口**：五句登记文本与 `networkEgressNote(state, detail)` |
| 拒绝原因类别 | shared | `shared/egress-denial.ts:52-64`、`:67-69`；**开口**：`egressPolicyDenialOf().detail` |
| 失败码前缀 | schema / core / renderer | `packages/schema/src/codepuppy-net-failure.ts:208-220`；`packages/core/src/session/to-session-error.ts:57-60`；**开口**：`host` 段（§4.3） |
| 失败投影与文案 | renderer | `services/engine-shapes.ts:343-358`；`codepuppy-ui/net-failure-copy.ts:34`、`:39`；`codepuppy-ui/session-timeline/cards/tool-cards.tsx:906-907`、`:947`；`codepuppy-ui/session-timeline/timeline-model.ts:1167-1174`；`allowance-presentation.ts:93`（即 `renderer/allowance-presentation.ts`，不在 `codepuppy-ui/` 下） |
| 连接器呈现 | extensions | `extensions/connector-launch-presentation.ts:62-71`；`codepuppy-ui/background-problem-watcher.tsx:82-126` |
| 包详情数据 | main / extensions | `main/remote-catalog.ts:27-34`（`ext-package-detail`）；`main/packages-store/queries.ts:17-26`（`installedPackages()`）；`packages/codepuppy-kernel/src/plugin-package.ts:67-72`、`:204`、`:227`；`shared/catalog-package-view.ts:41-63`；`window.api.toolPolicy.inventory`（`extensions/extension-detail.tsx:177-191`）；**开口**：`ext-installed-capabilities` / `window.api.ext.installedCapabilities`、`InstalledPackageCapabilitiesV1`、`PackageCapabilitiesSection`（§4.5） |
| 云表单契约与现有控件 | extensions | `packages/codepuppy-kernel/src/plugin-package.ts:194-201`；`extensions/cloud-form-box.tsx:283`、`:342-350`、`:397-409`、`:440-466`、`:477`；样例 `packages/codepuppy-kernel/test/official-cloud-samples.json:120-135` |
| 包账本写入与查询 | main | `main/packages-store/catalog.ts:59`；`main/package-admission.ts:147-155`；`main/packages-store/packages.ts:186`、`:360-372`；`main/install-from-source.ts:222-230`；`main/packages-store/queries.ts:40`、`:54`；`shared/package-install-metadata.ts:16`；`main/package-updates.ts:60`、`:68-81`；`main/ext-ipc.ts:739-744`；`main/plugin-sources.ts:58`；`MarketplaceEntry.name`（`packages/codepuppy-kernel/src/plugin-package.ts:251`）；**开口**：`installChannel`、按键合并、`not-listed`、`catalogVersion` 三态返回、`pluginKey`（§4.7） |
| 第一方 MCP 绑定 | shared / main / core | `shared/plugin-mcp-config.ts:120`、`:135`；`main/package-mcp-activation.ts:131`、`:232`；`packages/core/src/mcp/codepuppy-first-party-mcp.ts:74`（`declaredFirstPartyBinding`）、`:95`；`mcp/client.ts:422-423`、`:828` |
| 可信准备关联 | core | `packages/core/src/mcp/codepuppy-pinned-files.ts:88-143`；`codepuppy-first-party-mcp.ts:152-189`；`mcp/client.ts:731`、`:807-829`；`tool/mcp.ts:95-107`；`mcp/index.ts:1366-1369`、`:1636-1645`；`main/mcp-app-bridge.ts:77-81`；`main/mcp-app-services.ts:41-50`；**开口**：三态与两个拒绝码；Apps 调用带 `sessionID` 与 `appCallID` 准备（§4.8） |
| 自动化运行记录与路由 | main / renderer | `shared/automation-types.ts:15-26`；`main/automation-scheduler.ts:322`、`:347`；`main/codepuppy-cloud-schedules.ts:176-189`、`:203-209`；`main/automation-engine.ts:30-37`；`main/index.ts:1086`；`automations/automation-state.ts:62-76`；`automations/automation-panel.tsx:348-361`、`:835-836`；`shell/root.tsx:69-121`（`EngineGate`，「换到 …」在 `:106`）、`:131-146`、`:185`、`:195-199`；`shell/app-shell.tsx:130-158`；`stores/engine-server.tsx:19-25`、`:74-83`、`:106-112`；`reload-place.ts:9-14`；`reload-place-store.ts:33-59`；`index.tsx:218-228`、`:225`、`:241-264`、`:266-269`、`:289-329`、`:465-469`；`shared/domain-services.ts:16`；`shared/route-manifest.ts:568`（`hrefFor.session`）；**开口**：`AutomationRunTarget`、`handOffRoute(serverKey, href)`、`EngineServer.primaryKey` 与 `choose`、左栏 / ⌘K / 通知按数据源取键、路由定服务器的 effect（§4.9） |
| 云作业结果宿主 | automations | `preload/index.ts:427`、`:429`；`design-system/spatial/surfaces.tsx:9`（`Sheet`）；`design-system/cross-cutting.tsx:11`（`StatusIndicator`）；`renderer/index.tsx:237`（`Window`）、`:369-373`；`features/preview/file-request.ts:5-20`；`automations/automation-state.ts:62-76`；**开口**：`automations/cloud-job-result.tsx` 的 `CloudJobResultSheet`；`Window` 登记的 `registerRunArtifactOpener`；`PreviewRequest` 放宽到 `RunArtifact`（§4.9、§4.11） |
| 本机产物提取与检查结局 | features/preview / util | `codepuppy-ui/session-rail/artifacts/local-artifacts.ts:60-82`（`candidatesOf`）、`:84-110`、`:127-148`、`:154-178`；`packages/util/src/codepuppy-document.ts:59`、`:64-67`、`:163-170`；`main/workspace-file-service.ts:230`；`shared/file-viewer.ts:59`；**开口**：`codepuppyDocument.outcome`、`window.api.workspaceFile.digest`（§4.10） |
| 时间线回合尾部 | codepuppy-ui | `codepuppy-ui/session-timeline/timeline-model.ts:1324`（`pushToolTrailing`）、`:1354-1366`；`codepuppy-ui/session-timeline/cards/tool-card-model.ts:125`；**开口**：跳过自检截图、挂本地交付卡（§4.10） |
| 运行产物与云清单 | features/preview | `features/preview/files-panel.tsx:233-239`；`codepuppy-ui/artifact-workbench/workbench-core.ts:47-104`；`window.api.cloud.artifacts`（`preload/index.ts:429`）；**开口**：`TurnDeliveries`（§4.10） |
| 云下载载荷 | features/preview | `preload/types.ts` `downloadArtifact`；`features/preview/preview-pane.tsx:180-190`、`:353-354`；**开口**：`RunArtifact.cloudMeta` 接受描述符 |
| 预览来源与历史 | features | `features/preview/preview-history.ts`（`PreviewSource`）；`features/preview/preview-store.ts:11`、`:30` |
| 首页右栏与会话右栏 | codepuppy-ui / features | `codepuppy-ui/home-right-panel.tsx:24-79`；`features/preview/session-right-rail.tsx:14`、`:23`；`codepuppy-ui/session-workspace/session-workspace-shell.tsx:90`、`:347`、`:428`、`:452-456`、`:634-643`、`:693-694`、`:758-781`、`:840`；**开口**：`SessionRightRailProps.review` 可选、`SessionPreviewRail` 的 `rail` 属性 |
| 正文链接 | features/timeline / features/preview | `features/timeline/rich-markdown.tsx:123-128`；`features/preview/preview-pane.tsx:497-504`（`RichSnapshotPreview`）；`codepuppy-ui/session-timeline/timeline-model.ts:1084-1096`（`reviewPathOf`）；`services/markdown-stream.ts:85-91`；`index.tsx:179-185`；**开口**：`RichMarkdownProps.links`（含 `onOpenWorkspaceFile`） |
| 生图卡动作与时间线意图 | codepuppy-ui | `codepuppy-ui/session-timeline/cards/cloud-image-card.tsx:241-251`、`:272-284`、`:490`、`:496`；`codepuppy-ui/session-timeline/cards/timeline-intents.ts:68-80`；`codepuppy-ui/session-timeline/session-timeline.tsx:305-336`；**开口**：`TimelineIntents.openWorkspaceFile` |
| 文件变化与导出回执 | main / features/preview | `services/engine-events.ts:95-97`、`:199`；`main/session-inspector-ipc.ts:124-142`、`:160-170`（`chooseSavePath`）；**开口**：`savedInWorkspace`、导出完成的窗口事件 |
| 原生载体状态与暂存 | main / features | `main/rail-preview-host.ts:186`、`:192-195`、`:449-454`、`:488`、`:551-561`、`:622-666`；`src/office-preview/index.ts:27-34`；`shared/file-viewer.ts:105-119`；`features/preview/native-slot.tsx:17-44`；`codepuppy-ui/session-rail/files/file-viewer-state.ts:220`；**开口**：`load`、`RailPreviewOfficeOutcome.missing`、`__codepuppyOfficeSettled`、`rail-preview-status-changed`、`stageRailPreview`、`native-document.tsx` |
| PPTX 图表能力 | office-preview | `@file-viewer/pptx` `dist/index.d.ts:5` `registerPptxChartLibraryLoader`；`src/office-preview/index.ts:63-80`；**开口**：新依赖 `@file-viewer/capability-pptx-charts@3.0.0` |
| worker 构建 | scripts | `scripts/build-office-preview.ts:29-39`；**开口**：L1 构建期改写（恰好命中一次） |
| OOXML 结构门 | shared | `shared/ooxml.ts:8-17`、`:537-538`、`:724-753`（`parseContentTypeOverrides`） |
| LibreOffice 就绪与钉版 | main | `main/runtimes-ipc.ts:59-86`；`resources/pinned-files.json:515`、`:525` |
| 围栏内转换 | ext / main | `packages/ext/src/document-render.ts:114-131`、`:211-215`、`:343`、`:352-378`；`packages/ext/src/document-process.ts:9-21`；`resources/document-runtime/render_document.py:301-316`；`main/document-host.ts:87`、`:104-117`；`main/document-host-bridge.ts:124`；**开口**：RPC `codepuppy.document-preview/convertPdf`、`render.json.purpose` |
| main 调 ext | main | `packages/ext/src/policy/index.ts:489`；`main/tool-policy-client.ts:35`、`:102` |
| 缓存与作业路径 | main | `main/user-data-layout.ts:4`、`:46`、`:52`（`documentJobs`）、`:58`；**开口**：`officePreview` 条目 |
| 产物 PDF 核验 | main | `main/document-runtime.ts:105-109` 的模式 |
| 分页截图 | main | `main/document-chromium.ts:244-256`；Electron `WebContents.insertCSS` |
| i18n 模板 | renderer | `i18n/index.ts:167`；`i18n/zh.ts:1180`；`i18n/en.ts:1200` |
| 透视重建、切片器与筛选 | office-excel | `codepuppy_office/excel.py:79-101`、`:231-236`；`excel_mcp/operations/pivot_rebuild.py:32-49`；`pivot_cache.py:17`；`slicer_pivot.py:45-103`、`:182-196`、`:211-218`；`slicers.py:102`、`:207`；`slicer_manage.py:64`；`pivot_fields.py:78-80`；`sorting.py:46-61`；`filters.py:68-72`；`filter_criteria.py:40`；**开口**：`rebuild_cache_group`、已存筛选条件的读出函数 |
| 审查行意图与定位 | codepuppy-ui | `codepuppy-ui/session-rail/review/review-panel-view.tsx:36`、`:42`、`:106-111`、`:120-150`、`:262-281`；`codepuppy-ui/session-rail/review/review-core.ts:14-29`；`codepuppy-ui/session-rail/review/review-turn-diffs.ts:22-35`；`codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx:158`、`:218-219`；**开口**：`focusTarget` 的 `side` / `line`、拆分视图评论入口、`latestReviewTurnOf` |
| 会话级 store 键 | stores | `codepuppy-ui/session-workspace/session-workspace-core.ts:71`（`identityKey`）；`stores/session-drafts.ts`；**开口**：`stores/session-review-comments.ts` |
| 发送拼装与审核 | codepuppy-ui / services | `codepuppy-ui/codepuppy-composer.tsx:1286`（`canSend`）、`:1805`、`:1882-1890`、`:1917`、`:2033-2035`、`:2106`；`codepuppy-ui/composer-state.ts:362-373`；`services/engine-shapes.ts:63-80` |
| 标签组件 | design-system | `design-system/rich/composer.tsx:59` `AttachmentChip`；**开口**：`onSelect` |

## 5. 数据与失败

- **包账本**：`installChannel` 与包行在同一事务里写入；失败时整次安装回滚，沿用 `packages-store` 现有事务。安装元数据按键合并（§4.7），调用方没给的键保留。旧行不回填，读出时缺 `installChannel` 即走读侧分类。
- **已安装能力视图**：`ext-installed-capabilities` 只读账本；账本读不出（`PackagesStoreError`）时返回 `null`，组件按「目录视图」一路显示，不报第二种错。
- **自动化记录**：新记录只写 `target`。旧记录没有 `target`，不可打开，不迁移、不推断。
- **换服务器的导航**：交接的路由绑定目标服务器，只用一次即清。改活动服务器后若同步 store 建不起来（连不上），`EngineGate` 照现状显示连接失败与「换到 …」；用户换到别的服务器后，下一次挂载时键不等，交接即丢弃，不会跳回连不上的那台。重载前的位置只给本页第一次挂载用，之后因换服务器的重挂不再回到它，不会在两台服务器之间来回跳。
- **云清单**：每个 run 每次进入「本次产出」都拉一次，失败不重试，重试由用户点按钮触发。合并以 descriptor id 为唯一键，本地条目优先。
- **「已检查」摘要**：`workspaceFile.digest` 读不出（文件已删、越界）时，该条 `checked = false`，不报错卡。
- **高保真缓存与暂存**：
  - 先写临时文件，再原子改名，同一 sourceSha256 并发时后到者覆盖同一内容，结果相同。
  - 原生预览打开期间源文件若被改写，`render_document.py` 已有的 `source-changed` 两次核对会失败，main 丢弃结果、删掉作业目录、销毁暂存视图、保留原生预览。
  - 暂存视图在认领之前出错或被取消，一律销毁；当前预览不受影响。认领是 main 内的一步，不存在「两个都关了」或「两个都留着」的中间态。
  - 缓存项被删除时，下次开预览自动重建。
- **Office 结局等待**：`__codepuppyOfficeSettled` 的等待随视图销毁而失败，记录保持 `pending`；不设超时，也不在等待失败时推断成功。
- **评论**：`consume` 只在 `promptAsync` 返回成功后执行，且只清认领快照里 `(id, revision)` 仍对得上的条目。发送失败或取消时评论保留，可以再发；发送期间新写或改过的评论保留。
- **切片器重映射**：以缓存组为单位，在 `prepare_save` 的同一个 try 块里执行；任何一步失败都按现有逻辑回滚整组透视的单元格与对象（`excel.py:93-97` 扩到整组），并为组内每个透视记 `pivot-not-rebuilt`。不能重建的组不重建，设 `refreshOnLoad`。
- **排序后的筛选隐藏**：与排序在同一次写入里完成；读不出的筛选条件改为隐藏标记随行搬，不中断排序。
- **通用表单**：引擎拒绝提交（例如条件字段与引擎判定不一致）时，表单保持打开并显示引擎返回的原因，可修改后再提交，或取消。
- **可信准备**：`unlisted` 时的等待与调用共用同一个 `AbortSignal`，取消即结束，不额外设超时。MCP Apps 调用的取消仍来自桥接交下来的 `AbortSignal`。

## 6. 架构落点

| 改动 | 层 / 包 | 复用的权威 | 说明 |
| --- | --- | --- | --- |
| 待答请求树投影 | renderer `stores/`（window 级派生） | 目录 store（`engine-sync.tsx`） | ADR-056 决定 3、4：stores 消费 services；不新增请求的持有者 |
| 子树并进引导、审批助手身份 | renderer `stores/engine-sync.tsx`；`codepuppy-ui/permission-watcher.tsx` | 会话记录的 `parentID`、`agent` | 子树读取与根列表同一代次（K2：一份引导）；核实规则不放宽 |
| 通用表单、来源标注 | `features/session-dock` | 引擎 `Form.Field` / `When` 语义、`FormField` | ADR-057 Tier 3；不经 `SchemaForm`，不另造一份字段语义 |
| 窗口级出网宿主 | `shell/`（组合）+ `codepuppy-ui/network-egress-card.tsx`；`codepuppy-ui/dialog-core.ts` 豁免标记 | main 批准状态机；对话框分层 | shell 只组合，不持有状态；模态规则只多一个显式豁免，其余不变 |
| 出网说明分态 | `packages/ext`（`context-injection.ts`、`network-egress.ts`） | 注入清单 | 每句都登记，清单快照仍是唯一判据 |
| 失败码 host | `packages/schema`（alpha 自有）、`packages/core` 已接管块 | `codepuppy-net-failure.ts` | 不新增接管文件（ADR-047 精确接管面不变） |
| 包能力视图 | renderer `extensions/`；main 只读 IPC | 包账本（已安装）、`packageDetail`（目录）、tool-policy inventory | 已安装事实以 ADR-052 包账本为唯一权威；过渡目录（ADR-056 基线），按 ADR-057 棘轮不新增违规 |
| 安装渠道 | main `packages-store` | ADR-052 包账本 | 字段属于 `install_metadata_json`，不改表结构；元数据合并只在 `installPackage` 一处 |
| 第一方 MCP 绑定 | `shared/plugin-mcp-config.ts` | first-party 声明比对 | 「是否随包」只有一个表达式（`:120` 现有那个）；比对规则不放宽 |
| 可信准备三态、Apps 准备 | `packages/core/src/mcp/codepuppy-pinned-files.ts`、`mcp/index.ts`（均已接管） | first-party 声明比对 | 规则不放宽；不新增接管文件；升级复核清单沿用 ADR-047 |
| 自动化寻址与路由 | `shared/` 类型、main 写入、renderer `shell/root.tsx`、`reload-place.ts`、`stores/engine-server.tsx` | `engine-server` 多服务器能力、路由清单 | 「路由所指即活动服务器」一条规则；服务器切换仍只经 `engine-server`；路由交接复用重载恢复的同一个起点函数 |
| 云作业结果 | `automations/cloud-job-result.tsx`；`Window` 登记打开函数 | §4.10 的 run 读取、`Sheet`、`features/preview` 的一次性预览请求 | 不另建预览面；交付项进对应项目右栏的唯一预览（ADR-058 决定 1） |
| 交付集合与「已检查」 | `features/preview`；`packages/util/src/codepuppy-document.ts`（alpha 自有）；main 摘要 IPC | `local-artifacts.ts`、`deriveCards`、文档工具回执 | 同一份交付集合供「本次产出」与时间线使用（K2）；「已检查」只认回执结局加当前摘要 |
| 首页预览、右栏对象 | `codepuppy-ui/home-right-panel.tsx` → `features/preview`；`session-workspace-shell.tsx` | `SessionRightRail`、`PreviewStore`、外层 `SessionRailApi` | ADR-058 决定 1；旧 `WorkspaceRightPanel`、`HomeRailFiles` 与 `fileViewerTarget` 退役 |
| 原生载体、暂存视图 | `features/preview/native-document.tsx`；main `rail-preview-host.ts` | `NativeViewCoordinator`、现有打开入口的圈禁与加固 | ADR-058 决定 3：显隐仍只由协调器决定；两份 renderer 实现合为一份（K2：更好）；暂存与认领在 main 一处 |
| PPTX 图表、字符引用 | `src/office-preview/`、`scripts/build-office-preview.ts` | 隔离宿主 CSP | 新依赖已由 owner 裁决；L1 改写只作用于构建产物 |
| 高保真转换 | ext RPC（围栏内）+ main 计划、校验与缓存 | `runDocumentPython`、`render_document.py`、`pdf` 载体、`documentJobs` | ADR-051：不受信文档的解析只在围栏内；main 只校验与缓存；不走会话 Location 的执行环境 |
| OPC 检查 | `resources/document-runtime/render_document.py` | 文档工具校验链 | 单一实现，不在 TS 另写一份 |
| 切片器重映射、排序后筛选 | `resources/office-excel`（alpha 改编件） | `share_caches`、`ensure_items` / `slicer_order` / `empty_items`、`sort_key`、`hide_failing_rows` | 以缓存组为单位的单点（`rebuild_cache_group`）；筛选条件的两种表示之间只有一个转换点 |
| 评论 store、发送接线 | renderer `stores/`（session 级）；`codepuppy-ui/codepuppy-composer.tsx`；`design-system/rich/composer.tsx` | `identityKey`、`AttachmentChip`、审核 `moderation.check` | ADR-056 决定 4；ADR-057 组件库只加一个可选属性 |

**依赖方向检查**：
- renderer 不引用 main 私有模块，ext 不引用 ui-mac，core 不引用 ext。
- 插件 RPC 是 main → engine 的既有方向。
- `features/preview` 引用 `codepuppy-ui/session-rail/artifacts/local-artifacts.ts` 属于过渡目录的既有引用方向：`features` 消费低层纯核。该模块迁入 `features/preview` 由 Layer 迁移票承接，本设计不搬。
- `stores/engine-sync.tsx` 需要的子树深度常量移到 `stores/`，不从 `codepuppy-ui/` 引用（§4.1）。
- `automations/cloud-job-result.tsx` 只经 `features/preview` 的公开入口取 run 读取，不引用其内部文件（ADR-056 决定 3）。
- `packages/util/src/codepuppy-document.ts` 是 alpha 自有文件，ext 与 renderer 都已引用它；增加 `outcome` 不改变依赖方向。

**`constraints.md` 已知偏离**：
- 本设计碰到 K2 的两处，结果都**更好**：原生载体合为一份；交付件的结构检查只有 Python 一份。
- 不新增偏离。不碰 `packages/plugin/package.json`。

**被否决的方案**（各一条理由）：
- main 直接起 `soffice` 做预览转换：不受信文档的解析跑在围栏外（ADR-051）。
- 根 `package.json` 增加 `patchedDependencies`：修改上游文件。
- 升级到 pptx 3.3.7：字符引用的错误逐字相同，修不了。
- 在 TS 里再写一份 OPC 检查：K2。
- 把引擎 `Form.Info.fields` 直接交给 `SchemaForm`：`SchemaForm` 不认 `when`，会显示不活跃字段，引擎随即拒绝提交。
- 在 renderer 判「导出是否落在工作区」：renderer 拿不到真实路径（软链、大小写），main 已经持有。
- 打开自动化会话时先 `server.add` 再 `navigate`：`add` 会立刻卸载发起导航的路由。
- 高保真直接调现有打开入口：它会先关掉读者正在看的原生预览。
- 缓存文件名用钉版 `id`：含 `/`。
- 每个透视各自重映射切片器：共享同一缓存的切片器会被多次重写、互相覆盖。
- 让隐藏的停靠区按会话 id 过滤 OAuth 卡：OAuth 卡本来就不归属任何会话，过滤只会让它在任何地方都不出现。

## 8. 拆分决定

- **alpha-code**：本设计全部实现，一仓一负责方。
- **alpha-web**（目录发布方，消费 cloud@1 契约，不阻塞开工）：`cloud:docs` 若要「文档类型」下拉，由发布方把 `input.type` 改用 `fields` 中的 `select`（§4.6）。客户端不依赖这一改动，按 `inputContract` 生成文本字段即可工作。
- **alpha-platform**（消费 `[failure_code=…]` 与 JSON `code` 的既有契约，不阻塞开工）：`#657` 的服务端问题（线路停收的状态码与恢复）由平台侧处理。客户端在 §4.3 里不再依赖状态码，任何状态下都能正确呈现。

## 9. 回滚

不适用。没有数据迁移，没有不可逆的数据变更。`installChannel`、`AutomationRunTarget`、`codepuppyDocument.outcome` 都是新增的可选字段；安装元数据由整份替换改为按键合并，不改已有行。高保真缓存位于可重建的 `cache/` 层，删除即可；预览转换的作业目录用完即删。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| **R0** owner 2026-12-06 两项裁决（PPTX 双引擎、审查行内评论）以及「零 v1 复活、零新增限制」都是本设计的输入，不再讨论 | 派发书「Owner-Approved Rulings」；CLAUDE.md 原则 1 |
| **R1（订正审计；R1 补充）** 子会话页的提问卡没有被 `childSession()` 隐藏；`#1954` 的确定原因是父会话按自身 id 读、目录只列根会话（重连也只列根会话）、未知表单被丢弃、提交检查只认本会话，以及父会话代答子会话审批时因子会话消息未载入、找不到助手身份而被自动拒绝。另一个未确认的成因按 §2.3 的停止条件，复现一次即判定 | `session-composer-dock.tsx:85-94`、`:231-240`、`:263`；`engine-sync.tsx:201`、`:220`、`:316-333`；`engine-events.ts:188-193`；`session-question-card.tsx:65`；`permission-watcher.tsx:32-35`；`PermissionDialog.tsx:145-147` |
| **R2（R1 修订）** 待答请求是派生投影，不建第二份持有者；后代关系的唯一来源是 `parentID`，子会话用协议已有的 `parentID` 过滤读取，并且**并进目录 store 的引导代次**，重连随引导一起恢复，不另起一条读取。`"global"` 桶照旧并入树投影。审批的助手身份按「已载入消息 → 会话记录 → `session.get`」取，核实规则不放宽 | K2；`schema/src/session.ts:40`、`:79-89`；`engine-sync.tsx:198-232` |
| **R3（R1 修订）** 未知的表单类型按引擎的 `Form.Field` 渲染（`FormFieldsForm`），每次值变化按 `when` 重算可见字段，`hidden` 不显示；**不**交给 `SchemaForm`。字段类型认不出才显示「暂时无法在这里填写」加取消；永不静默丢弃。生命周期齐全：引导时从同一次 `form.list` 恢复，`form.replied` / `form.cancelled` 翻成 `form.settled` 进 `SETTLES`，`"global"` 回复带目录头 | `engine-events.ts:192-198`；`schema/src/form.ts:28-51`；`core/src/form.ts:236-262`；`engine-sync.tsx:204`、`:140-141`；`engine-mcp-signin.ts:38-45`；SPEC-desktop-ux AC-14「提问能完成」 |
| **R4（R1 修订）** 出网批准在 main 仍只有一份状态机；改的是「谁算观看者」：显式 `viewer`，隐藏的停靠区不列出。归属恒为 unknown、`recipients` 只是碰巧在跑的会话，所以等待中的卡片**不看 `recipients`**、一律交给当前可见的观看者；session 观看者另外能看到自己子树（`tree`）的卡片；window 观看者不做 `contains` 核对；`Result` 如实解开。窗口级宿主是 `body` 下的非模态顶层，带显式豁免，不被模态对话框置为 inert。**R2 补全**：豁免用同一个判据覆盖层级、焦点进入、Tab 遍历与 `containFocus` 四处，宿主有自己的首尾守卫，键盘能 Tab 进批准卡，对话框更新不抢走它的焦点 | brief「do NOT create a second OAuth state machine in main」；`network-egress-approval.ts:49-61`、`:126-141`；`network-egress-wire.ts:20`、`:47`；`app-shell.tsx:202`；`dialog-core.ts:57-77`、`:142`、`:162-165`、`:185-208`、`:223`；`Dialog.tsx:92-97`、`:119-124` |
| **R5（R1 修订）** 拒绝分态：卡片与失败卡用同一行文本里已有的原因类别；出网通知增加 `detail`（`user-denied` 来自用户拒绝的落定，`non-public` 来自通行证撤回），不另开通道；给模型的说明拆成五句，每句都在注入清单里登记。文案不提档位 | `egress-denial.ts:52-69`；`network-egress-approval.ts:44-48`、`:66-67`、`:207-209`；`network-egress-proxy.ts:398`；`context-injection.ts:635-636`、`:693-694`；tool-network-egress v4 |
| **R6（订正 brief）** `errorData` 并没有丢弃 `route_usage_stopped`：它走尾标与 JSON `code`，已被 `platformFailureOf` 识别。真正的缺口是 402 状态门与缺少重试。按 brief 仍把前缀中的非网络登记码保留为 `codepuppyFailureCode`，这一项无害且补全了投影 | `allowance-presentation.ts:21`、`:93`；`timeline-model.ts:1167-1174`；`tool-cards.tsx:947` |
| **R7** 主机名写进前缀的 `\|host` 段，不改 `SessionStructuredError` 的形状；解析严格，不合文法时视为不带 host | `to-session-error.ts:57-60` 已接管块；ADR-047 不新增接管 |
| **R8（R1 修订）** 包能力视图安装前后只有一份组件；已安装的组件名、云表单与密钥需求来自 ADR-052 包账本（`manifest_json` 与组件行），目录 `packageDetail` 只管安装前的判定与说明，目录里没有时不影响已安装能力 | `#1955`、`#1724` 是同一缺口；K2；`remote-catalog.ts:27-34`；`queries.ts:17-26` |
| **R9（R1 修订）** 云表单的文本字段只由 `inputContract` 或 cloud@1 `fields` 生成，客户端不按字段名猜控件；载荷键去掉 `input.` 前缀，标签用现有中文键（缺的只补「文档类型」）；code-review 的选择上传与 office-report 按目录身份定的格式保留，不由契约生成 | `plugin-package.ts:194-201`；`cloud-form-box.tsx:342-350`、`:397-409`、`:440-477`；`official-cloud-samples.json:120-135`；发布方用 `select` 声明下拉 |
| **R10（R1 修订）** 安装渠道与上游来源拆成两个字段；安装元数据在 `installPackage` 一处按键合并（升级经同一处），切到目录渠道时去掉来源检出的两个键；`origin` 与 `source` 都从渠道推导，缺渠道的旧行做读侧分类、不改写；`catalogVersion` 三态返回，下架记 `not-listed`、取不到才记 `unreachable`；marketplace 按条目自己的 `name` 比对。不回填旧行 | `packages.ts:186`、`:360-372`；`queries.ts:40`、`:54`；`package-updates.ts:60`、`:68-81`；`ext-ipc.ts:739-744`；`plugin-package.ts:251`；原则 6 |
| **R11（R1 修订）** 可信准备：核验一字不放宽；`refuted` 可恢复；未关联时**拒绝调用并给出具名原因**，不发空 `_meta`。`#1775` 的确定根因是随包第一方 MCP 被注入了插件环境变量、第一方绑定不成立：「是否随包」改用 `:120` 已有的同一个表达式，并核验每个随包第一方 MCP 激活后都有绑定。MCP Apps 调用带上 `owner.sessionID` 与 core 在同一闭包里生成的 `appCallID` 准备，`report` 为空操作 | `plugin-mcp-config.ts:120`、`:135`；`package-mcp-activation.ts:131`、`:232`；`codepuppy-first-party-mcp.ts:74`、`:95`；`client.ts:422-423`、`:828`；`codepuppy-pinned-files.ts:114-143`；`connector-launchers.ts:190-225`；`mcp/index.ts:1366-1369`、`:1636-1645`；brief「never silently send empty `_meta`, while NEVER weakening」 |
| **R12（R1 修订）** 正文链接由 renderer 分流，全部不在窗口内导航：纯锚点只阻止默认行为；其余链接先规范化（去查询与片段、`file://` 取路径、解码、去 `./`）再交给 `reviewPathOf` 证明；**没有回调也阻止默认行为**（快照预览）。main `will-navigate` 对 renderer 地址的放行规则不改。若改 main，会影响应用自身的重载与路由，收益只是同一件事多兜一层 | `rich-markdown.tsx:123-128`；`preview-pane.tsx:497-504`；`timeline-model.ts:1084-1096`；`markdown-stream.ts:85-91`；`index.tsx:179-185`；`windows.ts:257-261` |
| **R13（R1 修订）** 首页改挂 `SessionRightRail`（`review` 改为可选，首页不传），旧右栏与双向同步退役；会话页右栏面板改用外层会开预览的右栏对象，旧查看器的 `fileViewerTarget` 删除；「在预览里打开工作区文件」一个动作，组件属性叫 `onOpenWorkspaceFile`、时间线意图叫 `openWorkspaceFile`，都落到同一个 `openFileViewer`；生图卡「查看大图」进预览 | ADR-058 决定 1；`#1933`、`#1921`；`session-right-rail.tsx:14`；`session-workspace-shell.tsx:643`、`:758-781`；`cloud-image-card.tsx:241-251`；`session-timeline.tsx:326-336` |
| **R14（采信 Codex）** `#1964` 的根因是图表加载器未注册，不是库不支持图表；与现钉 pptx 3.0.0 同版装配 `capability-pptx-charts@3.0.0`，两者绑定一起升级 | `chart.js:1-4`、`:169-173`；`npm view`（2026-12-06） |
| **R15** `&#x2022;` 用构建期 L1 改写修复（必须恰好命中一次，否则构建失败）；不升级（3.3.7 有同样的错误），不改根 `package.json`；同时向上游库提 issue 作为后续去向（见留档） | §2.2；`build-office-preview.ts:29-39`；ADR-029 L1 |
| **R16（订正 brief；R1 补充）** 「231 页被拒」实为 ZIP 条目数上限 512；删除这一单独上限，其余字节、比率、时间上限不变。同时把 `[Content_Types].xml` 的单项上限从 256 KiB 提到 2 MiB，重名检查改为线性。只放宽拒绝条件，不新增任何限制 | `ooxml.ts:10`、`:13`、`:537-538`、`:746`；QA 样本 513 个条目；原则 1 |
| **R17（R1 修订）** 高保真转换在围栏内的 ext 里执行（插件 RPC），main 只做计划、校验、缓存与打开；PDF 复用隔离的 `pdf` 载体。转换不走会话 Location 的执行环境，作业目录建在 `documentJobs` 下、只读源文件、用完即删。高保真经**暂存视图**打开，就绪后在 main 一步认领换手，失败只销毁暂存视图 | ADR-051；`document-render.ts:211-215`、`:343`；`user-data-layout.ts:52`；`rail-preview-host.ts:488`、`:551-556` |
| **R18（R1 补充）** 「超大」界线 200 张幻灯片来自 owner 原话；不再按图表或 SmartArt 分类，LibreOffice 就绪且不超过界线的一律走高保真（原生先显示，转换完成后替换）。转换超时沿用现值，缓存不设容量上限。缓存文件名用钉版的 `sha256`，因为钉版 `id` 含 `/` | owner 2026-12-06；engineering-standards §6（不自定上限）；原则 1；`pinned-files.json:515`；`runtimes-ipc.ts:63-77` |
| **R19** 高保真通道只用于 PPTX；docx 与 xlsx 不在本设计内 | 裁决范围 |
| **R20（R1 修订）** OPC 完整性检查只在 `render_document.py` 里实现一份，并且核对每个解析出的目标真的在包里（幻灯片、母版、版式、主题）；绕过文档工具的文件只显示「未经结构检查」，不拦截。「已检查」只认：文档工具回执的结局是成功，且回执里的摘要等于文件当前的摘要 | K2；`#1962` 的期望是「准确报告所验证到的交付状态」；`render_document.py:312-316`；`codepuppy-document.ts:163-170` |
| **R21** 字典占位文法只有 `{{name}}`，单花括号由现有字典检查判错 | `i18n/index.ts:167` |
| **R22（R1 修订）** 保存前先合并缓存；切片器按值身份（`sort_key` 判等，文本不分大小写）以**缓存组**为单位重映射：记一次、建一次（`ensure_items`、`slicer_order`、`empty_items`）、映射一次、整组一起提交；已不存在的值从选择中移除并记入 diagnostics；不能重建的组设 `refreshOnLoad`。排序后按已存的筛选条件重算隐藏行，读不出的条件改为隐藏标记随行搬 | `slicer_pivot.py:45-103`、`:182-196`、`:211-218`；`pivot_fields.py:78-80`；`excel.py:79-101`；`sorting.py:46-61`；`filters.py:68-72` |
| **R23（R1 修订）** 评论单独一个 session 级 store，不进草稿 LRU，不设上限；每条记下它评的是哪个回合的哪份改动，并存行与改动块的快照，改动变了就标「旧版本」、照常发送；序列化格式固定、追加在正文之后。输入框里：只有评论也能发；审核的是正文加评论；发送时一次拍下 `(id, revision)` 认领快照，只在发送成功后清掉仍对得上的那些 | owner 裁决；`session-drafts.ts`；`engine-shapes.ts:63-80`；`codepuppy-composer.tsx:1286`、`:1805`、`:1882-1890`、`:1917`、`:2033-2035`；`review-turn-diffs.ts:22-35` |
| **R24（R1 修订）** 评论编辑器与上下文条只组合现有组件（`Textarea`、`AttachmentChip`），不新增视觉组件；`AttachmentChip` 只加一个可选 `onSelect`；拆分视图补上同一个入口；标签跳回可展开折叠段的那一行。owner 的裁决已逐项规定交互，因此不另画稿 | ADR-057；`delivery-ux` 的画稿义务以新视觉为限；`review-panel-view.tsx:42`、`:120-150`、`:262-281`；`design-system/rich/composer.tsx:59` |
| **R25（R1 修订）** 原生载体合为一份，加载态由 main 推送；推送点是加载完成、加载失败、Office 结局落定与被拦路径新增四处；Office 结局由宿主页挂的 Promise 经现有读通道告知，不设计时器；提取内容只在退回文字视图时才算；轮询退役 | K2；`preview-pane.tsx:315-325`；`file-viewer-view.tsx:418-420`；`rail-preview-host.ts:192-195`、`:633-666`；`src/office-preview/index.ts:27-34`；`file-viewer-state.ts:220` |
| **R26（R1 补充）** 交付集合在「本次对话」范围接入本机写成，在「项目全部」范围只列运行产物；时间线回合尾部不再把文档自检截图当交付，改挂本地交付卡 | `local-artifacts.ts` 的成本模型；DESIGN-local-session-artifacts §4.1；`timeline-model.ts:1324`、`:1354-1366`；`tool-card-model.ts:125` |
| **R27** 每个 run 都拉云清单（不再看本地是否为空）；失败显示为可重试的错误，不显示为空态 | `files-panel.tsx:238`；`#1968`、`#1971` |
| **R28（R1 修订）** 自动化运行记录以判别联合区分本机会话与云作业。一条规则：路由所指的服务器就是活动服务器；换服务器前先把目标地址交接给下一次路由挂载，因为切活动服务器会卸载整个路由；连接在点击时读、不缓存。**R2 修订**：会话地址里的键只取自列出或发出这个会话的数据源；左栏与 ⌘K「对话」的数据源绑定 `primaryKey`（只由用户明确选服务器的 `choose` 改），通知按发出它的服务器打开，活动胶囊先在主引擎核实，所以自动化引擎的会话 id 不会进主引擎地址，看自动化会话时左栏仍是用户自己的项目、点一下即回。交接绑定目标服务器，挂载时键不等即丢弃；重载位置只给本页第一次挂载。云作业结果由自动化面板里的 `CloudJobResultSheet` 显示；「打开」由始终挂着的 `Window` 登记，经一次性预览请求投到对应项目的右栏，交付项有就显示 | `codepuppy-cloud-schedules.ts:176-209`；`engine-server.tsx:74-83`、`:106-112`；`reload-place-store.ts:33-59`；`root.tsx:106`、`:131-146`、`:195-199`；`app-shell.tsx:130-158`；`index.tsx:241-264`、`:266-269`、`:289-329`、`:369-373`、`:459-533`、`:465-469`；`file-request.ts:5-20`；`domain-services.ts:16`；`automation-panel.tsx:348-361` |

**审查**：R1 由编排器并行派两个非作者模型族做对抗审查，合并为 10 组后一次吸收；R2 由同两个模型族复核，确认 R1 全部关闭，另提三处契约缺陷，一次吸收后冻结。结论登记在下表，逐组落点见文末「R1 吸收表」「R2 吸收表」。

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 / `287fbe9a6e` / 全文 | Codex `gpt-6-astra`（xhigh）；Google Antigravity `gemini-4-carbon`（high）（编排器合并为 G1–G10） | G1 随包第一方 MCP 绑定与 Apps 准备；G2 出网卡的可见观看者、模态层级与拒绝分态；G3 子会话审批身份、重连保子树、`"global"` 桶、条件字段与表单生命周期；G4 换服务器卸载路由、回到主引擎、云作业结果宿主；G5 高保真暂存换手、缓存名、转换作业根、推送与按需提取、大文件内容类型表、OPC 目标存在性；G6 时间线自检截图、「已检查」判据、生图卡、右栏对象、正文链接、导出回执；G7 评论接进输入框、锚点与过期、标签跳回、拆分视图；G8 以缓存组重映射、`refreshOnLoad`、排序后筛选；G9 账本合成能力视图、契约字段名与保留控件、元数据合并与读侧分类、稳定插件键；G10 路径与命名订正 —— 全部吸收 | 见文末「R1 吸收表」；每处引用的接缝都在 `287fbe9a6e` 上逐条读过；docs 索引 / 链接 / NUL 闸通过 | 无未吸收项；owner 2026-12-06 的两项裁决（PPTX 双引擎与 200 页界线、会话级行内评论）与「零 v1 复活」未重开 |
| R2 / `015131e043` / 全文（复核 R1 吸收） | Codex `gpt-6-astra`；Google Antigravity `gemini-4-carbon`（编排器合并） | R1 的全部 Blocker、Major、Minor 两方均确认关闭。新提三处契约缺陷，全部吸收：①云作业交付项「打开」登记在首页右栏，而首页右栏在会话页不存在（`#1951`）；②只换入口的键、不换数据源，自动化引擎的会话 id 会进主引擎地址；交接不绑服务器，换到别的服务器后仍会跳回（`#1951`）；③豁免只覆盖 `inert` 与 `onFocusIn`，Tab 进不去批准卡，`containFocus` 会抢走焦点（`#1956`） | 见文末「R2 吸收表」；三处接缝在 `015131e043` 上逐条读过；docs 索引 / 链接 / NUL 闸通过 | 无未吸收项；冻结为 `approved` |

**R1 与代码不符之处**（finding 的方向成立，但代码事实与 finding 的写法不同，以下按代码为准）：

- **G1**：`plugin-mcp-config.ts:135` 已经判 `"bundled"`，但只看 `input.description.provider`；激活时 `provider` 存在 description 之外（`package-mcp-activation.ts:131`、`:232`），同文件 `:120` 早已用 `input.provider ?? input.description.provider`。修法是复用 `:120` 的表达式，不另加判断。`preparation.callID` 不是固定文件的关联令牌（令牌由 `withCall` 用 `randomUUID` 生成，`codepuppy-pinned-files.ts:117-142`），所以 `appCallID` 只作身份与日志。
- **G2**：唯一的归属值就是 unknown（通知里是字面量 `"unknown"`，批准里是 `{ kind: "unknown" }`）。`non-public` 不是代理直接发通知，而是代理在 `ENONPUBLIC` 时调 `denyPass`（`network-egress-approval.ts:207-209`）发出 `denied`。给模型的说明是注入清单里登记的文本（`context-injection.ts:693-694`），拆分后五句都要登记。
- **G3**：引擎没有 `form.settled`；它是 renderer 把 `form.replied` / `form.cancelled` 翻译出来的内部事件。`api.form.list` 已经在引导里（`engine-sync.tsx:204`），恢复只需把余下的表单放进 `state.form`。
- **G4**：「先写目标路由历史」不能用现有的 `rememberRoute`：`restoredRoute()` 只在页面重载时返回（`reload-place-store.ts:33-59`），所以新增一次性的 `handOffRoute`。面板本来就在点击时读自动化连接（`automation-panel.tsx:348-361`），这一点已经成立。云作业的结果是目标项目里 `runId = jobId` 的运行产物 run（`codepuppy-cloud-schedules.ts:176-189`）。
- **G5**：Office 宿主页刻意没有 preload，结局靠 `executeJavaScript` 读取（`rail-preview-host.ts:644-666`），所以「宿主告知 main」走同一条读通道上的 Promise，而不是新开通道。
- **G6**：生图卡的「查看大图」（`focus`，`cloud-image-card.tsx:241-251`、`:490`）并不外开，它调的是 `intents.openFile`，那会跳到审查页签（`session-timeline.tsx:326-336`）；外开的是第三个按钮（`:272-284`、`:496`）。文档工具元数据无论成败都带产物记录、没有成功位（`codepuppy-document.ts:167-170`），所以补了 `outcome`。
- **G7**：审查面的定位属性叫 `focusTarget`（`review-panel-view.tsx:42`），不是 `reviewTarget`。`turnDiffsOf` 有三个调用方，所以新增 `latestReviewTurnOf` 而不改它的签名。
- **G8**：`sort_key` 本来就不分大小写（`pivot_fields.py:78-80` 的 `casefold`），值身份直接用它；`refreshOnLoad` 的处理在 `_apply` 里已有（`slicer_pivot.py:182-189`），`prepare_save` 照它做。
- **G9**：`upgradePreservingPreferences` 经 `installPackage` 写入（`packages.ts:360-372`），合并只需在 `packages.ts:186` 一处。`catalogVersion` 在「目录取不到」与「目录里没有」两种情况下都返回 `undefined`（`ext-ipc.ts:739-744`），所以要改成三态返回。
- **G10**：`allowance-presentation.ts` 在 `renderer/` 根下，不在 `codepuppy-ui/` 下；`identityKey` 在 `codepuppy-ui/session-workspace/session-workspace-core.ts:71`。

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| 向 `@file-viewer/pptx` 上游提交字符引用修复 | 修好后可删除 L1 改写 | 外部仓库，不阻塞本设计 | 上游发布修复版本时 |
| docx、xlsx 也走 LibreOffice 高保真 | 可能改善版式保真 | 不在 owner 裁决范围 | 真机再报 docx、xlsx 版式问题时 |
| `office-preview` 缓存的容量管理 | 长期使用后磁盘占用增长 | 不自定上限（engineering-standards §6）；`cache/` 本身可清 | 有用户报告缓存占用时，交 owner 决定是否需要上限 |
| main `will-navigate` 拒绝非入口的 renderer 地址 | 多一层兜底 | 影响应用自身的路由与重载，需要另行核实 | renderer 侧分流之后仍出现窗口内导航 |
| `local-artifacts.ts` 迁入 `features/preview` | 目录归属更清楚 | Layer 迁移票的范围 | 对应 Layer 迁移时 |
| 识别 shell 写成的交付件 | `#1962` 那份 PPTX 就是 shell 写的，现在不进「本次产出」 | 要么解析任意 shell 命令，要么对工作区做前后差异，都超出 DESIGN-local-session-artifacts §4.1 的范围，需要另行设计 | 真机上 shell 写交付件成为常见形态时 |
| 对话模式里、路由会话页上开着模态框时，等待中的出网卡也交给窗口级宿主 | 这时停靠区被模态层置为 inert，卡看得见点不动 | 对话模式下会等出网批准的模态框今天没有找到实例（定制中心、设置、自动化都是独立模式）；为未见的情形加分支是投机 | 真机出现「对话里开着对话框、出网卡点不动」时 |

**R1 吸收表**

| 组 | 票 / R1 编号 | 改了哪些小节 | 对应裁决 |
| --- | --- | --- | --- |
| G1 随包第一方 MCP 绑定、Apps 准备 | `#1775` / R11 | §2.1（新增「`#1775` 的确定根因」「MCP Apps 视图…」两行）；§4.8（「先修绑定」与必有核验项、Apps 路径的 `sessionID` 与 `appCallID`）；§4.16「第一方 MCP 绑定」「可信准备关联」；§5「可信准备」；§6 | R11 |
| G2 出网卡观看者、层级、拒绝分态 | `#1956`、`#1757` / R4–R5 | §2.1（收件会话不是归属、`Result`、通知无原因、模态层级四行）；§4.2 全节重写（`viewer.tree`、`Result`、不看 `recipients`、窗口级宿主豁免、`EgressNotice.detail`、五句登记文本）；§4.16「出网批准状态机」「窗口级宿主位置与层级」「给模型的出网说明」；§6 | R4、R5 |
| G3 子会话审批与表单 | `#1954` / R1–R3 | §2.1（重连只列根、审批身份、`"global"` 桶、`when`、表单事件、目录头六行）；§4.1 全节重写（`trackTree` 并进引导、助手身份三步、`"global"`、`FormFieldsForm`、`form.asked` / `form.settled`、引导恢复、目录头）；§4.16 前五行；§5「通用表单」；§6 | R1、R2、R3 |
| G4 自动化路由与云作业结果 | `#1951` / R28 | §2.1（卸载路由、主引擎键、点击时读连接、云作业结果四行）；§4.9 重写（`handOffRoute`、路由定服务器、`primaryKey`、`CloudJobResultSheet`）；§4.11 首页登记式打开函数；§4.16「自动化运行记录与路由」「云作业结果宿主」；§5「换服务器的导航」；§6 | R28 |
| G5 PPTX 与右栏生命周期 | `#1964`、`#1977`、`#1936`、`#1962` / R14–R20、R25 | §2.2（每 sender 一个预览、结局靠读取、钉版 id、ext 执行环境、按需提取与内容类型表五行）；§4.11 推送四处、`__codepuppyOfficeSettled`、`missing`、按需提取；§4.12 内容类型表、`convertPdf` 作业根、缓存名、暂存视图与原子换手；§4.13 OPC 目标存在性；§4.16「原生载体状态与暂存」「围栏内转换」等；§5「高保真缓存与暂存」「Office 结局等待」；§6 | R16、R17、R18、R20、R25（R14、R15、R19 不变） |
| G6 交付卡、链接、右栏、导出 | `#1922`、`#1921`、`#1933`、`#1938` / R12–R13、R26 | §2.2（时间线自检截图、无成功位、正文点击、生图卡订正、右栏对象、导出默认路径六行）；§4.10「已检查」与时间线尾部；§4.11 命名、首页 `review` 可选、外层右栏对象、链接规范化、生图卡、`savedInWorkspace`；§4.16 相关行；§5「已检查摘要」；§6 | R12、R13、R20、R26 |
| G7 审查行内评论接线 | `#1958` / R23–R24 | §2.2（输入框发送与审核、审查回合身份两行）；§4.15 全节重写（`revision` 与认领、`source` 锚点与过期、拆分视图、`focusTarget` 带行、`AttachmentChip.onSelect`、输入框四处接线、`latestReviewTurnOf`）；§4.16 末四行；§5「评论」；§6 | R23、R24 |
| G8 切片器以缓存组重映射、排序后筛选 | `#1952` / R22 | §2.2（缓存合并与 `refreshOnLoad`、现成项规则、排序不重算隐藏三行）；§4.14 全节重写（`share_caches`、`rebuild_cache_group`、`sort_key`、`refreshOnLoad`、筛选重算与随行搬）；§4.16「透视重建、切片器与筛选」；§5；§6 | R22 |
| G9 包能力视图、云表单、安装渠道 | `#1955`、`#1724`、`#1945`、`#1935` / R8–R10 | §2.1（`packageDetail` 只查目录、契约字段名与保留控件、`queries.ts:40`、marketplace 键、整份替换元数据）；§4.5 重写（`InstalledPackageCapabilitiesV1`、账本只读 IPC）；§4.6（去前缀、中文标签、保留 code-review 与 office-report）；§4.7 重写（按键合并、读侧分类、三态 `catalogVersion`、`pluginKey`）；§4.16 相关行；§5；§6 | R8、R9、R10 |
| G10 路径与命名订正 | — | `allowance-presentation.ts` 改为 `renderer/` 根下（§2.1、§4.3、§4.16）；`identityKey` 指向 `codepuppy-ui/session-workspace/session-workspace-core.ts:71`（§4.15、§4.16）；`cloud-image-card.tsx:241-251`（§2.2、§4.11、§4.16）；输入框指向 `codepuppy-ui/codepuppy-composer.tsx:2106`（§4.15、§4.16）；`onOpenWorkspaceFile` / `openWorkspaceFile` 命名统一（§4.11 首段、R13）；本表 | R13 |

**R2 吸收表**

| 缺陷 | 票 / 裁决 | 改了哪些小节 |
| --- | --- | --- |
| 云作业交付项的「打开」登记在首页右栏，在会话页时它不存在；换目录会重置预览 | `#1951` / R28 | §2.1（`ChatMain` 互斥、一次性请求先例）；§4.9（`registerRunArtifactOpener` 由 `Window` 登记，`PreviewRequest` 放宽到 `RunArtifact`，取走的一方补工作区身份，交付项有就显示「打开」）；§4.11 首页不登记打开函数、⌘K 取走后 `preview.open`；§4.16「云作业结果宿主」；§6 |
| 入口只换键、不换数据源；交接不绑服务器 | `#1951` / R28 | §2.1（左栏、⌘K、通知的数据源是活动服务器；活动来源无服务器；`EngineGate` 直接改活动服务器）；§4.9（不变式、左栏与 ⌘K 数据源绑 `primaryKey`、`choose`、通知带键、活动胶囊先核实、`handOffRoute(serverKey, href)` 挂载时键不等即丢弃、重载位置只用于首次挂载）；§4.16「自动化运行记录与路由」；§5「换服务器的导航」；留档删去「左栏仍按自动化引擎列项目」一行（已由本条解决） |
| 豁免只覆盖层级与焦点进入：Tab 进不去，`containFocus` 抢焦点 | `#1956` / R4 | §2.1（焦点只在面板内循环）；§4.2（`modalExempt` 一个判据四处用、宿主首尾守卫与 `returnFocusToDialog`、`containFocus` 早返回、卡片退场交还焦点）；§4.16「窗口级宿主位置与层级」 |
