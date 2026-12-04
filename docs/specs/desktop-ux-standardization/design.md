---
id: DESIGN-desktop-ux-standardization
title: 桌面前端分层与预览富块边界
summary: 固化 Layer 0 的职责边界，列明目标契约与实现前仍需核定的接缝，不冒充已批规格或已交付接口。
kind: tech-design
status: draft
spec: SPEC-desktop-ux-standardization
spec_version: 0
review:
  rounds: 1
  reviewed_sha: 860984470f
  verdict: concerns-absorbed
owners: [owner]
last_reviewed: 2026-12-04
---

# DESIGN-desktop-ux-standardization｜桌面前端分层与预览富块边界

## 1. 依据

本轮获授权产出 Layer 0 ADR 与 [规格 draft v0](spec.md)，覆盖 BR-01～10 / AC-01～14；规格和并行样张尚未批准。本设计按 brief 特别授权记录**草案契约**，不形成生产实现可派发的冻结基线。长期决定只由 [ADR-056](../../../.claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md)、[ADR-057](../../../.claude/rules/adrs/ADR-057-headless-design-system-and-ratchet-gate.md)、[ADR-058](../../../.claude/rules/adrs/ADR-058-native-view-coordinator-and-rich-blocks.md) 持有。

- 已批输入：`alpha-work` 工作区（HEAD `a429b7056b48f7c994e50892e93529cecd4d02a4`）的 impharaon/alpha-work:INT-desktop-ux-standardization I-01～14、P-01～04 与前端权威 I-01～04；出处与 owner 原话见 spec 来源。
- 接收的意图审查版本：`alpha-code@0edf8c2ae8`（renderer 同 `928a0bfcbe`）；Gemini 4 Carbon 整合，Claude Opus / Codex gpt-6.1-sol 独立审查；已吸收底座先行、设置协调器、PreviewSource 与显隐等发现。
- 来源版本说明：桌面 UX 的 intent/discussion/originals 在协调仓待随交付提交推送；前端权威 intent 已在 HEAD 内。桌面 UX 来源内容摘要如下，推送后回填真实固定链接。

  - `INT-desktop-ux-standardization.md`：SHA-256 `6bc4b1631ed9faad0a521d22fce3a775e5793fd0fb0ac7931735e3aa1bd769ee`。
  - `discussions/INT-desktop-ux-standardization.md`：SHA-256 `bb9b4780140cf896d6c9d69d47f842847118fb577651b1322eaac5bfa5619dd7`。
  - `originals/INT-desktop-ux-standardization.chat.md`：SHA-256 `645f8d9c509c9a913c3c7fab1bde00a6513fc41b077da6df312d2b9433fcde8d`。

- 该收据可继承意图结论，不覆盖此草案新写的类型和 AC，也不构成本版本作者独立审查。

## 2. 地面真相

调查边界只回答“已有权威在哪里、需补哪条端口”；以下在本 worktree `0edf8c2ae8eea2cc4a722408990ccdc78d23f2fa` 用源码阅读/`rg -n` 核对，未运行桌面程序。数量基线继承输入审查，不重复全仓盘点。

| 观察 | 证据（相对仓根 file:line） | 设计含义 |
| --- | --- | --- |
| AppInterface 与旧包跨进程借用 | `packages/ui-mac/src/renderer/index.tsx:16`、`:19`、`:55`、`:69`、`:74`、`:545`；`main/directory-write-approval.ts:4`～`:6`；`shared/desktop-menu-policy.ts:17`；`preload/types.ts:8`～`:10` | 以 `ui-mac/src/{renderer,main,preload,shared}/` 对旧包及 `engine-adapter` 生产导入清零为卸壳门控 |
| 已有导航和表面权威 | `packages/ui-mac/src/shared/route-manifest.ts:165`、`frontend-surface-manifest.ts:48` | 演进两表，而非新表 |
| 设置串行重基与损坏态 | `packages/ui-mac/src/renderer/codepuppy-ui/settings-authority-client.ts:19`、`:53`～`:61`、`:81`；`settings.tsx:148`～`:153` | 复用 enqueue + commit(change, 2)，并补 `authority-invalid` 默认值重基恢复 |
| 原有设置面分权 | `packages/ui-mac/src/renderer/codepuppy-ui/settings.tsx:273`、`:451`、`:593`、`:682` | `CodePuppySettings` 走协调器；工具策略/出网/BYOK/WSL 保各自即写服务；GC 等维持显式执行 |
| RunArtifact 已有身份化服务 | `packages/ui-mac/src/preload/types.ts:1258`～`:1323`；`main/artifact-quick-look.ts:28` | list/inspect/usage/projectUsage/verify/read/openExternal/quickLook/saveCopy 与 `cloud.artifacts` 全保留 |
| MCP 无显式显隐且 resize 直设 bounds | `packages/ui-mac/src/shared/mcp-app.ts:26`；`main/mcp-app-host.ts:64`；`main/mcp-app-ipc.ts:78`～`:81` | 补 main carrier 显隐口，并将 guest `resize` 收归协调器防遮挡穿透 |
| rail 缺产物打开口，HTML 为独立窗口 | `packages/ui-mac/src/main/rail-preview-host.ts:442`～`:460`、`:549`；`html-preview-host.ts:331` | 协调器只管窗口内 `railPreview` 与 `mcpView`；`railPreview` 补 `RunArtifact` 受校验入口；独立 HTML 系统窗口不随切页隐藏 |
| 原 Markdown 已用 morphdom 生命周期 | `packages/codepuppy-session-ui/src/components/markdown.tsx:615`～`:631` | 迁移实际用到的 worker/渲染契约并扩展 island；不保留 v1 包依赖 |
| 主进程持有准确缩放倍数 | `packages/ui-mac/src/main/windows.ts:651`；`main/desktop-menu-actions.ts:80`～`:84` | main 直接读 `win.webContents.getZoomFactor()` 换算一次，并补齐菜单缩放广播 |
| main 行为模块被 ext 消费且要求零 import | `packages/ext/src/context-injection.ts:36`～`:40`、`:60`、`:63` | `main/codepuppy-behavior.ts` 保零 import 字面量，由咽喉测试与 `shared/` 清单直接逐字比对 |

约 229 IPC、329 裸按钮、95 色值、27 漂移令牌是审查基线，不当成当前已运行检测的结果。配套 UX 样张已合流至 [`docs/design/2026-12-04-ux-v2-samples/`](../../design/2026-12-04-ux-v2-samples/self-check.md)。

## 3. 界面样张约定

视觉与组件解剖由同仓 [`docs/design/2026-12-04-ux-v2-samples/`](../../design/2026-12-04-ux-v2-samples/self-check.md)（`tokens.css`、`gallery.html` 6 锚点、`frames.html` 11 锚点）承载，与 [spec.md](spec.md) 联合审批，不在本技术设计重复抄写界面文案。

## 4. 接口契约

以下 TypeScript 是设计目标，不是新增生产 API；既有服务的错误码与身份校验直接复用原定义。具体端口位置随依赖迁移确定，未映射项在 §10 明示，禁止据草案直接派发实现。

### 4.1 状态与禁用原因

```ts
type Status = "idle" | "pending" | "running" | "success" | "warning" | "error" | "cancelled"
type DisabledReason = { message: string }
type AsyncState<T> =
  | { phase: "loading" }
  | { phase: "empty" }
  | { phase: "error"; message: string; retry?: () => void }
  | { phase: "ready"; value: T }
```

`design-system/` 持有契约。状态必填，无缺省成功态；`DisabledReason` 缺省 undefined，仅在业务已有禁用条件时传非空 message。loading 在短等待先静默，持续约 300ms 后显示骨架；四态之外的 ready 值不得冒充 loading 的旧数据。schema/IPC 未知状态由服务适配处拒绝/映射为可读错误，不靠任意字符串上色。Status 是显示语义，云任务七态与引擎状态由各域显式穷尽映射，不更改来源状态机。

### 4.2 预览来源与历史

```ts
type WorkspaceIdentity = { serverKey: string; directory: string }
type PreviewSource =
  | { kind: "WorkspaceFile"; workspace: WorkspaceIdentity; relPath: string }
  | { kind: "RunArtifact"; workspace: WorkspaceIdentity; runId: string; artifactId: string; cloudMeta?: CloudArtifactMeta }
  | { kind: "McpAppDescriptor"; owner: McpViewOwner; resourceUri: `ui://${string}`; tool?: McpViewToolData }
  | { kind: "RichBlockSnapshot"; workspace: WorkspaceIdentity; sessionID: string; messageID: string; blockKey: string; contentHash: string; markdown: string }
type PreviewHistory = { entries: readonly PreviewSource[]; cursor: number }
```

`McpViewOwner`、`McpViewToolData` 原定义在 `shared/mcp-app.ts:12`、`:14`，`CloudArtifactMeta` 在 `preload/types.ts:1267`，不复制。WorkspaceIdentity 保留现有 serverKey/directory 语义，不创造第二个 workspace 注册表。RunArtifact 字段对应既有 RunArtifactIdentity；已落盘产物从 `runArtifacts.inspect` 解析并校验 sha256，尚未落盘的纯云端产物通过 `cloud.artifacts(runId)` / `cloudMeta` 展示元数据并触发 `cloud.downloadArtifact` 流式落盘后再交 `runArtifacts.verify`；历史不保存 bearer、host URL、临时 native viewId 或将绝对路径当授权。

新历史默认 `{ entries: [], cursor: -1 }`；打开新来源截断前进段并追加，替换一个预览位置；前后只移动到现有条目，不设人为数量/期限。路径必须经现有 workspace 解析/包含校验；artifact 按原三元身份 resolve/verify，错误使用既有服务结果且保留失败来源供重试。MCP 重开重新验证连接/所有权，按现有 `invalid-resource | connection-closed | view-closed | denied` 回报；不把不存在端口变成虚构自动恢复。快照 hash 对应 markdown 字节；重开快照不要求源消息仍挂载。

### 4.3 原生宿主协调输入

```ts
type NativeHost = "railPreview" | "mcpView"
type DesktopMode = "chat" | "extensions" | "automations" | "settings"
type NativePlacement = {
  mode: DesktopMode
  host: NativeHost | null
  targetId: string | null
  modalOccluded: boolean
  cssBounds: { x: number; y: number; width: number; height: number }
}
type NativePlacementResult =
  | { ok: true }
  | { ok: false; code: "invalid-placement" | "host-unavailable" }
```

window 生命周期的单一 main coordinator 为写者，只协调主窗口内的两类 `WebContentsView`（`railPreview` 与 `mcpView`）；用户显式外开的独立隔离 HTML `BrowserWindow`（`html-preview-host.ts`）保持独立系统窗口生命周期，不受主窗口 DOM 模态或模式切换隐藏。启动默认无 active host、两类窗口内宿主隐藏；输入字段必填，bounds 为有限数且宽高非负，不合法返回 invalid-placement 且不展示。缺失/已关闭宿主返回 host-unavailable，不新建未经授权内容。所有模式/模态/布局变更与菜单缩放变更重新计算当前 placement，native 坐标等于 CSS 坐标乘 `win.webContents.getZoomFactor()`（main 单一权威，并修复 `desktop-menu-actions.ts:82` 调用 `updateZoom`）后统一取整；renderer 不再二次上报 `zoomFactor`。`host === null`、`targetId === null`、非 `chat` 或 `modalOccluded` 时窗口内宿主 hide/0×0。内部 generation 标识阻止旧异步 open 晚到展示，不成为对外历史身份。

明确新增/收口端口：① MCP carrier `setVisible(viewId: string, visible: boolean): void`，并将 `mcp-app-ipc.ts:78-81` 的 guest `resize` 收归协调器（仅当该 `viewId === targetId` 且处于可见状态时应用 bounds）；② `rail-preview-host.ts` 新增受校验的 `(directory, runId, artifactId)` 打开入口以在右栏内承载已校验 `RunArtifact` 的 HTML/PDF/Office 预览，保留当前隔离与 close/dispose 语义。具体 IPC 联合类型尚未冻结，不能用上述 placement 取代现有内容授权服务。

### 4.4 富块与模型感知

```ts
type RichBlockKind = "mermaid" | "chart" | "datatable" | "callout" | "math"
type RichBlockIdentity = { kind: RichBlockKind; contentHash: string; layoutKey: string }
type RichBlockInstance = { dispose(): void }
```

`shared/` 零 import schema 描述拥有格式与版本；`RichBlockRegistry` 持有解析、校验与 island 适配器，返回可释放实例。hash 来自内容，layoutKey 纳入实际宽度、主题、字体等影响尺寸的输入；缓存不是另一份消息存储。morphdom 更新未变岛返回 false；删除/替换必 dispose。Mermaid 输出单独净化，chart/datatable 不执行代码，不允许以图表绕过 HTML/MCP 隔离。

**未冻结** chart/datatable 的字段 schema 与校验器调用入口：输入意图只批准能力，需后续设计对接真实渲染库和样张的数据字段后冻结；当前不能声称上面 kind union 等同完整渲染协议。`main/codepuppy-behavior.ts` 保持零 import 字符串字面量（约 250 B 窄摘要），由 `config-injection-throat.test.ts` 直接与 `shared/` 零 import 清单做逐字一致性断言，并由 `ext/src/context-injection.ts` 既有预算快照核对 UTF-8 字节上限，省去构建期代码生成脚本。重型内容走按需技能；不新增运行时配置开关。

### 4.5 设置、领域服务与门禁

- `CodePuppySettings` 更新入口复用 `settingsAuthorityCoordinator.update(change)`（类型统一收口至 `shared/settings-adapters.ts`）：串行队列基于最新 authority 做变更，既有 revision conflict 最多内部重基两次；开关/单选/下拉在选择时提交，数值/文本输入在值确定时（`change` / `blur`）提交，避免按键中途触发校验闪烁。当读取返回 `{ ok: false, code: "authority-invalid", revision }` 时，保留显式修复入口以 `{ value: CODEPUPPY_SETTINGS_DEFAULTS, revision }` 作为重基初值覆写恢复，避免移除总保存按钮后损坏的本地设置无法落盘修复。工具策略（`settings.tsx:682`）、出网围栏、BYOK 密钥与 WSL 保持各自既有即写领域服务，不强绕 `settingsAuthorityCoordinator` 制造第二权威。订阅 `subscribe` 的释放归页面生命周期，队列归 window，不因切页取消。
- 类型化领域服务保留 existing preload 的授权/错误结果；229→约100 是收敛方向，不为了数量合并无关业务。没有新增 HTTP route、认证机制或数据表。
- AST/CSS 与路径门禁的精确适用范围、允许的 primitive 内部实现、intrinsic HTML title 与 SVG title 的区别、涵盖 `src/renderer/` 全部存量旧目录的只减不增 legacy allowlist 均由 ADR-057 冻结。实施需基于仓库真实 TSX/CSS 样例建立正反例，不造外部系统格式的 stand-in。此片不编辑 `scripts/codepuppy-check.sh`。

## 5. 数据与失败

不迁移持久消息、不改变产物/凭据存储。设置沿原原子写/版本检查；UI 不可因保存错误覆盖 authority 或兄弟字段。预览切换先让旧宿主失去展示资格，再处理新内容；下载仍由原 main 服务流式持有，切换页面不私自取消后台任务。校验失败、连接失效或缺运行环境的错误留在当前来源；不伪造成功，不扩张用户确认与等待步骤。富块失败只影响对应块并保留 Markdown 原文，释放 island 同时注销观察器/子根。

## 6. 架构落点

读取 [constraints.md](../../architecture/constraints.md) K1/K2：权限判定仍归引擎/现有策略，设置/路由/产物事实各复用原 owner；本轮不新增违反或复制权威。

| 目标职责 | 落点/依赖方向 | 现有权威与处理 |
| --- | --- | --- |
| 无头组件、令牌、显示状态 | renderer/design-system，最底层 | 新统一职责，ADR-057；旧 codepuppy-ui 过渡 |
| IPC/client、同步与设置状态 | renderer/services + stores | 原 `settings-authority-client`、preload 领域口、原生 client；services 不读 stores |
| 会话/设置/预览等 | renderer/features/<domain> | 跨域只公共入口，消费 services/stores/design-system |
| 页面组合与导航 | renderer/shell | 两份 shared manifest；不反向被 feature import |
| 原生显隐 | main/NativeViewCoordinator | 三个既有 host 的内容授权/隔离权威保留 |
| 富块格式 | shared；两进程消费 | 零 import 描述，main 构建产物无 import，renderer registry |

目录是目标放置规则；本提交不新增代码目录，不把目标声明伪写为现行模块地图。实现创建目录时再更新 `modules.md` 的实际模块行。

被否决：先新壳后底座（双路由/PTY 丢失）、独立设置写队列（重复版本权威）、仅路径预览（丢云产物/MCP 重开）、把独立 HTML 系统窗口随主窗口切页隐藏（未获授权的用户惊奇）、运行时 main 导入 renderer（跨世界依赖）、统一阻塞审批卡（增加用户打断）。

## 7. 跨仓边界

本设计不新增跨仓网络接口、计费口径或平台 schema 变更；云任务、账户额度、扩展签名目录继续消费 `alpha-platform` / `alpha-web` 既有契约。

## 8. 拆分决定

仅本仓所有权分工：designer 产出本目录草案及 ADR；并行 Claude Opus ux-designer 独占 `docs/design/2026-12-04-ux-v2-samples/`，消费 spec 的体验路径与固定锚点契约。两者可同时起草，集成/验收依赖同一规格版本及实际样张 SHA 的 owner 审批。没有跨仓新接口或新增云端交付约定；七层内部先后顺序归后续实施计划。

## 9. 回滚

不适用：本轮只写受授权文档，无数据迁移或不可逆变更；不新设双读/兼容期/运行时回退开关。

## 10. 裁决与审查结论

| 送审前裁决 | 依据/版本 |
| --- | --- |
| 三份正交 ADR、底座先行、保活、单一预览、标准组件及门禁 | 已批意图 U-04 / 前端权威 U-01；不重开已批方向 |
| ADR-047 保持原 `status: proposed` | 仅顶部补充前端 adapter 条款由 ADR-056 局部替代，不越权改动引擎换代 ADR 签署状态 |
| 原样保留历史 ADR 正文 | 本次授权只增顶部精确说明与状态；受保护历史/规则不删除 |
| 本设计保持 draft | spec v0、UX 尚未审批，未冻结的字段/端口不得派发生产实现 |

| 轮/范围 | 检查方 | 结论 | 遗留去向 |
| --- | --- | --- | --- |
| 输入意图收据，0edf8c2ae8 的已核接缝 | Gemini 4 Carbon 整合；Claude Opus、Codex gpt-6.1-sol 独立审查 | 继承 P-01～04；不声称评审本设计 | 本规格来源与 ADR |
| R1：Layer 0 架构/规格/设计 + Layer 1 样张合流快照 `860984470f` | 非作者双模型对抗审查：Claude Opus（`44e4b68d`）+ Gemini 4 Carbon（`82c5a61e`）审 Layer 0；Codex `gpt-6.1-sol`（`01a23f40`）+ Gemini 4 Carbon 审 Layer 1 样张 | `CONCERNS` → 一轮合并吸收完成：① `ADR-056` 卸壳条件改为 `ui-mac/src/{renderer,main,preload,shared}` 对旧包/`engine-adapter` 生产导入清零并补齐跨进程指纹与类型调用方；② `ADR-058`/§4.3 收缩为窗口内两类 `WebContentsView`，main 直读 `getZoomFactor()`、收编 MCP guest `resize` 并补 `railPreview` 产物打开口，独立 HTML 窗口不随切页隐藏；③ §4.5 补 `authority-invalid` 默认值重基恢复、值确定时提交及工具策略等分权边界；④ `ADR-057` 棘轮覆盖全部存量 `renderer` 旧目录并统一 7 态 `Status`；⑤ §4.4 以咽喉测试直比 `shared` 清单替代构建期代码生成；⑥ `spec.md` 补 `saveCopy`/`projectUsage`/账户更新与会话项目管理保留行；⑦ 样张同步补齐全模式 `搜索… ⌘K`、窄栏设置键、预览历史/跨任务/快速查看、富块交互及去硬编码色值 | 无阻塞遗留；`settings-authority-client` 的 `Settings` 别名归 Layer 2 收口至 `shared/settings-adapters.ts` |

**尚属推断或未核**：NativePlacement 对现有两个窗口内 carrier 的完整接线行为、chart/datatable 完整 schema、所有 runtime 的具体新 provider 签名与能力端口、统一 IPC 域方法表尚无冻结实现；这些属于后续设计增量，不能凭 ADR 省略。UI 样张已在 `docs/design/2026-12-04-ux-v2-samples/` 完成 8 组无头 Chromium 渲染自检并同步吸收跨模型审查意见，待与本草案一并交 owner 审批。上述事项不阻塞本轮文档草案交付，但不满足生产实现 Ready；owner 拍板后对受影响契约冻结。

文档检查说明：`git diff --check` 与变更 Markdown 相对链接检查通过；同一 docs contract 检查器对当前 worktree 返回 60 项仓库既有错误（如 `README.md` 项目链接、历史缺失链接、`docs/evidence/` 旧布局和旧 plan 文件），未将它们扩大为本轮治理工作。生成索引中已有 `impharaon/alpha-work:INT-safety` / `impharaon/alpha-work:INT-upstream-upgrade-readiness` 裸跨仓引用亦随之报告；未改其受保护来源。新 spec/design 的跨仓 INT 名称已带仓前缀，不新增该类错误。`affected-tests --list` 输出 `affected tests: 408 of 814 test files`（只列范围，未执行测试）；本轮无生产代码变更、未运行全包或 gate。
