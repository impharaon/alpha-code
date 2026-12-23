---
id: DESIGN-desktop-ux-standardization
title: 桌面前端分层与预览富块边界
summary: 冻结分层、组件门禁、原生视图协调、富块格式与 U-06 前后端领域接口契约，供 Slice 1～4 按 plan.md 分层实施。
kind: tech-design
status: approved
spec: SPEC-desktop-ux-standardization
spec_version: 1
review:
  rounds: 2
  reviewed_sha: f0b0e29456
  verdict: concerns-absorbed
owners: [owner]
last_reviewed: 2026-12-04
---

# DESIGN-desktop-ux-standardization｜桌面前端分层与预览富块边界

> **状态与适用范围（2026-12-23 登记）**　原状态 `frozen` 指「技术设计审查后由编排器冻结」，契约 1.1 不再使用这个词，改记为 `approved`，含义不变，也不是新的 owner 批准。
>
> - 历史基线：按规格 v1 冻结（2026-12-04），两轮审查。
> - 已批准的要求：规格 v1，owner 2026-12-04 批准，条款未变。
> - 现在怎么用：SolidJS 组件、preload 端口、IPC 领域接口和原生视图协调器只适用于旧端 `packages/ui-mac`。原生端只继承 ADR-056#frontend、ADR-057#ui、ADR-058#preview 的共同原则，界面与模块按统一设计实施，用户能力由 T24 逐项对照。


## 1. 依据

本设计承接已批准的 [规格 v1](spec.md)（U-05）与 [已批样张](../../design/2026-12-04-ux-v2-samples/self-check.md)，覆盖 BR-01～10 / AC-01～14。长期决定只由 [ADR-056](../../../docs/decisions/ADR-056-frontend-sovereignty-and-module-graph.md)、[ADR-057](../../../docs/decisions/ADR-057-headless-design-system-and-ratchet-gate.md)、[ADR-058](../../../docs/decisions/ADR-058-native-view-coordinator-and-rich-blocks.md) 持有。

- 已批输入：[impharaon/alpha-work:INT-desktop-ux-standardization I-01～I-14](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/INT-desktop-ux-standardization.md)、[P-01～P-04](https://github.com/impharaon/alpha-work/blob/7ed48b6ddcac7f2cc1eeebfc4ddea277fe46a6f2/docs/intents/discussions/INT-desktop-ux-standardization.md) 与 [前端权威 I-01～I-04](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/intents/INT-frontend-authority-architecture.md)；出处与 owner 原话见 spec 来源。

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

以下 TypeScript 为冻结契约（2026-12-04，Slice 1 冻结）：Slice 1～3 按此实现，既有服务的错误码与身份校验直接复用原定义。§4.4 的格式清单已落为生产模块；其余端口随 [plan.md](plan.md) 对应切片落地，签名变化须先改本节。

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
  | { kind: "InlineMedia"; workspace: WorkspaceIdentity; sessionID: string; partID: string; name: string; mime: string; url: `data:${string}` }
type PreviewHistory = { entries: readonly PreviewSource[]; cursor: number }
```

`McpViewOwner`、`McpViewToolData` 原定义在 `shared/mcp-app.ts:12`、`:14`，`CloudArtifactMeta` 在 `preload/types.ts:1267`，不复制。WorkspaceIdentity 保留现有 serverKey/directory 语义，不创造第二个 workspace 注册表。RunArtifact 字段对应既有 RunArtifactIdentity；已落盘产物从 `runArtifacts.inspect` 解析并校验 sha256，尚未落盘的纯云端产物通过 `cloud.artifacts(runId)` / `cloudMeta` 展示元数据并触发 `cloud.downloadArtifact` 流式落盘后再交 `runArtifacts.verify`；历史不保存 bearer、host URL、临时 native viewId 或将绝对路径当授权。

新历史默认 `{ entries: [], cursor: -1 }`；打开新来源截断前进段并追加，替换一个预览位置；前后只移动到现有条目，不设人为数量/期限。路径必须经现有 workspace 解析/包含校验；artifact 按原三元身份 resolve/verify，错误使用既有服务结果且保留失败来源供重试。MCP 重开重新验证连接/所有权，按现有 `invalid-resource | connection-closed | view-closed | denied` 回报；不把不存在端口变成虚构自动恢复。快照 hash 对应 markdown 字节；重开快照不要求源消息仍挂载。InlineMedia 是时间线里没有文件路径的 `data:` 图片（#1503），内容即快照，按产生它的 part 区分同名图片，只交给被动解码的图片元素。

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

冻结的端口（Slice 2 落地）：

| 端口 | 方向/通道 | 签名 | 说明 |
| --- | --- | --- | --- |
| 原生放置 | renderer → main，`ipcMain.handle("native-view-place")`；preload `nativeView.place` | `(placement: NativePlacement) => Promise<NativePlacementResult>` | 唯一显隐/坐标写入口；同一 window 串行处理，后到者覆盖先到者 |
| 菜单缩放重算 | main 内部 | `coordinator.reapply(win)` | `desktop-menu-actions.ts` 的缩放菜单与 `windows.ts` 快捷键缩放都在 `setZoomFactor` 后调用，并补调 `updateZoom` |
| MCP 宿主显隐 | main 内部 | `mcpCarrier.setVisible(viewId: string, visible: boolean): void` | 只由协调器调用；guest `resize` 改为向协调器报告尺寸，仅当 `viewId === targetId` 且可见时应用 |
| 右栏产物预览 | renderer → main，`"rail-preview-open-artifact"`；preload `railPreview.openArtifact` | `(directory: string, runId: string, artifactId: string, kind: RailPreviewKind, bounds: RailPreviewBounds) => Promise<RailPreviewOpenResult \| { ok: false; code: "artifact-error"; reason: string }>` | 复用 `shared/file-viewer.ts` 的 `RailPreviewKind`/`RailPreviewBounds`/`RailPreviewOpenResult`；main 按三元身份 `runArtifacts.inspect` 解析并通过 sha256 校验后才打开。解析/校验失败时 `resolveArtifact`（`packages/ui-mac/src/main/artifact-service.ts:1373`）返回 `{ ok: false, reason }`，桥原样带回 `reason` 并标 `code: "artifact-error"`，不展示；打开阶段的拒绝仍是 `FileViewerRefusal` |

`railPreview.setBounds`/`setVisible` 在协调器接管后只供协调器内部使用，renderer 不再直接调用（Slice 2 删除对应 preload 暴露）。这些端口不取代现有内容授权服务。

### 4.4 富块与模型感知

```ts
type RichBlockKind = "mermaid" | "chart" | "datatable" | "callout" | "math"
type RichBlockIdentity = { kind: RichBlockKind; contentHash: string; layoutKey: string }
type RichBlockInstance = { dispose(): void }
```

`shared/` 零 import schema 描述拥有格式与版本；`RichBlockRegistry` 持有解析、校验与 island 适配器，返回可释放实例。hash 来自内容，layoutKey 纳入实际宽度、主题、字体等影响尺寸的输入；缓存不是另一份消息存储。morphdom 更新未变岛返回 false；删除/替换必 dispose。Mermaid 输出单独净化，chart/datatable 不执行代码，不允许以图表绕过 HTML/MCP 隔离。

**格式清单已冻结并落地**：[`packages/ui-mac/src/shared/rich-block-manifest.ts`](../../../packages/ui-mac/src/shared/rich-block-manifest.ts)（`RICH_BLOCK_MANIFEST_VERSION = 1`）。围栏语言 `mermaid`（原文）、`chart`（JSON：`type: bar|line|area|donut`、`labels: string[]`、`series: {name, values: number[]}[]`、可选 `title`/`unit`/`max`；series 与 labels 等长、值为有限数，donut 不得为负，未知字段拒绝）、`datatable`（JSON：`columns: {key, label, align?: left|center|right, sortable?}[]`、`rows: Record<key, string|number|boolean|null>[]`；key 唯一、行内只许已声明列）、`callout <info|success|warning|error> [标题]`（正文为 Markdown）、`math` 与 `$...$`/`$$...$$`（只校验非空与花括号配平）。入口 `parseRichFence(info, body)` / `parseMath(tex, display)` 返回 `{ ok: true, kind, spec } | { ok: false, kind, error }`，失败只给可读原因，不抛错。`renderRichBlockPromptSummary()` 为模型窄摘要（UTF-8 ≤ 300 B，现 271 B）。本清单不设行数、点数等数量上限。`main/codepuppy-behavior.ts` 保持零 import 字符串字面量（约 250 B 窄摘要），由 `config-injection-throat.test.ts` 直接与 `shared/` 零 import 清单做逐字一致性断言，并由 `ext/src/context-injection.ts` 既有预算快照核对 UTF-8 字节上限，省去构建期代码生成脚本。重型内容走按需技能；不新增运行时配置开关。

### 4.5 设置、领域服务与门禁

- `CodePuppySettings` 更新入口复用 `settingsAuthorityCoordinator.update(change)`（类型统一收口至 `shared/settings-adapters.ts`）：串行队列基于最新 authority 做变更，既有 revision conflict 最多内部重基两次；开关/单选/下拉在选择时提交，数值/文本输入在值确定时（`change` / `blur`）提交，避免按键中途触发校验闪烁。当读取返回 `{ ok: false, code: "authority-invalid", revision }` 时，保留显式修复入口以 `{ value: CODEPUPPY_SETTINGS_DEFAULTS, revision }` 作为重基初值覆写恢复，避免移除总保存按钮后损坏的本地设置无法落盘修复。工具策略（`settings.tsx:682`）、出网围栏、BYOK 密钥与 WSL 保持各自既有即写领域服务，不强绕 `settingsAuthorityCoordinator` 制造第二权威。订阅 `subscribe` 的释放归页面生命周期，队列归 window，不因切页取消。
- 类型化领域服务保留 existing preload 的授权/错误结果；229→约100 是收敛方向，不为了数量合并无关业务。没有新增 HTTP route、认证机制或数据表。
- 门禁（Slice 1 落地）：`scripts/assert-frontend-design-system.ts` 用 TypeScript 编译器 AST 检查 TSX/TS（intrinsic `<button>/<input>/<select>/<textarea>/<svg>`、小写标签上的组件 role、小写 HTML 标签的 `title=`；`<svg><title>` 与组件 `title` prop 不算），用 CSS 声明解析检查颜色字面量（hex/rgb/hsl/oklch/命名色，`var()`、`transparent`、`currentColor`、`inherit` 等语义值除外）与 `design-system/tokens.css` 之外的 `--a-*` 重声明，并解析静态/动态 import 检查四层方向与跨 feature 深导入。五层新目录零容忍；`src/renderer/` 其余存量路径按 `scripts/frontend-design-ratchet.tsv` 双向棘轮（超出即红，变少而未下调同样红）。门接在 `scripts/codepuppy-check.sh` 预留的 `[6/14]` 位，不进 `CI_STEPS`（`codepuppy-ci` 无对应步）。落地细则：内联 `style` 同样查颜色与 `--a-*`；`color-mix()` 只是用令牌调色，本身不算字面量，其参数照常逐个检查；`iframe` 的 `title` 是可访问名称而非原生提示，不计；`tokens.css` 内同一规则块重复声明或空值即红；feature 公开入口约束同样适用于 `shell/`；新五层不允许不可静态解析的 `import(expr)`；ADR-056 要求的「生产 renderer 零 `*-test-runtime.*`」在新五层零容忍，存量 29 个按同一棘轮只减不增，随所在目录迁移删除。Slice 1 基线实测 139 格、668 处（`bun scripts/assert-frontend-design-system.ts --report` 可复现）。ADR-057 决定 4 第三点中「字号、radius、shadow、z-index 只能消费令牌」未在 Slice 1 机械化：已批样张组件 CSS 本身含 30 处字面字号、40 余处字面圆角，先令牌化再上闸，见 §10。
- 令牌过渡：`design-system/tokens.css` 是 `--a-*` 唯一声明文件。旧界面的值留在 `:root`（浅/深/跟随系统三块，供 `codepuppy-ui/` 存量组件与既有对比度棘轮）；已批 V2 值作用在 `.ui-root` 作用域（同样三块），设计系统组件与 Slice 3 新外壳挂在 `.ui-root` 内。Slice 3A 外壳在应用根挂 `.ui-root` 时删除 `:root` 旧值块与仅旧界面使用的令牌，并同步更新依赖旧值的对比度/权限色断言；在此之前生产界面观感不变。`codepuppy-ui/tokens.css` 只 `@import` 唯一源。

### 4.6 前后端领域接口（U-06）

owner U-06：「应该增加前后端的接口的对齐吧，如果后端缺少必要的接口也应该增加对吧。不必考虑向后兼容 0.2.x 0.1.x 的版本了，可以卸掉一些包袱做瘦身」。以下 preload 领域服务由 main 持有数据与凭据，renderer 只经 `services/` 消费；都不新增跨仓网络接口（§7）。缺端口的数据源在对应切片补 main 侧实现，不在 renderer 拼装。`Status` 见 §4.1。

```ts
// activity —— Slice 3C；聚合 CloudRunTracker、codepuppy-artifact-download、运行环境下载、MCP 后台任务
type ActivityKind = "cloud-run" | "artifact-download" | "runtime-download" | "mcp-task"
type ActivityItem = {
  id: string; kind: ActivityKind; title: string; status: Status
  progress?: { done: number; total?: number; unit: "bytes" | "steps" }
  origin?: { directory: string; sessionID?: string }
  cancellable: boolean; startedAt: number; updatedAt: number; error?: string
  // #2000:来源的连接器 / 本机组件名(MCP 服务名、运行环境 id);活动行据它挑设计系统已有的品牌标记,认不出用种类图标
  source?: string
}
type ActivityService = {
  snapshot(): Promise<{ revision: number; items: ActivityItem[] }>
  onUpdate(cb: (delta: { revision: number; upserts: ActivityItem[]; removed: string[] }) => void): () => void
  cancel(id: string): Promise<{ ok: true } | { ok: false; code: "not-found" | "not-cancellable" | "failed"; message?: string }>
}

// account —— 复用既有 summary/transactions；新增 7 日序列，main 用 summary.usageSeries 与钱包域账本按日聚合
type AccountService = {
  summary(): Promise<AccountResult<AccountSummary>>
  transactions(limit?: number): Promise<AccountResult<{ transactions: AccountTransaction[] }>>
  dailyUsage(days: 7): Promise<AccountResult<{ days: Array<{ date: string; tokens: number; spendFen: number }> }>>
}

// memory —— Slice 3C；真源为用户工作目录 Memory/*.md（ADR-025/031/045），渲染文件由 main 同步重渲
type MemoryScope = { kind: "project"; projectKey: string } | { kind: "user-private" } | { kind: "unassigned" }
type MemoryItem = { id: string; title: string; scope: MemoryScope; revision: string; relPath: string; updatedAt: number; state: "active" | "candidate" }
type MemoryError = { ok: false; code: "not-found" | "conflict" | "invalid" | "io"; message: string }
type MemoryService = {
  list(): Promise<MemoryItem[]>
  read(id: string): Promise<{ ok: true; item: MemoryItem; body: string } | MemoryError>
  upsert(input: { id?: string; title: string; body: string; scope: MemoryScope; baseRevision?: string }): Promise<{ ok: true; item: MemoryItem } | MemoryError>
  delete(ids: string[]): Promise<{ ok: true; deleted: string[] } | MemoryError>
  confirmCandidate(id: string): Promise<{ ok: true; item: MemoryItem } | MemoryError>
  openFolder(): Promise<void>
  onChange(cb: () => void): () => void
}

// sessionInspector —— Slice 3C；上下文来源取 ext 注入库存与引擎会话，导出走 main 保存对话框
// tokens 是粗估，给人看大小；连接器的工具定义量不出大小，没有 tokens（#2000）
type ContextSource = { kind: "instruction" | "skill" | "mcp" | "memory"; id: string; label: string; tokens?: number }
// 已用分四类：规则与记忆、技能（本会话真带入的）、文件与工具结果、对话（其余）
type ContextGroups = { rules: number; skills: number; files: number; conversation: number }
type SessionRef = { directory: string; sessionID: string }
type SessionInspectorService = {
  // 输入框圆环的水位：切会话就读，只读到最近一次报了用量的回复（#2000 F6）
  contextBreakdown(ref: SessionRef): Promise<
    | { ok: true; usedTokens: number; windowTokens: number | null }
    | { ok: false; code: "not-found" | "unavailable"; message: string }
  >
  // 上下文弹层的来源与分项：只在弹层打开时读（#2000）
  contextDetail(ref: SessionRef): Promise<
    | { ok: true; sources: ContextSource[]; groups: ContextGroups; usedTokens: number; windowTokens: number | null }
    | { ok: false; code: "not-found" | "unavailable"; message: string }
  >
  stats(ref: SessionRef): Promise<
    | { ok: true; messages: number; userTurns: number; toolCalls: number; tokens: { input: number; output: number; cacheRead: number }; startedAt: number; updatedAt: number }
    | { ok: false; code: "not-found"; message: string }
  >
  exportSession(ref: SessionRef & { format: "markdown" | "json" }): Promise<{ ok: true; savedTo: string } | { ok: false; code: "cancelled" | "not-found" | "io"; message?: string }>
}

// runtimes —— Slice 3C；LibreOffice / 本地语音模型 / CLI 复用既有安装器，WSL 只读状态并跳转既有 WSL 设置
type RuntimeId = "libreoffice" | "sensevoice" | "cli" | "wsl"
type RuntimeStatus = {
  id: RuntimeId; state: "ready" | "missing" | "installing" | "error" | "unsupported"
  version?: string; detail?: string; progress?: { done: number; total?: number }
  actions: Array<"install" | "update" | "repair" | "open-settings">
}
type RuntimesService = {
  status(): Promise<RuntimeStatus[]>
  installOrUpdate(id: Exclude<RuntimeId, "wsl">): Promise<{ ok: true } | { ok: false; code: "unsupported" | "busy" | "failed"; message?: string }>
  onChange(cb: () => void): () => void
}
```

`AccountResult`/`AccountSummary`/`AccountTransaction` 原定义在 `preload/types.ts:261`～`:290`，不复制。取消只转发到来源已有的取消口，来源不可取消即 `cancellable: false`（不新设取消资格）。删除记忆、导出会话都只在用户显式操作时执行。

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

Slice 1 只建 `renderer/design-system/`（及 `shared/rich-block-manifest.ts`）；其余三层目录随 Slice 2/3 建立并同步 `modules.md`。

### 6.1 0.1.x / 0.2.x 兼容包袱退役清单（U-06，Slice 2）

按 U-06 不再兼容 0.1.x/0.2.x，以下在 Slice 2 依赖清零后整体删除，同一提交同步 `scripts/docs-gates.sh`、`scripts/old-name-exceptions.tsv`、`scripts/module-size-ratchet.tsv` 等登记：

| 类别 | 对象 |
| --- | --- |
| 冻结前端包与补丁仪式 | `packages/codepuppy-{app,ui,session-ui,sdk-v1,core-util}`、两份 vendored `.tgz` 客户端、`frontend/` pin 与补丁、`scripts/assert-frontend-patch-roundtrip.sh`、`codepuppy-check.sh` 第 [2/14] 步与对应 typecheck 行 |
| 适配层 | `packages/ui-mac/src/engine-adapter/` |
| 一次性迁移 | `main/naming-migration*.ts`、`main/keychain-name-migration.ts`、`main/codepuppy-migrate.ts`、`main/project-hidden-dir-migration.ts`、`tabs-preclean`（`main/` 与 `shared/tabs-preclean-contract.ts`）、`main/cloud-mcp-auth-sweep.ts`。命名迁移族里 ADR-053 数据根迁移仍用的旧名常量与会话库快照改写 SQL 留在 `main/legacy-data-names.ts` |
| 死 IPC | 经调用点普查无生产调用方的 0.1.x/0.2.x 通道；仍有用户可达能力的先承接再删 |

删除前逐项确认无生产调用方（`rg` 两条独立轴）；ADR-053 的数据根迁移与旧来源保留不在清单内。`main/first-party-seed.ts` 不是一次性迁移：第一方预装包的随包清单读取与 semver 比较有 7 个稳态调用方（`packages-store/{catalog,packages}.ts`、`ext-install-planner.ts`、`ext-package-uninstall.ts`、`first-party-reconcile.ts`、`host-code-supervisor.ts`、`remote-catalog.ts`），保留。

被否决：先新壳后底座（双路由/PTY 丢失）、独立设置写队列（重复版本权威）、仅路径预览（丢云产物/MCP 重开）、把独立 HTML 系统窗口随主窗口切页隐藏（未获授权的用户惊奇）、运行时 main 导入 renderer（跨世界依赖）、统一阻塞审批卡（增加用户打断）。

## 7. 跨仓边界

本设计不新增跨仓网络接口、计费口径或平台 schema 变更；云任务、账户额度、扩展签名目录继续消费 `alpha-platform` / `alpha-web` 既有契约。

## 8. 拆分决定

实施分四个切片，顺序、文件与证明见 [plan.md](plan.md)：Slice 1（#1909）设计系统、门禁与富块清单；Slice 2（#1910）运行时切离旧包与原生协调器；Slice 3（#1911）三条不重叠并行车道；Slice 4（#1912）v0.3.2 发版。没有跨仓新接口或新增云端交付约定。

## 9. 回滚

不适用：本轮只写受授权文档，无数据迁移或不可逆变更；不新设双读/兼容期/运行时回退开关。

## 10. 裁决与审查结论

| 送审前裁决 | 依据/版本 |
| --- | --- |
| 三份正交 ADR、底座先行、保活、单一预览、标准组件及门禁 | 已批意图 U-04 / 前端权威 U-01；不重开已批方向 |
| ADR-047 保持原 `status: proposed` | 仅顶部补充前端 adapter 条款由 ADR-056 局部替代，不越权改动引擎换代 ADR 签署状态 |
| 原样保留历史 ADR 正文 | 本次授权只增顶部精确说明与状态；受保护历史/规则不删除 |
| 本设计冻结（2026-12-04） | spec v1 与样张经 U-05 批准；U-06 补前后端接口对齐与包袱退役；本节契约供 Slice 1～4 实施 |

| 轮/范围 | 检查方 | 结论 | 遗留去向 |
| --- | --- | --- | --- |
| 输入意图收据，0edf8c2ae8 的已核接缝 | Gemini 4 Carbon 整合；Claude Opus、Codex gpt-6.1-sol 独立审查 | 继承 P-01～04；不声称评审本设计 | 本规格来源与 ADR |
| R1：Layer 0 架构/规格/设计 + Layer 1 样张合流快照 `860984470f` | 非作者双模型对抗审查：Claude Opus（`44e4b68d`）+ Gemini 4 Carbon（`82c5a61e`）审 Layer 0；Codex `gpt-6.1-sol`（`01a23f40`）+ Gemini 4 Carbon 审 Layer 1 样张 | `CONCERNS` → 一轮合并吸收完成：① `ADR-056` 卸壳条件改为 `ui-mac/src/{renderer,main,preload,shared}` 对旧包/`engine-adapter` 生产导入清零并补齐跨进程指纹与类型调用方；② `ADR-058`/§4.3 收缩为窗口内两类 `WebContentsView`，main 直读 `getZoomFactor()`、收编 MCP guest `resize` 并补 `railPreview` 产物打开口，独立 HTML 窗口不随切页隐藏；③ §4.5 补 `authority-invalid` 默认值重基恢复、值确定时提交及工具策略等分权边界；④ `ADR-057` 棘轮覆盖全部存量 `renderer` 旧目录并统一 7 态 `Status`；⑤ §4.4 以咽喉测试直比 `shared` 清单替代构建期代码生成；⑥ `spec.md` 补 `saveCopy`/`projectUsage`/账户更新与会话项目管理保留行；⑦ 样张同步补齐全模式 `搜索… ⌘K`、窄栏设置键、预览历史/跨任务/快速查看、富块交互及去硬编码色值 | 无阻塞遗留；`settings-authority-client` 的 `Settings` 别名归 Layer 2 收口至 `shared/settings-adapters.ts` |
| R2：冻结增量（§4.3 端口表、§4.4 格式清单、§4.5 门禁与令牌过渡、§4.6 领域接口、§6.1 退役清单）+ Slice 1 实现 `f0b0e29456`（作者 Claude Opus，#1909 实施车道） | 非作者对抗审查：Codex `gpt-6.1-sol`（`01a24049`，U-05） | `FIX-THEN-MERGE`，0 Blocker / 7 Major，一轮全部吸收：① Slider 受控时内部保留当前值，键盘/拖动不回弹，结束时才提交；② SchemaForm 支持 MCP 多选 `type: "array"`（`items.enum`/`items.anyOf`、`minItems`/`maxItems`），解析、初值、校验、提交与复选组界面一致；③ RadioGroup 带禁用原因的项保留键盘焦点（`aria-disabled` + `aria-describedby` 指向原因），只阻止选中；④ 图表刻度小量级不归零（`niceScale(0, 0.001)`），支持正负值并以零为基线；⑤ 门禁对大写组件标签的 `style={{…}}` 同样检查；⑥ 门禁按括号配对展开 `var(--x, 回退)`，回退值（含嵌套）里的颜色字面量照常拦截；⑦ 本表 §4.3 `rail-preview-open-artifact` 返回类型补 `artifact-error` 分支，V2 令牌 `--a-perm-allow` 改为 #1550 一档一色的靛蓝（浅 `#4f46e5` / 深 `#818cf8`），不再与 `--a-warning` 琥珀同值。旧目录棘轮基线未变（139 格 / 668 处） | 无阻塞遗留 |
| R3：Wave 3 实现 `6c35bda981`（作者 Claude Opus，#1910/#1911） | 非作者对抗审查：Gemini 4 Carbon R1 | `FIX-THEN-MERGE`，0 Blocker / 6 Major / 4 Minor + 2 ARCH，一轮全部吸收（单一顶栏与右栏开关、排队撤回投影、「所有项目」记忆、富块 CSV、四模式顶栏右侧、连接器应用进唯一预览页签；明细与证明见 [plan.md](plan.md) Pass 3D 一条） | 无阻塞遗留 |

**已知未闭合**：① ADR-057 决定 4 的「字号/radius/shadow/z-index 只消费令牌」未机械化（见 §4.5），需先把样张组件 CSS 的字面尺寸令牌化；② `activity` 的 MCP 后台任务在途列表依赖引擎侧 `McpTaskTracker` 向 main 暴露快照的端口（ADR-054），Slice 3C 先核实再接；③ `runtimes` 中 CLI 与本地语音模型的现有安装器入口在 Slice 3C 普查。三项都不阻塞 Slice 1。

文档检查说明（Slice 1 冻结提交）：本设计随 #1909 冻结，冻结增量与生产代码同一分支提交；各 AC 的测试与一次性核验命令记在 [plan.md](plan.md) 的 Slice 1 证明表。早先「无生产代码变更」的说明只适用于冻结前的文档轮，已不成立。
