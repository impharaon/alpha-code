---
id: DESIGN-v033-plugins-preview-office
title: 0.3.3 审批 / 插件 / 自动化与产物 / 预览 / 办公保真（Wave 1 + Wave 2）技术设计
summary: 冻结 Wave 1 与 Wave 2 的跨层契约：窗口级待答请求投影（父会话汇总子会话提问与审批、未知表单走通用表单），出网批准按「谁在看」投影且拒绝分态；插件包安装前后同一份能力视图、云表单按输入契约生成、安装渠道与上游来源正交；视频可信准备关联三态、绝不静默发空；自动化运行记录区分本机会话与云作业；失败码保留主机名与平台登记码；交付集合合并本机写成与运行产物和云清单；首页与会话共用唯一预览、正文相对链接与生图卡进预览；PPTX 双引擎（原生补图表与字符引用、LibreOffice 就绪时转 PDF 并按内容哈希缓存）；Excel 重建透视时按值身份重映射切片器；审查行内评论进会话级状态并随发送序列化。
kind: tech-design
status: draft
spec: SPEC-desktop-ux-standardization
spec_version: 1
review:
  rounds: 0
  reviewed_sha: ""
  verdict: ""
owners: [owner]
last_reviewed: 2026-12-06
---

# DESIGN-v033-plugins-preview-office｜审批、插件、自动化与产物、预览、办公保真 技术设计

本文只记决定：跨 `packages/core`、`packages/ext`、`packages/ui-mac`（main、renderer、`resources/`）的契约、落点、失败语义及送审前裁决。改哪些文件、先后顺序和具体用例由实现会话按 `delivery-spec` §1 选定的执行计划决定。§3、§7 已退役，编号不复用。下文 `file:line` 均在本 worktree `9416ca7f66` 上读过。路径省略 `packages/ui-mac/src/` 前缀时写作 `main/…`、`renderer/…`、`shared/…`。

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
| 目录引导只列根会话；子会话不在 `state.session` 里 | `renderer/stores/engine-sync.tsx:201`（`roots: true`）、`:220`（整体替换） | 停靠区的子助手卡（`session-composer-dock.tsx:106-120` 按 `parentID` 过滤 `state.session`）在重新引导后看不到子会话；后代关系需要显式读取 |
| 引擎会话列表可按父会话过滤 | `packages/schema/src/session.ts:79-89`（`parentID: ID \| null`）；包装层只暴露 `roots`：`renderer/services/engine-client.ts:233-240` | 「列出某会话的子会话」已有协议能力，只需在包装层放开 |
| 提问卡提交前要求请求属于当前绑定会话 | `renderer/codepuppy-ui/session-workspace/session-question-card.tsx:65` | 父会话代答子会话的提问时会被这道检查拦下，规则需扩到「本会话或其后代」 |
| 提问卡在子会话页不被隐藏 | `session-composer-dock.tsx:231-240` 在 `:263` 的 `<Show when={childSession()}>` 之外 | 审计说「子会话页隐藏提问卡」不成立（§10 R1） |
| `form.created` 只认两种表单，其余**静默丢弃** | `renderer/services/engine-events.ts:188-193`；`renderer/services/engine-approvals.ts:14-30`（`metadata.kind === "question"`）；`renderer/services/engine-mcp-signin.ts:22-33`（`"mcp-elicitation"`） | 其他 `metadata.kind` 的表单没有任何呈现面 |
| `form.created` 的会话 id 在 `data.form.sessionID`，不在顶层 | `engine-events.ts:175-177` 只读 `data.sessionID` | 这类事件的目录只能来自帧上的 `location`，`directories.remember` 不会登记该会话 |
| 出网批准的「列出」会把**所有调用者**记成未归属卡片的观看者 | `main/network-egress-approval.ts:126-139`（`group.viewers.set`）；`main/network-egress-ipc.ts:19-24` | 隐藏的对话停靠区（`display: none`，`renderer/shell/app-shell.tsx:202` `keepAlive`）也在列出。定制中心发起的 OAuth 批准因此显示在看不见的对话里，这是 `#1956` 的根因 |
| 拒绝详情只取出权威方，没有取出原因类别 | `shared/egress-denial.ts:52-64`（`egressPolicyDenialOf`）；`EgressDenialDetail` 与 `egressDenialDescription` 已有四类 | 原因类别存在却没有传到卡片，所以 `#1757` 的四态只显示一句文案 |
| 引擎把网络层写进失败码前缀时**不带主机** | `packages/core/src/session/to-session-error.ts:57-60`；`packages/schema/src/codepuppy-net-failure.ts:208-220` | 回合失败卡 `turnNetCopy` 调 `netFailureCopy(row.netLayer)` 不传主机（`renderer/codepuppy-ui/session-timeline/cards/tool-cards.tsx:906-907`）；工具卡已经传主机（`:790`） |
| 前缀读回只留网络层码，非网络登记码被丢弃 | `renderer/services/engine-shapes.ts:343-347` | 平台登记码不经这条前缀（见下行），`#657` 的根因不在这里，但前缀里的非网络码确实丢了 |
| `route_usage_stopped` 走 `[failure_code=…]` 尾标与 JSON `code`，已被识别；但只在状态为 402 或缺失时才算数，且这一原因只给「换模型」一个动作 | `renderer/codepuppy-ui/allowance-presentation.ts:21`、`:93`（`platformFailureOf`）；`renderer/codepuppy-ui/session-timeline/timeline-model.ts:1167-1174`；`tool-cards.tsx:947` | 线路停收以其他状态返回时被当成普通错误；停收恢复后没有重试入口（§10 R6） |
| 连接器 `workspace` 类失败（含 `not-git`）一律算问题 | `renderer/extensions/connector-launch-presentation.ts:62-71`；`renderer/codepuppy-ui/background-problem-watcher.tsx:82-126` | 非 Git 文件夹进了全局问题条 |
| 已安装包详情没有云表单；「包含」一栏只有分类计数 | `renderer/extensions/extension-detail.tsx:150-379`（`InstalledPackageDetail`）、`:330-340`；安装前分支 `:606-618` 渲染 `CloudFormBox`、`:654-660` 渲染前提 | 安装前后是两份实现，`#1955` 与 `#1724` 是同一个缺口 |
| 市场卡片只显示描述，不显示前提 | `renderer/extensions/extension-hub.tsx:1498-1530`；`shared/catalog-package-view.ts:41-63` 有 `prerequisites.items` | `#1949` |
| 云流水线表单写死 docs 只收 `{ code }` | `renderer/extensions/cloud-form-box.tsx:283`（`PipelineEntryForm`）、`:401-409`；契约 `packages/codepuppy-kernel/src/plugin-package.ts:176-201` 的 `inputContract`；官方样例声明 `input.type`：`packages/codepuppy-kernel/test/official-cloud-samples.json:120-135` | 表单应按 `inputContract` 生成 |
| 来源搜索的资源没有取出 `refetch`，失败分支无重试 | `renderer/extensions/plugin-source-results.tsx:30`、`:50-52` | `#1950` |
| 非策展的目录安装包，来源被推导成 marketplace | `main/packages-store/queries.ts:54`（`ownership.curated ? catalog : sourceOf(...)`）；`main/package-source.ts:13-40`；更新检查只有 `unreachable \| no-source` 两种未知：`main/package-updates.ts:39-56`、`:72-78`；`main/install-from-source.ts:113-131` 返回 `{ kind: "catalog" }` 但不落库 | 「从哪个渠道装的」与「上游是谁」混在一个字段里 |
| 可信准备关联未成立时，调用**照常发出但 `_meta` 为空** | `packages/core/src/mcp/codepuppy-pinned-files.ts:118-143`（`withCall`：`!matched \|\| !input.preparation` 时 `run({})`）、`:114-117`（`listed()` 一旦驳回就再也翻不回来）、`:88-112`（ensure 无关联即 `INVALID_REQUEST`）；比对要求完全相等：`packages/core/src/mcp/codepuppy-first-party-mcp.ts:183-189`；MCP Apps 路径调用不带 preparation：`packages/core/src/mcp/index.ts:1635-1645` | 媒体服务在 `resources/video-mcp/assets.ts:98-104` 才以 `component_download_failed` 失败，已经远离根因 |
| 云自动化的运行记录把作业 id 写进 `sessionID` | `main/codepuppy-cloud-schedules.ts:203-209`；类型 `shared/automation-types.ts:15-26` | 打开历史时把作业 id 当会话 id 去找 |
| 本机自动化在独立引擎上跑；打开运行记录时把它加成一台服务器并设为活动 | `main/automation-engine.ts`；`renderer/shell/root.tsx:196-199`；`renderer/stores/engine-server.tsx:77-87`；鉴权头由 main 补：`main/windows.ts:263-269` | 路由带了 `serverKey`，但 `renderer/index.tsx:266-269` 只判它是否存在，不判它是否等于活动服务器，`:465-469` 的 `gone` 仍读活动服务器 |
| 费用提示不分本机与云 | `renderer/automations/automation-panel.tsx:416`、`:792`；`renderer/i18n/zh.ts:273` | `#1965` |
| 一句话解析的分隔符集合里没有全角「，；：」 | `shared/automation-nl.ts:66`（`od -c` 实测只有 ASCII `,` `;` `:`） | `#1592` |

### 2.2 Wave 2：产物、预览、办公

| 观察 | 证据 | 设计含义 |
| --- | --- | --- |
| 本机产物提取器已写好，但没有接到界面上 | `renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts:127-148`（`readLocalArtifacts`，已排除 `.document-output`，`util/src/codepuppy-document.ts:59`）；全仓唯一的引用是 `artifacts-core.ts:36` 的注释 | 「本次产出」只读运行产物（`renderer/features/preview/files-panel.tsx:144-231`），漏掉模型在本机写成的交付件 |
| 云清单只在本地清单为空时才去拉，且拉取失败被吞掉 | `files-panel.tsx:238`（`entries.length === 0` 短路，`.catch(() => undefined)`） | 下完一件后本地清单不再为空，兄弟云产物随之消失（`#1968`）；网络失败显示成空态（`#1971`） |
| 卡片派生已经按 id 合并本地与云（本地优先、云补缺） | `renderer/codepuppy-ui/artifact-workbench/workbench-core.ts:47-104`（`deriveCards`） | 合并规则现成，问题只在「拉不拉云清单」 |
| 「未落盘」重下只带 `{ id }` | `renderer/features/preview/preview-pane.tsx:189`（missing 态只回传名字和大小）、`:354`（`cloudMeta ?? { id }`）；`files-panel.tsx:249-252` 只在 cloud-only 时附 `cloudMeta` | `#1967`；描述符本在清单条目里（`deriveCards` 已把它放进 `downloadPayload`） |
| 正文里的 http 链接被全局拦截外开；相对链接没有拦截，按 renderer 地址解析后**在窗口内导航**，main 放行 renderer 地址 | `renderer/services/markdown-stream.ts:85-91`（只给 http(s) 加 `external-link`）；`renderer/index.tsx:179-185`；`main/windows.ts:257-261` | `#1921` R01「解析为 `oc://renderer/…`、整个对话消失」的确定因果 |
| 生图卡「查看大图」直接外开 | `renderer/codepuppy-ui/session-timeline/cards/cloud-image-card.tsx:272-284` | `#1921` R18 |
| 首页右栏仍是旧版：旧 `WorkspaceRightPanel` 加旧文件查看器 | `renderer/codepuppy-ui/home-right-panel.tsx:24-79`（`HomeRailFiles`）；会话页走 `SessionRightRail`：`session-workspace-shell.tsx:690` | 两套查看器，音视频能力不同（`#1933`） |
| 新文件面板列目录后不再刷新；旧面板订阅了文件变化 | `files-panel.tsx:73-85`；旧：`renderer/codepuppy-ui/session-rail/files/session-rail-files.tsx:167-171`；引擎事件翻译：`renderer/services/engine-events.ts:95-97`、`:199` | 导出由 main 直接写盘（`main/session-inspector-ipc.ts:124-142`，返回 `savedTo`），是否触发引擎监视取决于路径；面板需要两条刷新来源 |
| 原生预览开出来之前和装载过程中，没有任何加载状态 | `renderer/features/preview/native-slot.tsx:17-44`；`main/rail-preview-host.ts:557-561`（`loadURL` 只记日志）；状态类型无装载态：`shared/file-viewer.ts:110-119` | `#1936` |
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
| 审查行的「添加评论」按钮只调可选回调，生产挂载没有接 | `renderer/codepuppy-ui/session-rail/review/review-panel-view.tsx:106-111`、`:36`；`renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx:218-219`；行形状：`review-core.ts:24-29` | `#1958` |
| 发送时非 synthetic 的文本 part 按 `\n` 拼接成一段正文；提及的位置相对用户正文的起点 | `renderer/services/engine-shapes.ts:63-80`（`toPrompt`）；`renderer/codepuppy-ui/composer-state.ts:362-373`（`buildPromptRequest` 的 `extraParts`） | 评论块作为追加在后面的文本 part，不会移动提及的位置 |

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
  sessionID: string       // 发起请求的会话，可能是子会话
  directory: string       // 请求所在目录 store
  createdAt: number
}
export interface PendingRequests {
  /** 本会话及全部后代上的待答请求，按 createdAt 升序；只含已引导好的目录 store 里的请求。 */
  forTree(rootSessionID: string): readonly PendingRequestRef[]
  /** 会话的后代 id（深度优先，自身除外）。 */
  descendants(sessionID: string): readonly string[]
  /** 本会话是否为 ancestor 的后代或本身（提交前校验用）。 */
  within(ancestorID: string, sessionID: string): boolean
}
export function createPendingRequests(sync: EngineSync): PendingRequests
```

- **后代索引**：唯一来源是会话记录上的 `parentID`，由 `session.created`、`session.updated` 事件和显式子会话读取共同维护。目录 store 只列根会话（`engine-sync.tsx:201`），所以停靠区绑定到某会话时，用 `client.session.list({ directory, parentID })` 读一次它的子会话，按层递归。`engine-client.ts:233-240` 的包装层放开可选参数 `parentID?: string`，协议能力见 `schema/src/session.ts:79-89`。深度沿用 `SCOPE_ANCESTRY_MAX_DEPTH`（`artifacts-core.ts`），访问集合防环。子会话记录合并进同一目录 store 的 `session` 列表，按 id 去重，不另开字段。这样 `:106-120` 的子助手卡在重新引导后也成立。
- **停靠区**：`question`、`pendingApprovals`、`elicitations` 三个 memo 改读 `forTree(bound.sessionID)`。显示顺序沿用现状：提问在前，连接器提问其次，普通审批再次。子会话的请求在卡头标出来源，文案复用 `codepuppy.session.childTitle` 加子会话标题，不另建文案键。子会话页照常只显示自己这棵子树。
- **提交校验**：`session-question-card.tsx:65` 从 `request.sessionID !== bound.sessionID` 改为 `!within(bound.sessionID, request.sessionID)`。回复仍按 `request.sessionID` 发（`engine-approvals.ts:247-252` 不变）。审批与连接器提问的提交函数做同样的放宽。
- **表单路由**：`engine-events.ts:188-193` 的顺序是 `toQuestion`，再 `toMcpElicitation`，最后是**通用表单**。通用表单发出 `form.asked { sessionID, requestID, title, fields, metadata }`，落进目录 store 的新键 `state.form[sessionID]`，用 `features/session-dock` 已有的 `SchemaForm`（`design-system/patterns/form.tsx:48`）渲染，回复走 `form.replied` / `form.cancelled` 的现有路径（`:194-198`）。`fields` 解析不出来时显示「这个请求暂时无法在这里填写」，配一个取消按钮，不静默丢弃。`form.created` 的会话 id 取 `data.form.sessionID`，用于 `directories.remember`；目录仍以帧上的 `location` 为准。
- **不做**：不新建审批状态机，不改引擎表单协议，不把子会话的请求复制到父会话的 store。

### 4.2 出网批准按「谁在看」投影，拒绝分态（`#1956`、`#1757`）

**原则**：main 只持有一份批准状态机，即 `main/network-egress-approval.ts`，不为 OAuth 另建一份（brief 约束）。改动只在 main 判定「谁在看」的方式，以及 renderer 的呈现位置。

```ts
// shared/network-egress-wire.ts 增
export type EgressViewer =
  | { kind: "window" }                     // 窗口级宿主：当前不在对话模式时的唯一观看者
  | { kind: "session"; session: SessionRef } // 对话模式下、正在看这段会话的停靠区
export interface NetworkEgressApi {
  listApprovals(input: { viewer: EgressViewer }): Promise<readonly EgressApproval[]>   // 取代 { session }
}
```

- **观看者规则**：`listApprovals` 只把**明确声明的观看者**记为未归属卡片的 viewer（替代 `:126-139` 里「列出即观看」的做法）。归属到某个会话的卡片（`attribution.session`）只交给该会话的 session viewer。未归属的卡片在对话模式下交给当前可见会话，其余模式交给 window viewer。
- **谁调用**：
  - 对话停靠区只在 `shellMode() === "chat"` 且本会话是当前路由会话时，以 session viewer 列出，其他时候不列。这样 `display: none` 的停靠区不会再登记为观看者。
  - `AppShell` 增加一个窗口级出网宿主，渲染在主区顶部的提示区，复用 `NetworkEgressCard`（`renderer/codepuppy-ui/network-egress-card.tsx`），只在非对话模式下以 window viewer 列出。
  - 两处都不新增批准步骤，卡片和按钮不变。
- **拒绝分态**：`egressPolicyDenialOf`（`shared/egress-denial.ts:52-64`）的返回值增加 `detail: EgressDenialDetail | undefined`，从同一行文本里解析，不另开通道。`EgressNotice` 已有 `waiting | denied | timed-out | unavailable | allowed` 五态。卡片和回合失败卡的文案按下表选取，文案键在 `codepuppy.network.*` 下按态补齐，不新增界面元素。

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
- **不做**：不在客户端维护平台登记码的第二份表。`platformFailureOf`（`allowance-presentation.ts:93`）仍是唯一读法。

### 4.4 连接器「不适用」不算问题（`#1931`）

- `connector-launch-presentation.ts:62-71` 中 `workspace` 类失败按子原因区分：`not-git` 判为**不适用**（`problem: false`），其余 workspace 失败仍判为问题。
- 不适用只在该连接器的详情或审查面板内说明（现有文案），不进 `background-problem-watcher.tsx:82-126` 的全局问题条。

### 4.5 插件包能力视图：安装前后同一份（`#1955`、`#1724`、`#1949`）

```ts
// renderer/extensions/package-capabilities.tsx（新，features 内部组件，不出包）
export type PackageCapabilitiesInput = {
  packageId: string
  /** 来自 extIpc.packageDetail(packageId)；安装前后同一个读口。 */
  view: CatalogPackageViewV1
  /** 已安装时传：工具策略清单（tool-policy inventory），用于 MCP 发现的工具名。 */
  inventory?: ToolPolicyInventoryV1
  directory?: string
}
export function PackageCapabilitiesSection(props: PackageCapabilitiesInput): JSX.Element
```

- **单一视图**：`InstalledPackageDetail`（`extension-detail.tsx:150-379`）与安装前的包详情分支（`:482` 起）都渲染这一个组件。数据一律来自 `extIpc.packageDetail(packageId)`。已安装详情不再依赖 `extension-hub.tsx:2507` 从目录列表里找出的 `view`：包已下架时 `view` 为空，组件显示「目录里已没有这个包的说明」，不影响已安装的能力。
- **内容**：
  - **云表单**：渲染 `view.cloudEntries ?? view.cloud` 的全部条目（`#1955`），沿用 `CloudFormBox`。
  - **组件**：按类型分组列出**名字**（skill、agent、command、MCP 服务），替代计数（`#1724`）。
  - **MCP 工具**：已安装时列出 `inventory` 里归属该包的工具名，读口是现有的 `window.api.toolPolicy.inventory({ directory })`（`:177-191`）；未连上时显示服务名与状态。
  - **前提**：`prerequisites.items` 全部列出，每项一个徽标（`required` 区分「必需」与「可选」），**不截断**。
- **市场卡片**（`extension-hub.tsx:1498-1530`）：描述下方加一行前提徽标，复用同一个徽标组件。徽标超出卡片宽度时换行，不截断（`#1949`）。

### 4.6 云表单按输入契约生成；来源搜索可重试（`#1945`、`#1950`）

- `PipelineEntryForm`（`cloud-form-box.tsx:283`）的字段**全部**由 `CloudPipelineBehavior.inputContract` 生成（`plugin-package.ts:176-201`），删除 `:401-409` 的 docs 特例：
  - 每个 `{ field, description, required }` 生成一个文本字段，标签是 `field`，说明是 `description`；
  - `required` 字段为空时提交按钮禁用，并显示 ADR-057 的 `DisabledReason`；
  - 可选字段留空就不出现在提交载荷里，平台用自己的默认值（官方样例 `input.type` 的说明「未指定时使用 readme」就是这个语义）。
- 想要下拉选择的发布方改用 cloud@1 的 `fields`（`CloudFieldV1` 的 `select`），由已有的 `DescribedForm` 渲染。客户端不按字段名猜控件类型。
- 来源搜索（`plugin-source-results.tsx:30`）从 `createResource` 取出 `refetch`。整体失败（`:50-52`）与单个来源失败（`:53-59`）的提示都带「重试」，重试同一查询。

### 4.7 安装渠道与上游来源正交（`#1935`）

```ts
// shared/package-install-metadata.ts 增（严格解码，未知键仍拒）
export type PackageInstallChannel =
  | { kind: "catalog"; catalogId: string }   // 经 /catalog/v2 目录安装
  | { kind: "source"; source: PackageSourceV1 } // 经来源搜索 / 本机目录安装
export type PackageInstallMetadata = {
  commandSource?: …; mcpVersions?: …; linkView?: …   // 现有字段不变
  installChannel?: PackageInstallChannel
}

// shared/plugin-install.ts —— PackageUpdateCheckV1 的未知原因
export type PackageUpdateUnknownReason = "unreachable" | "no-source" | "not-listed"
```

- **写入**：目录安装提交时（`main/packages-store/catalog.ts:59`，经 `main/package-admission.ts:147-155`），在同一事务里写入 `installChannel: { kind: "catalog", catalogId }`。来源安装写入 `{ kind: "source", source }`。
- **读出**：`queries.ts:54` 的 `source` 从 `installChannel` 推导：catalog 渠道一律是 `{ kind: "catalog" }`，不再看 `ownership.curated`；没有 `installChannel` 的行沿用现推导。上游来源（manifest 的 `source`）另外作为 `upstreamOrigin` 字段只用于展示。
- **更新检查**（`main/package-updates.ts`）：
  - catalog 渠道一律对照目录检查。`catalogVersion`（`main/ext-ipc.ts:730-745`）返回 `{ listed: true; version } | { listed: false }`。
  - 目录里没有这个包，记为 `not-listed`（「目录里已下架」）；拉取失败才记 `unreachable`。
  - marketplace 来源不再按 `displayName` 猜包（`:39-56`），只按来源身份比对。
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
- **MCP Apps 路径**（`packages/core/src/mcp/index.ts:1635-1645`）调用受管工具时，同样经 `tool/mcp.ts:95-107` 的方式构造 preparation（`callID` 用应用调用自己的 id）。构造不了就按「preparation 缺」拒绝，不发空 `_meta`。
- **不做**：不放宽 `listsDeclaration` 的完全相等比对，不在媒体服务里补关联，不新增接管文件。

### 4.9 自动化：运行记录寻址、费用文案、中文分隔符（`#1951`、`#1965`、`#1592`）

```ts
// shared/automation-types.ts
export type AutomationRunTarget =
  | { kind: "local-session"; engine: "automation"; sessionID: string }
  | { kind: "cloud-job"; jobId: string }
export type AutomationRunRecord = {
  at: number; status: …; durationMs?: number; runDir?: string; summary?: string; reasonCode?: string
  target?: AutomationRunTarget        // 取代 sessionID / enginePurpose；缺席 = 这次没有可打开的结果
}
```

- **写入**：`main/automation-scheduler.ts:322`、`:347` 写 `local-session`。`main/codepuppy-cloud-schedules.ts:203-209` 写 `cloud-job`，不再把作业 id 写进会话字段。旧记录不迁移，缺 `target` 即不可打开（原则 6）。
- **打开本机会话**：
  - `AutomationRunOpener`（`renderer/automations/automation-state.ts:62-76`）对 `local-session` 依次做三件事：先 `setShellMode("chat")`（`shell/mode.ts:15-19`，唯一写入口），再加入自动化引擎服务器（`root.tsx:196-199`，`server.add` 已经设为活动），最后导航到 `hrefFor.session(key, sessionID)`。
  - `renderer/index.tsx:266-269` 的会话解析在 `route.serverKey` 与活动服务器不同时，先切活动服务器（`engine-server.tsx:77-87` 的现有能力），切完再解析。`:465-469` 的 `gone` 只在路由服务器已是活动服务器、且引导完成后才判定。
  - 鉴权头仍由 main 的 `onBeforeSendHeaders` 补（`main/windows.ts:263-269`），renderer 不持有口令。
- **打开云作业**：`cloud-job` 打开该任务的云作业详情与产物，即现有的云任务结果面，不打开会话。没有结果面可用时，按钮不显示。
- **费用文案**：`automation-panel.tsx:416`、`:792` 按任务的 `execution` 选文案，`local` 用 `codepuppy.auto.platformCost`，`cloud` 用 `zh.ts:351-355` 已有的云端键；全局提示行在两种任务都有时两句都显示。
- **分隔符**：`shared/automation-nl.ts:66` 的 `stripPrompt` 字符集补全角的「，」「；」「：」，与已有的「。」「、」并列。

### 4.10 交付集合：本机写成 ∪ 运行产物 ∪ 云清单（`#1922`、`#1967`、`#1968`、`#1971`）

```ts
// renderer/features/preview/turn-deliveries.ts（新，features/preview 内部纯核 + 资源）
export type DeliveryEntry =
  | { origin: "local-write"; path: string; name: string; writtenAt: number; sessionID: string; partID: string; checked: boolean }
  | { origin: "run"; runId: string; card: ArtifactCard }          // deriveCards 的结果，含 cloud-only
export type CloudListState = { status: "ok" } | { status: "failed"; message: string; retry: () => void }
export type TurnDeliveries = {
  local: { status: "ok"; entries: readonly DeliveryEntry[] } | { status: "failed"; message: string }
  runs: ReadonlyArray<{ runId: string; entries: readonly DeliveryEntry[]; localFailure?: string; cloud: CloudListState }>
}
```

- **本机写成**：「本次对话」范围接上 `readLocalArtifacts`（`local-artifacts.ts:127-148`）。刷新触发器用 `localArtifactsRevision`（`:154-178`），数据仍读全量（不把分页窗口当数据源，沿用该模块的约定）。
  - `.document-output` 下的自检图在提取器里已经排除，本设计不改这条规则。
  - `checked` 的含义：路径来自第一方文档工具回执（`candidatesOf` 的 `isDocumentTool` 分支）为 `true`，来自 `write`、`patch` 为 `false`。卡片据此显示「已检查」或「未经结构检查」两种事实，用于 §4.13。
  - 「项目全部」范围不扫会话（成本不可控），只列运行产物，与现状一致。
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

- **首页**（`#1933`）：`HomeRightPanel` 改挂 `SessionRightRail`，与会话页同一个组件，审查页签不显示。`PreviewStore` 由首页按项目身份持有，换项目就 `reset`。
  - 旧的 `WorkspaceRightPanel`、`HomeRailFiles` 以及二者与新页签之间的双向同步退役（`session-workspace-shell.tsx:646-667` 的面板↔页签 effect 只剩会话页内部这一处）。
  - ⌘K 文件结果改为直接 `preview.open({ kind: "WorkspaceFile", … })`。
- **正文链接**（`#1921`）：`RichMarkdown` 的点击处理增加链接分流，判定顺序固定：
  1. `[data-seek]` 时间点，现状；
  2. `a.external-link`（http/https）交给全局拦截（`index.tsx:179-185`），现状；
  3. `mailto:` 交给 main 外开；
  4. 其余 `href` 一律 `preventDefault`，按当前会话的工作区目录解析为相对路径（去掉 `#`、`?`，解码，拒绝越出工作区），通过新的 prop `onOpenWorkspaceFile(relPath)` 交给宿主，宿主调用 `preview.open`；
  5. 解析失败时不导航，在链接旁显示一次性提示「这个链接指向的文件不在当前项目里」。

  不再让任何链接在窗口内导航。`main/windows.ts:257-261` 的放行规则不改，由 renderer 侧兜住（§10 R12）。
- **生图卡**：「查看大图」（`cloud-image-card.tsx:272-284`）改走时间线 intents 的 `openFile` / `focusArtifact`：工作区文件开成 `WorkspaceFile`，运行产物开成 `RunArtifact`。「用其他应用打开」保留为第二个按钮。
- **文件列表刷新**（`#1938`）：`WorkspaceFiles` 有两条刷新来源。
  - 订阅 `sync.on` 的 `file.watcher.updated`（`engine-events.ts:95-97`、`:199`）；
  - 订阅会话导出回执：`session-inspector` 的导出成功后，在窗口事件里广播 `{ directory, savedTo }`，`savedTo` 落在当前工作区内即刷新。
  - 刷新只重读**当前目录**，保留路径、滚动和选中（以节点路径为键）。同一帧里的多个事件合并成一次重读。
- **原生载体单一实现与加载态**（`#1936`）：

  ```ts
  // shared/file-viewer.ts —— RailPreviewStatus（ok 分支）增
  load: "loading" | "ready" | "failed"   // main 由 did-finish-load / did-fail-load 维护
  loadFailure?: { code: number; description: string }
  ```

  - 工作区文件与产物的原生载体合成一个组件：`renderer/features/preview/native-document.tsx`（新）。它负责打开、加载态、Office 结局，以及 §4.12 的双引擎切换。`ArtifactRailPreview`（`preview-pane.tsx:285-351`）与 `OverlayRegion`（`file-viewer-view.tsx:371`）都改为调用它。
  - `load === "loading"` 时，`NativeSlot` 上方叠加 `Skeleton`，原生视图在 `ready` 后才由协调器显示。`failed` 时显示 `InlineNotice`，带具体原因与重试。
  - 状态改为由 main 推送 `rail-preview-status-changed { previewId }`，renderer 收到后读一次，取代 250 ms 轮询。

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
- **条目数上限**：删除 `OOXML_LIMITS.maxEntries` 这一单独的拒绝条件（`shared/ooxml.ts:10`、`:537-538`）。条目数已受 `maxCompressedBytes` 下的中央目录字节约束，解压成本受 `maxUncompressedBytes`、`maxEntryUncompressedBytes`、`maxCompressionRatio`、`maxInflateMilliseconds` 约束。其余上限不变。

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
  | { ok: true; previewId: string }                      // kind "pdf"，打开后隐藏，等待认领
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
  - ext 注册插件 RPC `codepuppy.document-preview`，方法 `convertPdf({ path, sourceSha256 })`，沿用 `context.rpc.register` 与 `tool-policy-client.ts` 的调用方式。
  - 执行复用 `runDocumentPython` 的 `render` 操作，`render.json` 增加 `purpose: "preview"`。`render_document.py` 据此在 PDF 生成后就返回，跳过模板对照与逐页栅格化，返回 `{ status: "converted", pdfPath, pdfSha256 }`。
  - 超时沿用 `document-render.ts:175` 的现值，不另设新值。
  - main 校验 `pdfPath` 经 `realpath` 后在 ext 的 job 根之内、以 `%PDF-` 开头、sha256 与回执相同，校验方式照抄 `main/document-runtime.ts:105-109`。
- **缓存（main）**：
  - 位置是 `USER_DATA_LAYOUT.cache` 下新增的 `officePreview: "cache/office-preview"`（`main/user-data-layout.ts:4`、`:46`），属 ADR-052 的可重建层。
  - 键为 `<sourceSha256>.<libreofficePinId>.pdf`；先写临时文件，再原子改名。
  - 命中时 `openHighFidelity` 直接以 `pdf` 载体打开，不调用 ext。
  - 不设条数或容量上限，清理走现有的缓存与数据清理入口（§10 R18）。
- **渐进切换**（`native-document.tsx` 内）：
  - `plan` 为 `pdf/cached` 时只开 PDF，没有原生这一步。
  - 为 `pdf/未缓存` 时先开原生载体，同时后台 `openHighFidelity`；成功且 PDF 载体 `load === "ready"` 后，`NativeSlot` 的 `targetId` 换到 PDF，旧的原生预览随认领释放并关闭。切换前读者一直看着原生预览。
  - 转换失败时保留原生预览，不报错卡，只记日志。只有原生结局 `missing` 非空时才显示上面的提示，提示里不提 LibreOffice。
  - 预览被关闭或替换时，以 `AbortSignal` 取消在途转换。
- **只做 PPTX**：docx 与 xlsx 不走本通道（裁决只覆盖 PPTX）。

### 4.13 办公交付结构检查与两处细节（`#1962`、`#1937`、`#1972`）

- **OPC 关系完整性**（`#1962`）：
  - 唯一权威是 `render_document.py`，即文档工具 `codepuppy_document` 的校验链。`kind == "pptx"` 时，在现有的部件检查（`:312-316`）之后补三条：`ppt/_rels/presentation.xml.rels` 至少引用一个 `slideMaster`；每张幻灯片的 rels 引用一个 `slideLayout`；每个母版的 rels 引用一个 `theme`。
  - 任一条不满足时，以 `RenderFailure('structure', '<缺少什么>')` 失败；ext 的 `RenderResult.failed.code` 增加 `structure`。模型据此当场修好，再交付。
  - 经 `write`、`patch` 写成的办公文件，在交付卡上如实显示「未经结构检查」（§4.10 的 `checked: false`）。shell 写成的文件不在本机写成的识别范围内（DESIGN-local-session-artifacts §4.1 的三条来源），只在「全部」里可见，本设计不扩大这个范围（留档）。两种情况都不拦截，也不另写一份 TS 检查（K2）。
  - 随包的办公技能里要求经文档工具交付的那一段已有，本设计不改技能。
- **i18n 模板**（`#1937`）：`zh.ts:1180` 与 `en.ts:1200` 改为 `{{reason}}`。字典的唯一占位文法是 `{{name}}`（`i18n/index.ts:167`），字典值里出现不属于 `{{ }}` 的 `{identifier}` 一律判为错误，由现有的 i18n 字典检查执行（同一测试族，不新开门）。
- **分页截图滚动条**（`#1972`）：`document-chromium.ts` 在分页分支第一次 `capturePage` 之前调用一次 `contents.insertCSS("html{scrollbar-width:none}::-webkit-scrollbar{display:none}")`。只作用于这个离屏捕获页面，不影响用户可见的预览。

### 4.14 Excel：透视重建时按值身份重映射切片器（`#1952`）

- **不变量**：凡是替换已有透视缓存的路径，即 `pivot_rebuild.rebuild`（`pivot_rebuild.py:35-49`）及其两个调用方（`codepuppy_office/excel.py:79-101` 的 `prepare_save`、`slicer_pivot.py:185-192`），都在**同一次保存**内完成三件事：
  1. 重建前，记下引用该 `cacheId` 的每个切片器缓存的选择，以及透视字段的隐藏项，按 `(字段名, 值身份)` 记，值身份沿用 `pivot_fields.item_text` 的文本化规则；
  2. 重建后，按新缓存的共享项把选择映射回新下标，写回切片器缓存的 items 与透视字段的 hidden 标记；
  3. 旧选择中有值在新缓存里已不存在时，该值从选择中移除，在编辑结果的 `diagnostics` 里记一条 `slicer-item-removed`，带字段名与值。
- **单点**：映射只在 `rebuild` 内部做（它同时拿得到旧缓存与新缓存），两个调用方都不另写。表格切片器（`slicer_table`）以行可见性为准、不涉及缓存下标，不在本条范围。
- **结果**：排序后切片器仍选中 Q2、Q4，透视合计 15,000 不变，保存后重开一致（`#1952` 的期望）。

### 4.15 审查行内评论（`#1958`；owner 裁决 2026-12-06）

```ts
// renderer/stores/session-review-comments.ts（新，session 级；ADR-056 决定 4）
export type ReviewLineComment = {
  id: string                                  // 客户端生成，稳定
  file: string                                // 工作区相对 POSIX 路径（审查卡的 file）
  side: "new" | "old"                         // add/context 行 = new，del 行 = old
  line: number                                // 对应侧的行号（ReviewLine.newLine / oldLine）
  kind: "add" | "del" | "context"
  snippet: string                             // 该行文本，原样（ReviewLine.text）
  hunk?: string                               // 所在改动块的 unified diff 片段（审查已持有的 patch 中截取）
  note: string                                // 用户写的评论，非空
  createdAt: number
}
export interface SessionReviewComments {
  list(sessionKey: string): readonly ReviewLineComment[]
  add(sessionKey: string, comment: Omit<ReviewLineComment, "id" | "createdAt">): ReviewLineComment
  update(sessionKey: string, id: string, note: string): void
  remove(sessionKey: string, id: string): void
  /** 发送成功后清掉本次带上的那些（按 id），发送失败不清。 */
  consume(sessionKey: string, ids: readonly string[]): void
}
// sessionKey = 会话身份三元组键（与 sessionDraftStash 同一 identityKey）
```

- **存放**：
  - 与草稿暂存（`renderer/stores/session-drafts.ts`）同级，单独一个 store，不塞进 `ComposerDraftSnapshot`。草稿暂存有 LRU 容量，而评论是用户写下的内容，**不设条数或容量上限**。
  - 切换页签、离开对话、重挂工作区都不丢。应用重启后不保留，与草稿一致。
- **行内编辑**：
  - 生产挂载接上 `onLineComment`（`codepuppy-session-workspace.tsx:218-219`）。
  - 点「+」时在该行下方展开行内编辑器（ADR-057 的 `Textarea`）：⌘/Ctrl+Enter 确认，Esc 取消，空内容不能确认。
  - 已确认的评论在行下方常驻显示，可编辑、可删除。同一行可以有多条评论。
  - 统一视图与拆分视图都可评论，拆分视图按所在列定 `side`。
- **输入框上下文条**：composer 停靠区显示与评论同步的可移除标签，复用 `AttachmentChip`（`design-system/rich/composer.tsx:59`），文字为 `file.ts:42 · "<note 前 24 个字>"`。点叉等于 `remove`，点标签本身跳到审查页签里的那一行。
- **序列化**：
  - 发送时，若本会话有评论，`buildPromptRequest` 的 `extraParts` 末尾追加**一个**非 synthetic 文本 part，经 `toPrompt` 拼在用户正文之后，不影响提及的位置。
  - 发送成功后 `consume` 这些 id，失败则保留。
  - 斜杠命令发送不带评论。
  - 格式固定如下：

  ```text
  <review-comments>
  - path/to/file.ts:42 (new, add)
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

「开口」指本设计决定新增或改变的可调用面；其余都是消费方可以合法调用的既有符号。

| 依赖的能力 | 消费方 | 现有符号（file:line） / 开口 |
| --- | --- | --- |
| 目录 store 中的请求 | stores | `renderer/stores/engine-sync.tsx:115-129`（reduce）、`:372-375` `directory()`、`:367-370` `on` |
| 列出子会话 | stores | 协议 `packages/schema/src/session.ts:79-89`；**开口**：`engine-client.ts:233-240` `session.list({ parentID })` |
| 待答请求树投影 | features / codepuppy-ui | **开口**：`stores/pending-requests.ts`（§4.1） |
| 表单投影与回复 | services | `services/engine-events.ts:188-198`；`services/engine-approvals.ts:14-30`、`:247-252`；`services/engine-mcp-signin.ts:22-33`；**开口**：`form.asked` 事件与 `state.form`（§4.1） |
| 通用表单渲染 | features/session-dock | `design-system/patterns/form.tsx:48` `SchemaForm` |
| 出网批准状态机 | main | `main/network-egress-approval.ts:126-139`；`main/network-egress-ipc.ts:19-24`；**开口**：`listApprovals({ viewer })`（§4.2） |
| 窗口级宿主位置 | shell | `renderer/shell/app-shell.tsx:83`、`:202`（`keepAlive`）；`renderer/shell/mode.ts:13-19` |
| 拒绝原因类别 | shared | `shared/egress-denial.ts:52-64`；**开口**：`egressPolicyDenialOf().detail` |
| 失败码前缀 | schema / core / renderer | `packages/schema/src/codepuppy-net-failure.ts:208-220`；`packages/core/src/session/to-session-error.ts:57-60`；**开口**：`host` 段（§4.3） |
| 失败投影与文案 | renderer | `services/engine-shapes.ts:343-358`；`codepuppy-ui/net-failure-copy.ts:34`、`:39`；`session-timeline/cards/tool-cards.tsx:906-907`、`:947`；`session-timeline/timeline-model.ts:1167-1174`；`codepuppy-ui/allowance-presentation.ts:93` |
| 连接器呈现 | extensions | `extensions/connector-launch-presentation.ts:62-71`；`codepuppy-ui/background-problem-watcher.tsx:82-126` |
| 包详情数据 | extensions | `extIpc.packageDetail`（`extension-detail.tsx:482` 起）；`shared/catalog-package-view.ts:41-63`；`window.api.toolPolicy.inventory`（`extension-detail.tsx:177-191`）；**开口**：`PackageCapabilitiesSection`（§4.5） |
| 云表单契约 | extensions | `packages/codepuppy-kernel/src/plugin-package.ts:176-201`；`extensions/cloud-form-box.tsx:283` |
| 包账本写入与查询 | main | `main/packages-store/catalog.ts:59`；`main/package-admission.ts:147-155`；`main/packages-store/queries.ts:40`、`:54`；`shared/package-install-metadata.ts`；**开口**：`installChannel`、`not-listed`、`catalogVersion` 判别返回（§4.7） |
| 可信准备关联 | core | `packages/core/src/mcp/codepuppy-pinned-files.ts:88-143`；`codepuppy-first-party-mcp.ts:152-189`；`mcp/client.ts:422-426`、`:731`、`:807-829`；`tool/mcp.ts:95-107`；`mcp/index.ts:1366-1369`、`:1635-1645`；**开口**：三态与两个拒绝码（§4.8） |
| 自动化运行记录 | main / renderer | `shared/automation-types.ts:15-26`；`main/automation-scheduler.ts:322`、`:347`；`main/codepuppy-cloud-schedules.ts:203-209`；`automations/automation-state.ts:62-76`；`shell/root.tsx:196-199`；`stores/engine-server.tsx:77-87`；`renderer/index.tsx:266-269`、`:465-469`；**开口**：`AutomationRunTarget` |
| 本机产物提取 | features/preview | `codepuppy-ui/session-rail/artifacts/local-artifacts.ts:127-148`、`:154-178` |
| 运行产物与云清单 | features/preview | `features/preview/files-panel.tsx:233-239`；`codepuppy-ui/artifact-workbench/workbench-core.ts:47-104`；`window.api.cloud.artifacts`（`preload/index.ts:429`）；**开口**：`TurnDeliveries`（§4.10） |
| 云下载载荷 | features/preview | `preload/types.ts` `downloadArtifact`；`features/preview/preview-pane.tsx:180-190`、`:353-354`；**开口**：`RunArtifact.cloudMeta` 接受描述符 |
| 预览来源与历史 | features | `features/preview/preview-history.ts`（`PreviewSource`）；`features/preview/preview-store.ts:11`、`:30` |
| 首页右栏 | codepuppy-ui | `codepuppy-ui/home-right-panel.tsx:24-79`；`features/preview/session-right-rail.tsx:23` |
| 正文链接 | features/timeline | `features/timeline/rich-markdown.tsx:123-129`；`services/markdown-stream.ts:85-91`；`renderer/index.tsx:179-185`；**开口**：`RichMarkdownProps.onOpenWorkspaceFile` |
| 生图卡动作 | codepuppy-ui | `session-timeline/cards/cloud-image-card.tsx:272-284`；`session-timeline/cards/timeline-intents.ts:68-73` |
| 文件变化与导出回执 | features/preview | `services/engine-events.ts:95-97`、`:199`；`main/session-inspector-ipc.ts:124-142`、`:182-185`；**开口**：导出完成的窗口事件 |
| 原生载体状态 | main / features | `main/rail-preview-host.ts:551-561`、`:622-667`；`shared/file-viewer.ts:110-119`；`features/preview/native-slot.tsx:17-44`；**开口**：`load`、`rail-preview-status-changed`、`native-document.tsx` |
| PPTX 图表能力 | office-preview | `@file-viewer/pptx` `dist/index.d.ts:5` `registerPptxChartLibraryLoader`；`src/office-preview/index.ts:63-80`；**开口**：新依赖 `@file-viewer/capability-pptx-charts@3.0.0` |
| worker 构建 | scripts | `scripts/build-office-preview.ts:29-39`；**开口**：L1 构建期改写（恰好命中一次） |
| OOXML 结构门 | shared | `shared/ooxml.ts:8-17`、`:537-538` |
| LibreOffice 就绪 | main | `main/runtimes-ipc.ts:59-86` |
| 围栏内转换 | ext | `packages/ext/src/document-render.ts:114-131`、`:352-378`；`packages/ext/src/document-process.ts:9-21`；`resources/document-runtime/render_document.py:301-405`；**开口**：RPC `codepuppy.document-preview/convertPdf`、`render.json.purpose` |
| main 调 ext | main | `packages/ext/src/policy/index.ts:489`；`main/tool-policy-client.ts:35`、`:102` |
| 缓存路径 | main | `main/user-data-layout.ts:4`、`:46`、`:58`；**开口**：`officePreview` 条目 |
| 产物 PDF 核验 | main | `main/document-runtime.ts:105-109` 的模式 |
| 分页截图 | main | `main/document-chromium.ts:244-256`；Electron `WebContents.insertCSS` |
| i18n 模板 | renderer | `renderer/i18n/index.ts:167`；`renderer/i18n/zh.ts:1180`；`renderer/i18n/en.ts:1200` |
| 透视重建 | office-excel | `codepuppy_office/excel.py:79-101`、`:231-236`；`excel_mcp/operations/pivot_rebuild.py:35-49`；`pivot_cache.py:17`；`slicer_pivot.py:185-192`；`slicer_manage.py:64` |
| 审查行意图 | codepuppy-ui | `session-rail/review/review-panel-view.tsx:36`、`:106-111`；`session-rail/review/review-core.ts:24-29`；`session-workspace/codepuppy-session-workspace.tsx:218-219` |
| 会话级 store 键 | stores | `renderer/stores/session-drafts.ts`（`identityKey`）；**开口**：`stores/session-review-comments.ts` |
| 发送拼装 | codepuppy-ui / services | `codepuppy-ui/composer-state.ts:362-373`；`services/engine-shapes.ts:63-80` |
| 标签组件 | design-system | `design-system/rich/composer.tsx:59` `AttachmentChip` |

## 5. 数据与失败

- **包账本**：`installChannel` 与包行在同一事务里写入；失败时整次安装回滚，沿用 `packages-store` 现有事务。旧行不回填，读出时缺 `installChannel` 即走旧推导。
- **自动化记录**：新记录只写 `target`。旧记录没有 `target`，不可打开，不迁移、不推断。
- **云清单**：每个 run 每次进入「本次产出」都拉一次，失败不重试，重试由用户点按钮触发。合并以 descriptor id 为唯一键，本地条目优先。
- **高保真缓存**：
  - 先写临时文件，再原子改名，同一 sourceSha256 并发时后到者覆盖同一内容，结果相同。
  - 原生预览打开期间源文件若被改写，`render_document.py` 已有的 `source-changed` 两次核对会失败，main 丢弃结果、保留原生预览。
  - 缓存项被删除时，下次开预览自动重建。
- **评论**：`consume` 只在 `promptAsync` 返回成功后执行。发送失败或取消时评论保留，可以再发。
- **切片器重映射**：在 `prepare_save` 的同一个 try 块里执行；任何一步失败都按现有逻辑回滚该透视的单元格与对象（`excel.py:93-97`），并记 `pivot-not-rebuilt`。
- **可信准备**：`unlisted` 时的等待与调用共用同一个 `AbortSignal`，取消即结束，不额外设超时。

## 6. 架构落点

| 改动 | 层 / 包 | 复用的权威 | 说明 |
| --- | --- | --- | --- |
| 待答请求树投影 | renderer `stores/`（window 级派生） | 目录 store（`engine-sync.tsx`） | ADR-056 决定 3、4：stores 消费 services；不新增请求的持有者 |
| 通用表单、来源标注 | `features/session-dock` | `SchemaForm` | ADR-057 Tier 3 |
| 窗口级出网宿主 | `shell/`（组合）+ `codepuppy-ui/network-egress-card.tsx` | main 批准状态机 | shell 只组合，不持有状态 |
| 失败码 host | `packages/schema`（alpha 自有）、`packages/core` 已接管块 | `codepuppy-net-failure.ts` | 不新增接管文件（ADR-047 精确接管面不变） |
| 包能力视图 | renderer `extensions/` | `packageDetail`、tool-policy inventory | 过渡目录（ADR-056 基线），按 ADR-057 棘轮不新增违规 |
| 安装渠道 | main `packages-store` | ADR-052 包账本 | 字段属于 `install_metadata_json`，不改表结构 |
| 可信准备三态 | `packages/core/src/mcp/codepuppy-pinned-files.ts`（已接管） | first-party 声明比对 | 规则不放宽；升级复核清单沿用 ADR-047 |
| 自动化寻址 | `shared/` 类型、main 写入、renderer opener | `engine-server` 多服务器能力 | 服务器切换仍只经 `engine-server` |
| 交付集合 | `features/preview` | `local-artifacts.ts`、`deriveCards` | 同一份交付集合供「本次产出」与时间线使用（K2） |
| 首页预览 | `codepuppy-ui/home-right-panel.tsx` → `features/preview` | `SessionRightRail`、`PreviewStore` | ADR-058 决定 1；旧 `WorkspaceRightPanel` 与 `HomeRailFiles` 退役 |
| 原生载体 | `features/preview/native-document.tsx`；main `rail-preview-host.ts` | `NativeViewCoordinator` | ADR-058 决定 3：显隐仍只由协调器决定；两份 renderer 实现合为一份（K2：更好） |
| PPTX 图表、字符引用 | `src/office-preview/`、`scripts/build-office-preview.ts` | 隔离宿主 CSP | 新依赖已由 owner 裁决；L1 改写只作用于构建产物 |
| 高保真转换 | ext RPC（围栏内）+ main 计划与缓存 | `runDocumentPython`、`render_document.py`、`pdf` 载体 | ADR-051：不受信文档的解析只在围栏内；main 只校验与缓存 |
| OPC 检查 | `resources/document-runtime/render_document.py` | 文档工具校验链 | 单一实现，不在 TS 另写一份 |
| 切片器重映射 | `resources/office-excel`（alpha 改编件） | `pivot_rebuild.rebuild` | 单点 |
| 评论 store | renderer `stores/`（session 级） | `identityKey` | ADR-056 决定 4 |

**依赖方向检查**：
- renderer 不引用 main 私有模块，ext 不引用 ui-mac，core 不引用 ext。
- 插件 RPC 是 main → engine 的既有方向。
- `features/preview` 引用 `codepuppy-ui/session-rail/artifacts/local-artifacts.ts` 属于过渡目录的既有引用方向：`features` 消费低层纯核。该模块迁入 `features/preview` 由 Layer 迁移票承接，本设计不搬。

**`constraints.md` 已知偏离**：
- 本设计碰到 K2 的两处，结果都**更好**：原生载体合为一份；交付件的结构检查只有 Python 一份。
- 不新增偏离。不碰 `packages/plugin/package.json`。

**被否决的方案**（各一条理由）：
- main 直接起 `soffice` 做预览转换：不受信文档的解析跑在围栏外（ADR-051）。
- 根 `package.json` 增加 `patchedDependencies`：修改上游文件。
- 升级到 pptx 3.3.7：字符引用的错误逐字相同，修不了。
- 在 TS 里再写一份 OPC 检查：K2。
- 让隐藏的停靠区按会话 id 过滤 OAuth 卡：OAuth 卡本来就不归属任何会话，过滤只会让它在任何地方都不出现。

## 8. 拆分决定

- **alpha-code**：本设计全部实现，一仓一负责方。
- **alpha-web**（目录发布方，消费 cloud@1 契约，不阻塞开工）：`cloud:docs` 若要「文档类型」下拉，由发布方把 `input.type` 改用 `fields` 中的 `select`（§4.6）。客户端不依赖这一改动，按 `inputContract` 生成文本字段即可工作。
- **alpha-platform**（消费 `[failure_code=…]` 与 JSON `code` 的既有契约，不阻塞开工）：`#657` 的服务端问题（线路停收的状态码与恢复）由平台侧处理。客户端在 §4.3 里不再依赖状态码，任何状态下都能正确呈现。

## 9. 回滚

不适用。没有数据迁移，没有不可逆的数据变更。`installChannel` 与 `AutomationRunTarget` 都是新增的可选字段。高保真缓存位于可重建的 `cache/` 层，删除即可。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| **R0** owner 2026-12-06 两项裁决（PPTX 双引擎、审查行内评论）以及「零 v1 复活、零新增限制」都是本设计的输入，不再讨论 | 派发书「Owner-Approved Rulings」；CLAUDE.md 原则 1 |
| **R1（订正审计）** 子会话页的提问卡没有被 `childSession()` 隐藏；`#1954` 的确定原因是父会话按自身 id 读、目录只列根会话、未知表单被丢弃、提交检查只认本会话。另一个未确认的成因按 §2.3 的停止条件，复现一次即判定 | `session-composer-dock.tsx:85-88`、`:231-240`、`:263`；`engine-sync.tsx:201`；`engine-events.ts:188-193`；`session-question-card.tsx:65` |
| **R2** 待答请求是派生投影，不建第二份持有者；后代关系的唯一来源是 `parentID`，子会话用协议已有的 `parentID` 过滤读取 | K2；`schema/src/session.ts:79-89` |
| **R3** 未知的表单类型一律走 `SchemaForm`，解析不了就显示「暂时无法在这里填写」加取消；永不静默丢弃 | `engine-events.ts:192`；SPEC-desktop-ux AC-14「提问能完成」 |
| **R4** 出网批准在 main 仍只有一份状态机；改的是「谁算观看者」：显式 `viewer`，隐藏的停靠区不列出 | brief「do NOT create a second OAuth state machine in main」；`network-egress-approval.ts:126-139`；`app-shell.tsx:202` |
| **R5** 拒绝分态用同一行文本里已有的原因类别，不另开通道；文案不提档位 | `egress-denial.ts:52-64`；tool-network-egress v4 |
| **R6（订正 brief）** `errorData` 并没有丢弃 `route_usage_stopped`：它走尾标与 JSON `code`，已被 `platformFailureOf` 识别。真正的缺口是 402 状态门与缺少重试。按 brief 仍把前缀中的非网络登记码保留为 `codepuppyFailureCode`，这一项无害且补全了投影 | `allowance-presentation.ts:21`、`:93`；`timeline-model.ts:1167-1174`；`tool-cards.tsx:947` |
| **R7** 主机名写进前缀的 `\|host` 段，不改 `SessionStructuredError` 的形状；解析严格，不合文法时视为不带 host | `to-session-error.ts:57-60` 已接管块；ADR-047 不新增接管 |
| **R8** 包能力视图安装前后只有一份；数据一律来自 `packageDetail` | `#1955`、`#1724` 是同一缺口；K2 |
| **R9** 云表单字段只由 `inputContract` 或 cloud@1 `fields` 生成，客户端不按字段名猜控件 | `plugin-package.ts:176-201`；发布方用 `select` 声明下拉 |
| **R10** 安装渠道与上游来源拆成两个字段；catalog 渠道一律对照目录检查更新；新增 `not-listed`；不回填旧行 | `queries.ts:54`；`package-updates.ts:39-78`；原则 6 |
| **R11** 可信准备：核验一字不放宽；`refuted` 可恢复；未关联时**拒绝调用并给出具名原因**，不发空 `_meta`；MCP Apps 路径同样构造 preparation | `codepuppy-pinned-files.ts:114-143`；`connector-launchers.ts:190-225`；`mcp/index.ts:1635-1645`；brief「never silently send empty `_meta`, while NEVER weakening」 |
| **R12** 正文链接由 renderer 分流，全部不在窗口内导航；main `will-navigate` 对 renderer 地址的放行规则不改。若改 main，会影响应用自身的重载与路由，收益只是同一件事多兜一层 | `markdown-stream.ts:85-91`；`index.tsx:179-185`；`windows.ts:257-261` |
| **R13** 首页改挂 `SessionRightRail`，旧右栏与双向同步退役；首页不显示审查页签 | ADR-058 决定 1；`#1933` |
| **R14（采信 Codex）** `#1964` 的根因是图表加载器未注册，不是库不支持图表；与现钉 pptx 3.0.0 同版装配 `capability-pptx-charts@3.0.0`，两者绑定一起升级 | `chart.js:1-4`、`:169-173`；`npm view`（2026-12-06） |
| **R15** `&#x2022;` 用构建期 L1 改写修复（必须恰好命中一次，否则构建失败）；不升级（3.3.7 有同样的错误），不改根 `package.json`；同时向上游库提 issue 作为后续去向（见留档） | §2.2；`build-office-preview.ts:29-39`；ADR-029 L1 |
| **R16（订正 brief）** 「231 页被拒」实为 ZIP 条目数上限 512；删除这一单独上限，其余字节、比率、时间上限不变。只删拒绝条件，不新增任何限制 | `ooxml.ts:10`、`:537-538`；QA 样本 513 个条目；原则 1 |
| **R17** 高保真转换在围栏内的 ext 里执行（插件 RPC），main 只做计划、校验、缓存与打开；PDF 复用隔离的 `pdf` 载体 | ADR-051；`document-render.ts`；`rail-preview-host.ts:551-556` |
| **R18** 「超大」界线 200 张幻灯片来自 owner 原话；不再按图表或 SmartArt 分类，LibreOffice 就绪且不超过界线的一律走高保真（原生先显示，转换完成后替换）。转换超时沿用现值，缓存不设容量上限 | owner 2026-12-06；engineering-standards §6（不自定上限）；原则 1 |
| **R19** 高保真通道只用于 PPTX；docx 与 xlsx 不在本设计内 | 裁决范围 |
| **R20** OPC 完整性检查只在 `render_document.py` 里实现一份；绕过文档工具的文件只显示「未经结构检查」，不拦截 | K2；`#1962` 的期望是「准确报告所验证到的交付状态」 |
| **R21** 字典占位文法只有 `{{name}}`，单花括号由现有字典检查判错 | `i18n/index.ts:167` |
| **R22** 切片器按值身份重映射，只在 `pivot_rebuild.rebuild` 内做一次；已不存在的值从选择中移除并记入 diagnostics | `pivot_rebuild.py:35-49`；`excel.py:79-101`；`slicer_pivot.py:185-192` |
| **R23** 评论单独一个 session 级 store，不进草稿 LRU，不设上限；序列化格式固定、追加在正文之后；只在发送成功后清除 | owner 裁决；`session-drafts.ts`；`engine-shapes.ts:63-80` |
| **R24** 评论编辑器与上下文条只组合现有组件（`Textarea`、`AttachmentChip`），不新增视觉组件；owner 的裁决已逐项规定交互，因此不另画稿 | ADR-057；`delivery-ux` 的画稿义务以新视觉为限 |
| **R25** 原生载体合为一份，加载态由 main 推送；轮询退役 | K2；`preview-pane.tsx:315-325`；`file-viewer-view.tsx:418-420` |
| **R26** 交付集合在「本次对话」范围接入本机写成，在「项目全部」范围只列运行产物 | `local-artifacts.ts` 的成本模型；DESIGN-local-session-artifacts §4.1 |
| **R27** 每个 run 都拉云清单（不再看本地是否为空）；失败显示为可重试的错误，不显示为空态 | `files-panel.tsx:238`；`#1968`、`#1971` |
| **R28** 自动化运行记录以判别联合区分本机会话与云作业；打开本机会话时先切模式、再以路由服务器为准切换活动服务器 | `codepuppy-cloud-schedules.ts:203-209`；`renderer/index.tsx:266-269`、`:465-469` |

**审查**：送审时由编排器并行派 Codex 与 Gemini 两个非作者模型族做对抗审查，合并处置后一次吸收，结论登记在本节。本节当前没有审查记录。

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| 向 `@file-viewer/pptx` 上游提交字符引用修复 | 修好后可删除 L1 改写 | 外部仓库，不阻塞本设计 | 上游发布修复版本时 |
| docx、xlsx 也走 LibreOffice 高保真 | 可能改善版式保真 | 不在 owner 裁决范围 | 真机再报 docx、xlsx 版式问题时 |
| `office-preview` 缓存的容量管理 | 长期使用后磁盘占用增长 | 不自定上限（engineering-standards §6）；`cache/` 本身可清 | 有用户报告缓存占用时，交 owner 决定是否需要上限 |
| main `will-navigate` 拒绝非入口的 renderer 地址 | 多一层兜底 | 影响应用自身的路由与重载，需要另行核实 | renderer 侧分流之后仍出现窗口内导航 |
| `local-artifacts.ts` 迁入 `features/preview` | 目录归属更清楚 | Layer 迁移票的范围 | 对应 Layer 迁移时 |
| 识别 shell 写成的交付件 | `#1962` 那份 PPTX 就是 shell 写的，现在不进「本次产出」 | 要么解析任意 shell 命令，要么对工作区做前后差异，都超出 DESIGN-local-session-artifacts §4.1 的范围，需要另行设计 | 真机上 shell 写交付件成为常见形态时 |
