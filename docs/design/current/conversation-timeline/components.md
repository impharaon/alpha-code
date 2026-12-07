---
title: conversation timeline component ledger
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-10-31
review_after: 2027-01-16
---

# Timeline 组件台账

[`design.html`](design.html) 的组件与其交付生命周期的对照。字段定义与本层的
用途见 [`../../README.md`](../../README.md#componentsmd-fields)。

**这是第一份台账,覆盖是部分的,不要当完备清单读。** 行取自活稿 §⑦
「组件索引与待补」的既有枚举(该节仍是设计侧的完备性来源);本文件只是给它
接上交付侧的列。

两条读法约定:

- **锚目前是分区级**(`#user` / `#ai` / `#tools` / `#struct` / `#panel` /
  `#artifacts`),多个组件共用一个。组件级锚按 README 的增量五步序**在每个组件
  下次被动到时补**,不做一次性回填 —— 回填 18 个锚的收益不抵改错的风险。
- **`未登记(历史)` 的行不参与「台账没有仍开着的行 = 已对齐」这条判据。** 它们
  早于本层存在,实现票已不可靠追溯。判据只对 `设计中` / `待实现` / `已实现` 三
  态的行生效。

## 组件

| 组件 | 锚 | 增量稿 | 设计定稿 | 实现票 | 落地 | 代码入口 | 状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 产物链接行 + 右栏预览联动 | `#artifacts` | `2026-07-21-req124-timeline-artifact-rows/` | 2026-07-23 | ac#454 · ac#865 | 2026-08-08 | `cards/tool-cards.tsx` (`TimelineArtifactRows`) · 接线 `session-timeline-view.tsx` · capability 复用 artifact renderer registry | **已实现·REQ-124 票未关** |
| 用户气泡(附件 / 提及 / 连接器 / 脚注动作) | `#user` | `2026-06-28-timeline-overhaul/` | — | ac#862 | 2026-08-08 | `session-timeline-view.tsx` · 编辑接线 `session-workspace/` | 已实现 |
| 斜杠输入(命令 / 技能 / MCP) | `#user` | `2026-06-28-timeline-overhaul/` | — | ac#861 · ac#582 | 2026-08-13 | `session-timeline-view.tsx`(chip 分型)· 捕获链 `codepuppy-composer.tsx` → `session-composer-dock.tsx` → `session-slash-origin.ts` → `timeline-model.ts` | **已实现**:命令展开体(ac#861)+ 类型分型(ac#582,来源只读引擎 `/command` 声明的 `source`;E3 橙技能 / E4 紫 MCP)。**与稿的已裁差异**:E4 的 name 显示引擎合成键整串(如 `context7:resolve-library-id`),不切 server 两段 —— 引擎无独立 server 字段,切串 = 从名字反推,基线 §6/T3 禁止 |
| 行内代码评论(用户消息内) | `#user` | — | 2026-07-23 | — | — | — | 未登记(历史) |
| 助手 Markdown · 脚注 · 流式 · 中断 | `#ai` | `2026-06-28-timeline-overhaul/` | — | — | — | `timeline-markdown.tsx` | 未登记(历史) |
| 推理 / 思考块(折叠 + 进行中) | `#ai` | `2026-06-28-timeline-overhaul/` | — | ac#863 | 2026-08-08 | `session-timeline-view.tsx` | 已实现;**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| 自动重试卡 | `#ai` | `2026-06-28-timeline-overhaul/` | — | — | — | `session-timeline-view.tsx` · `cards/tool-cards.tsx` | 未登记(历史) |
| 回合级错误卡(限流 / 接口报错 / 上下文超限 / **被本机出网策略拦下**) | `#ai` | — | 2026-07-23 · 2026-09-21(第四种场景并入活稿,卡形态未变) | ac#590 · ac#1382 | 2026-07-26(ac#590)· —(ac#1382,PR 在途) | `cards/tool-cards.tsx`(`TurnErrorCard`)· 归因 `session-timeline/timeline-model.ts`(`turnErrorOf`)· 拒绝正文的线契约 `shared/egress-denial.ts` | 已实现 |
| 助手侧截图 / 图片 / 媒体预览行 | `#ai` | — | 2026-07-24 | — | — | — | 未登记(历史) |
| 通用工具卡四态(运行 / 完成 / 错误 / 待批) | `#tools` | `2026-06-28-timeline-overhaul/` | — | — | — | `cards/tool-cards.tsx` · `cards/tool-card-model.ts` | 未登记(历史);**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| 各工具类型卡(read / grep / bash / edit / MCP …) | `#tools` | `2026-06-28-timeline-overhaul/` | — | — | — | `cards/tool-cards.tsx` | 未登记(历史);**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| 技能执行卡(助手回合) | `#tools` | `2026-06-28-timeline-overhaul/` | — | ~~ac#585~~ | — | `cards/tool-cards.tsx`(走通用工具卡) | **已被取代**:活稿 ③ 节曾画内联 `.skill-chip`,与 ⑥ 节的整宽工具卡冲突;2026-08-09 已批增量要求每张工具卡常驻来源徽标 + 折叠开发者详情(chip 放不下)⇒ owner 2026-08-13 裁决保持工具卡形态,ac#585 关票。帧已就地标注 |
| 全来源工具卡来源徽标 + 安全通用降级 | `#tool-provenance` | `2026-08-08-req125-tool-card-provenance/` | 2026-08-09 | ac#878 · ac#879 · ac#587 | 2026-08-12 | `cards/tool-card-model.ts`(identity 分派 + 规则表) · `cards/tool-cards.tsx`(来源徽标 / 安全通用卡 / 折叠开发者详情) · `cards/tool-redactor.ts`(共享脱敏) | 已实现;**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| glob(按模式匹配文件)工具卡 | `#tools` | — | 2026-07-23 | — | — | `cards/tool-cards.tsx` · `cards/tool-card-model.ts` | 未登记(历史) |
| bash 运行中的流式输出子消息 | `#tools` | — | 2026-07-24 | — | — | `cards/tool-card-model.ts` | 未登记(历史) |
| 文件 part 徽章六态 | `#tools` | — | 2026-07-24 | — | — | `cards/tool-cards.tsx` · `cards/tool-card-model.ts` | 未登记(历史) |
| 工具折叠分组 · 本回合改动 · 回合分隔 | `#struct` | `2026-06-28-timeline-overhaul/` | — | — | — | `timeline-model.ts` | 未登记(历史);**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| 上下文压缩分隔(图标 · 保留要点 · 展开摘要) | `#struct` | `2026-06-28-timeline-overhaul/` | — | ac#864 | 2026-08-08 | `timeline-model.ts` · `session-timeline-view.tsx` | 已实现 |
| 空态(会话内轻着陆) | `#struct` | — | 2026-07-24 | — | — | `session-timeline-view.tsx` | 未登记(历史) |
| 消息导航(上一条 / 下一条) | `#struct` | — | **无帧** | — | — | 代码未接线(仅有「滚动到底」) | **待补** |
| 右栏审查 / 终端(换肤基线) | `#panel` | `2026-06-28-timeline-overhaul/` | — | — | — | 整页四面板形态见 `../session-workspace/` | 未登记(历史) |
| 产物链接行「可预览」标示(注册表单一权威) | `#artifacts` | [`2026-08-28-req108-rail-file-viewer/`](../../2026-08-28-req108-rail-file-viewer/frame.html)(§诚实性) | — | 待立(诚实性窄票,主 session 另立) | — | 现状:`cards/tool-cards.tsx:979`(`rendererId !== "fallback"` 推断,待改为注册表标注)· `renderers/registry.ts` | 设计中 |
| 产物预览面 html/pdf 就地呈现(共享隔离内容区) | `#artifacts` | [`2026-08-28-req108-rail-file-viewer/`](../../2026-08-28-req108-rail-file-viewer/frame.html)(§4 载体) | — | ac#244(子票 ac#246) | — | 现状:html 开独立窗口(`main/html-preview-host.ts`)、pdf 到站诚实卡(`renderers/renderer-views.tsx` PdfCard);就地载体待实现 | 设计中 |
| 空回合行(跑完却零正文;安全审核作为可能原因,不断言) | `#empty-turn` | [`2026-09-11-req160-empty-turn-row/`](../../2026-09-11-req160-empty-turn-row/frame.html) | 2026-09-11 | ac#1318 · ac#1325 | 2026-09-11 | `session-timeline/timeline-model.ts`(`isEmptyUnknownTurn` 四条判据 + 投影)· `session-timeline-view.tsx`(`EmptyTurnRow`,复用中断行骨架)· `cards/timeline-intents.ts`(`focusPrompt`) | 已实现 |
| 整轮运行指示(回合脚行:运行面 / 等你面,等你批准与等你回答共用) | `#turn-running` | [`2026-09-22-1399-turn-running-indicator/`](../../2026-09-22-1399-turn-running-indicator/frame.html) | 2026-09-22 | ac#1399 | 2026-09-22 | `session-timeline/timeline-model.ts`(`turnfoot` 行:活跃回合最后一行,取代只在首 part 前入列的 thinking 行;`formatTurnElapsed`)· `session-timeline-view.tsx`(`TurnRunningRow`:一槽两面,`data-face` / `data-wait`,同一节点翻面)· `session-workspace/session-dock-core.ts`(`turnWaitOf`,审批优先于提问)· `session-composer-dock.tsx`(`publishTurnWait`)· `codepuppy-session-workspace.tsx`(信号接线到时间线) | 已实现;**视觉形态被 `#process-fold` 取代(2026-10-10 落地)** |
| 工作过程折叠(思考 + 工具调用 + 过渡话收成一行;每步一行;某一步的详情;进行中的实时标题与收起时机) | `#process-fold` | [`2026-10-10-timeline-process-fold/`](../../2026-10-10-timeline-process-fold/frame.html) | 2026-10-10 | ac#1473 · ac#1474 · ac#1475 | 2026-10-10 | `session-timeline/process-fold.tsx`(工作过程组件)· `session-timeline/process-live.ts`(进行中纯逻辑)· `session-timeline/timeline-model.ts`(`buildProcessSteps` / `processSummaryOf` / `turnDurationOf`)· `cards/tool-card-model.ts`(`toolStepLineOf`) | 已实现。取代「推理 / 思考块」「通用工具卡四态」「各工具类型卡」「工具折叠分组」「全来源工具卡来源徽标」「整轮运行指示」六行的视觉形态(行为与安全规则继承) |
| 时间线弹出层统一(菜单 / 提示 / 浮层 / 确认的同一套外观与关闭方式) | `#overlays` | [`2026-10-10-timeline-process-fold/`](../../2026-10-10-timeline-process-fold/frame.html) | 2026-10-10 | ac#1476 · ac#1478 | 2026-10-10 | `codepuppy-ui/codepuppy-composer.tsx` · `codepuppy-ui/composer-autocomplete.tsx` · `codepuppy-ui/overlay-stack.ts` · `codepuppy-ui/Tooltip.tsx` · `codepuppy-ui/CopyButton.tsx` · `codepuppy-ui/Toast.tsx` · `codepuppy-ui/PermissionDialog.tsx` | 已实现。工具批准保持全应用唯一面板,去掉遮罩与页面冻结(owner 2026-10-10 定,保留 2026-07-25 单一呈现面裁决的三条依据) |
| 生图卡(对话里从提交到出图:正在提交 / 排队 / 生成中 / 存到本机 / 出图 / 没有开始 / 没生成出来 / 没存到本机;取代同回合同任务的产物链接行) | `#image-card` | [`2026-10-30-req236-image-card/`](../../2026-10-30-req236-image-card/frame.html) | — | ac#1552 | — | 现状:无此组件,图只以 `cards/tool-cards.tsx` 的 `TimelineArtifactRows` 链接行出现;将落 `session-timeline/timeline-model.ts`(回合末结果行)与 `cards/` | 设计中 |
| 工具批准面板五态(本次会话内允许 / 在此项目中始终允许 / 只能允许一次 / 委派披露 / 没存上;仍置灰的三种) | `#approval-states` · `#delegation` | [`2026-10-30-req236-permission-cards/`](../../2026-10-30-req236-permission-cards/frame.html) | 2026-10-31 | ac#1575(引擎侧复核 ac#1574,不改卡面) | 2026-10-31 | `codepuppy-ui/PermissionDialog.tsx`(`permissionApprovalOf` 分流;`persistence` 决定「始终允许」写什么)· 设计系统 `patterns/approval.tsx`(`ApprovalDockCard` / `ApprovalTarget` / `ApprovalProvenance`)· `app/src/context/permission-v1-adapter.ts`(v1 `always` → `save`)· 「要做什么」与工具行的名字、来源、位置 `cards/tool-card-model.ts`(`approvalToolOf`)· 位置由引擎 `codepuppy-tool-policy-gate.ts`(`mcpLocation`)写进请求(ac#1617) | **已被 ac#1994 取代**(样张 [`2026-12-07-1994-ux-convergence/frames.html#unified-permissions-and-settings`](../../2026-12-07-1994-ux-convergence/frames.html)):卡面统一成三键 拒绝 / 允许一次 / 始终允许,每次都要问的只两键;记住框、五态说明与置灰原因已删;「始终允许」先写设置(身份轴写工具「启用」,文件夹 / 命令写 main 的能力规则)再放行一次。本行留待 `design.html` 合入新样张时改锚 |
| 步骤行来源与位置、随包工具与项目插件对照、开发者详情证据行 | `#source-location` · `#first-party-plugin` · `#developer-details` | [`2026-10-30-req236-permission-cards/`](../../2026-10-30-req236-permission-cards/frame.html) | 2026-10-31 | ac#1576 · ac#1578 | 2026-10-30(ac#1576)· 2026-10-31(ac#1578) | `cards/tool-card-model.ts`(`categoryOf`、`toolProvenanceOf` / `provenanceOfSnapshot`、`toolStepSourceOf`、`OWN_GENERIC_KEYS`、`toolDevDetailsOf`)· `process-fold.tsx`(`stepSourceLabel`、`builtinLocationUnknown`、`ToolEnd` 的 `location`)· `cards/tool-cards.tsx`(`stepLocationText`、`.a-tc-prov`、`safeSentence`) | 已落地(与批准稿的 4 处差异按代码画,列在 `design.html#source-location-diff`) |
| 用户消息里的附件(图片缩略图、文件卡、读取结果:已随消息发出 / 已存到本机 / 等待读取工具 / 已读取 / 读取失败 / 这一轮没有读取 / 读到 0 字) | `#user-attachments` | [`2026-10-30-req236-attachments/`](../../2026-10-30-req236-attachments/frame.html) | — | ac#1553 | — | 现状:`session-timeline-view.tsx`(`.a-tl-attach`,扩展名方块)· `session-timeline/timeline-model.ts`(`attachmentOf`) | 设计中 |
| 读取中 / 读取失败行(打开对话时内容未到;读取被拒或到期限时说明并可重新读取;更早消息加载失败提示) | `#conv-loading` | [`2026-10-30-req236-ux-core-pages/`](../../2026-10-30-req236-ux-core-pages/frame.html) | 2026-10-31 | ac#1588 | 2026-10-31 | `session-timeline/session-timeline.tsx`(`startRead`:0.3 秒读取行、20 秒期限、重试带 `restart`)· `session-timeline-view.tsx`(`data-codepuppy-timeline-read`、`olderFailed`)· `app/src/context/server-session.ts`(`sync(id, { restart })` 放弃挂起的读取另发新请求) | 已落地(与批准稿的差异列在 `design.html#core-pages-diff`) |
| 回合级错误卡 · 已知原因的人话(402 / 401·403·登录凭据 / 429 / 对话超长 / 回答截断;其余原样) | `#turn-error` | [`2026-10-30-req236-ux-core-pages/`](../../2026-10-30-req236-ux-core-pages/frame.html) | 2026-10-31 | ac#1588 | 2026-10-31 | `session-timeline/timeline-model.ts`(`turnErrorCauseOf`、`turnErrorOf` 的 `cause` / `statusCode`)· `cards/tool-cards.tsx`(`TurnErrorCauseBody` / `TurnErrorActions`)· 出路入口 `session-timeline.tsx`(`intents`)· 换模型 `session-workspace-core.ts`(`createComposerModelPickerChannel`)+ `codepuppy-composer.tsx`(`ModelChip` 的 `registerOpen`) | 已落地(差异见 `design.html#core-pages-diff`) |
| 用户消息脚注写权限档(第一方模式 → 档名与色点;自建助手原名) | `#user-meta` | [`2026-10-30-req236-ux-core-pages/`](../../2026-10-30-req236-ux-core-pages/frame.html) | 2026-10-31 | ac#1588 | 2026-10-31 | `session-timeline/session-timeline-view.tsx`(`FIRST_PARTY_MODES`、`.a-tl-user-mode`)· `session-timeline.css` | 已落地(差异见 `design.html#core-pages-diff`) |
| 自己发出新消息后回到最新 | `#send-follow` | [`2026-10-30-req236-ux-core-pages/`](../../2026-10-30-req236-ux-core-pages/frame.html) | 2026-10-31 | ac#1588 | 2026-10-31 | `session-timeline/session-timeline-view.tsx`(`lastUserKeyOf` 与其后的跟随效果) | 已落地 |
| 工具批准面板的风险档位标签(低 / 中 / 高 / 极高 / 风险未知;极高且外发时一句原因;共享组件「风险标签」,能力授权框的「高风险」也用它) | `#permission-risk` | [`2026-11-13-permission-risk-display/`](../../2026-11-13-permission-risk-display/frame.html) · 组件 [`2026-11-13-1314-risk-tag/`](../../2026-11-13-1314-risk-tag/frame.html) | 2026-11-13 | ac#1314 | — | `codepuppy-ui/RiskTag.tsx` + `risk-tag.css`(共享组件)· `codepuppy-ui/permission-risk.ts`(`metadata.codepuppyRisk` → 五档;缺失 / 兜底 = 风险未知)· `codepuppy-ui/PermissionDialog.tsx`(ac#1994 起:`ApprovalDockCard` 标题行里的设计系统 `RiskTag`,外发原因句是正文第一行)· 能力授权框 `extensions/ext-authz.tsx`(`CapRow` / `ExtGrantedCapRow`);证据 `risk-tag.browser.test.ts`(与已批 `frame.html` 逐项相等) | 已实现,待合并 |
| 助手安装的批准卡与安装卡(等待你允许 / 已拒绝) | `#install-card`(活稿 `#direction-2026-11` 节) | [`2026-11-18-ui-refresh/`](../../2026-11-18-ui-refresh/frame.html) | 2026-11-18 | —(待开票) | — | `session-timeline/cards/hub-install-card.tsx` · `codepuppy-ui/PermissionDialog.tsx` | 设计定稿 |
| 后台任务进度/取消 | `#mcp-task-card` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-task-card`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | `codepuppy-ui/mcp/mcp-task-status.tsx` · 工具卡挂载 `session-timeline/cards/tool-cards.tsx`(`McpToolExtras`) · 模型 `mcpTaskCardView` | **已实现** |
| 后台任务中途询问 | `#mcp-task-elicitation` | `conversation-timeline/frames/mcp-2026-extensions.html#mcp-task-elicitation`(alpha-work `docs/specs/mcp-2026-extensions/assets/ux-frame.html`) | 2026-12-02 | ac#1886 | — | 复用 `session-workspace/session-elicitation-card.tsx`(任务询问经原生 elicitation → `codepuppy.elicitation.asked`) | **已实现** |

## 本次登记时发现的两处不一致

- **ac#454(REQ-124 CODE,「在 timeline 渲染产物链接行并接入右栏预览联动」)仍
  是 OPEN,但两半都已在代码里** —— 行渲染在
  `cards/tool-cards.tsx` 的 `TimelineArtifactRows`,右栏联动走
  `intents.focusArtifact`,由 `session-timeline-view.tsx` 接线。父票 ac#449 同样
  OPEN。要么补验收关票,要么说明还差什么;当前状态两种读法都成立,这正是台账
  要消除的歧义。
- **「消息导航」是唯一确认无帧且代码未接线的组件。** 活稿 §⑦ 已记为待补,这里
  同步登记,不新增结论。

处置归 GitHub Issues,不写在本文件里。
