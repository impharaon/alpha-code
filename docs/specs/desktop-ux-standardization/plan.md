---
id: PLAN-desktop-ux-standardization
title: 桌面界面与使用体验统一 实施计划
summary: 四个交付切片:Slice 1 设计系统与机械门,Slice 2 运行时切换与旧包退役,Slice 3 三条并行界面车道,Slice 4 发版 v0.3.2
kind: plan
status: active
spec: SPEC-desktop-ux-standardization
design: DESIGN-desktop-ux-standardization
owners: [owner]
last_reviewed: 2026-12-04
---

# PLAN-desktop-ux-standardization｜桌面界面与使用体验统一 实施计划

按 [spec v1](spec.md)(owner U-05 批准)与[冻结设计](design.md)分四个切片交付。设计决定只在 design.md,这里只写落在哪些文件、按什么顺序、用什么证明。父 Story #1908。

## Slice 1 · 设计系统与机械门(#1909)

- 依据:spec v1 AC-01(组件层)、AC-08/AC-09(格式清单);design §4.3 端口表、§4.4 富块清单、§4.5 门禁与令牌过渡、§4.6 领域接口、§6.1 退役清单;ADR-056 §3、ADR-057、ADR-058 决定 5。
- 核对:待编排器核对(本节与实现同分支提交)。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/package.json`、`bun.lock` | 按 catalog 加 `@kobalte/core`、`@corvu/drawer`、`solid-sonner`、`@tanstack/solid-virtual`、`dompurify`;仍只有一份 solid-js |
| `packages/ui-mac/src/renderer/design-system/tokens.css` | `--a-*` 唯一声明源:旧值层在 `:root`,V2 值层在 `.ui-root`(design §4.5);`codepuppy-ui/tokens.css` 只导入它;三个依赖令牌文件路径的棘轮测试改读新路径 |
| `design-system/components.css` | 已批样张的组件样式 + 运行时绑定节(无头库的 data-* 状态、键盘可达的行内动作),只用令牌 |
| `design-system/{contracts,cross-cutting,icons,shortcut,schema-form,index}` | 横切契约(七态状态、四态边界、禁用原因)与唯一公开入口 |
| `design-system/primitives/`、`spatial/`、`patterns/`、`rich/` | 四层约 42 个单元(design §4.5 与 [components.md](../../design/system/components.md));纯逻辑拆到 `rich/{table,chart-geometry,code-tokens,media-time,zoom}.ts` |
| `packages/ui-mac/src/shared/rich-block-manifest.ts` | 零导入富块清单、校验器与约 270 B 的模型摘要 |
| `scripts/assert-frontend-design-system.ts`、`scripts/frontend-design-ratchet.tsv` | 机械门与存量双向棘轮;接在 `scripts/codepuppy-check.sh` 的 `[6/14]`,不进 `CI_STEPS` |
| `.gate-tests` | 门测试读取 renderer 与登记簿;新 cases 文件登记到 subprocess 宿主的 reads |
| `docs/runbooks/ci.md`、`docs/design/{PAGE-MAP.md,current/README.md,system/tokens.md,system/components.md}` | `[6/14]` 新步;V2 样张升为当前视觉权威 |

### 顺序
1. 依赖(`e9ff325de5`)→ 令牌唯一源与组件样式(`7ef02890c6`,跑三个令牌棘轮测试)。
2. 富块清单(`47445317ca`,`rich-block-manifest.test.ts`)。
3. 四层组件(`aacc63daed`,ui-mac typecheck)。
4. 机械门(`76ff846d69`,`ratchet-gate.test.ts`、`local-gate-parity.test.ts`)。
5. 组件与契约测试(`746e41887c`,`design-system.test.ts` 与 subprocess 宿主的 #1909 一行)。
6. 设计冻结、本计划与 UX 权威文档(本提交)。

### 风险
- 令牌合并改变现有观感:用两层作用域隔开,生产界面仍走旧值层,既有对比度/权限色棘轮不变;删旧层归 Slice 3A。
- 门对存量恒红会逼出 `--no-verify`:存量按实测基线登记(139 格、668 处),只拦新增与该降未降。
- 组件尚无页面消费,真实交互回归要到 Slice 3 才出现:本切片用 happy-dom 挂真组件覆盖关键契约。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01(组件层) | `test-component/design-system.cases.ts`(14 例),经 `src/renderer/subprocess-cases.test.ts` 的「#1909 设计系统真组件」一行 | integration:受影响 PR 与夜间 | 去掉静默期、`aria-describedby` 或提交前校验,对应用例实测转红 |
| AC-01(契约) | `src/renderer/design-system/design-system.test.ts`(18 例):七态闭集、四态收敛、快捷键、表格、图表、SchemaForm、着色、单一 solid-js | integration | 闭集外值不判失败、空值当 ready、依赖带入第二份 solid-js ⇒ 断言不等 |
| AC-08 / AC-09(格式) | `src/shared/rich-block-manifest.test.ts`(9 例) | integration | 坏图表/坏表格被接受,或摘要漏类型、超过 300 B ⇒ 红 |
| design §4.5 门禁 | `src/renderer/design-system/ratchet-gate.test.ts`(22 例);本地门 `[6/14]` | integration;本地门每次 push | 关掉 role 判据或「少了要下调」判据,实测 4 例转红 |
| design §4.5 令牌唯一源 | `codepuppy-ui/contrast-ratchet.test.ts`、`perm-tier-color.test.ts`、`settings-surface-ratchet.test.ts` 改读 `design-system/tokens.css` | integration | 旧值层被改动 ⇒ 对比度与权限色断言红;门对 `tokens.css` 之外的 `--a-*` 声明报红 |
| 一次性 | `bun run --cwd packages/ui-mac typecheck` → `No type errors in 2,224 files`;`bun scripts/assert-frontend-design-system.ts` → 139 格 668 处相等;`bash scripts/assert-module-size.sh` → 仅 `origin/alpha` 既有的 `packages-store/index.ts` 告警,本分支未改 `src/main` | 一次性 | — |

### 偏离记录
- 2026-12-04 · 组件测试不叫 `design-system.test.tsx`:进程内 bun 按 React 编译 JSX,真 Solid 挂载改放 `test-component/design-system.cases.ts`(subprocess 宿主),纯逻辑放 `design-system.test.ts` · `746e41887c`。
- 2026-12-04 · 第二层组件目录叫 `design-system/spatial/` 而不是 `shell/`,避免与 renderer 的 `shell/` 层在模块图门里混淆 · `aacc63daed`。
- 2026-12-04 · ADR-057 决定 4 的「字号/radius/shadow/z-index 只用令牌」未机械化,已批样张 CSS 自带字面值,先令牌化再上闸(design §4.5、§10) · `76ff846d69`。
- 2026-12-04 · 存量 29 个 `*-test-runtime.*` 按棘轮只减不增,而非本切片清零;新五层零容忍 · `76ff846d69`。
- 2026-12-04 · 门把 `color-mix()` 本身与 `iframe` 的 `title` 判为合法(前者只用令牌调色、参数仍逐个检查;后者是可访问名称) · `76ff846d69`。

## Slice 2 · 运行时切换与旧包退役(#1910)

- 依据:spec v1 AC-03、AC-04(恢复入口)、AC-05/AC-06(产物打开口);design §4.1～§4.3、§6.1;ADR-056 决定 1～2、ADR-058 决定 3。
- 核对:待编排器核对(本节与实现同分支提交)。本车道交付 2a(下表);渲染端底座切换与删包按「偏离记录」的拆分另行派发。

### 改动(2a,本车道已提交)
| 文件 | 改什么 |
| --- | --- |
| `src/shared/native-view.ts` | `NativeHost`/`DesktopMode`/`NativePlacement`/`NativePlacementResult` 与不可信输入解析(design §4.3 冻结形状) |
| `src/main/native-view-coordinator.ts` | 窗口内 `railPreview`/`mcpView` 的唯一显隐与坐标写者:新视图先隐藏;仅当放置点名、`chat`、无强模态时显示;CSS × `getZoomFactor()` 一次换算;`invalid-placement`/`host-unavailable`;MCP 应用自报尺寸只在可见目标上生效且只能收缩;`native-view-place` IPC |
| `src/main/rail-preview-host.ts` | 打开时不再直设坐标(交协调器);删 renderer 直设坐标/显隐的两个通道;新增 `rail-preview-open-artifact`(resolve + 全量 sha256 复核为 verified 才打开,失败带回 reason) |
| `src/main/mcp-app-{host,host-electron,ipc}.ts`、`src/shared/mcp-app.ts` | 载体补 `setVisible`;`mcp-view-act` 不再收 `bounds`;应用 `size-changed` 经协调器 `guestResize` |
| `src/main/{windows,desktop-menu-actions,ipc}.ts` | 菜单缩放、快捷缩放、renderer 设缩放后都重算原生视图;菜单缩放补调 `updateZoom` |
| `src/preload/{index,types}.ts` | `nativeView.place`、`railPreview.openArtifact`;删 `railPreview.setBounds/setVisible` |
| `src/renderer/services/native-view.ts`、`src/renderer/stores/native-view.ts` | 首个 services/stores 模块:窗口级放置源并入模式(扩展/自动化/设置)与强模态;右栏查看器(`file-viewer-io/view`)与 MCP 视图(`mcp-app-rail`)只认领位置 |
| `src/shared/settings-adapters.ts`、`codepuppy-ui/settings-authority-client.ts` | `SettingsAuthorityCoordinator` 收口 shared(不再从冻结 app 取类型);`repair()` 以 `{ value: CODEPUPPY_SETTINGS_DEFAULTS, revision }` 重基覆写 `authority-invalid`,`update()` 仍拒绝静默覆盖 |
| 退役(design §6.1) | 删 `main/codepuppy-migrate.ts`(#1877 后 main 已无 `ext-migrate-*` 处理器)、preload 三个死通道与类型、扩展中心迁移流程/样式/6 条文案;删 `main/cloud-mcp-auth-sweep.ts` 及启动调用 |
| 登记 | `scripts/frontend-design-ratchet.tsv`(extension-hub intrinsic-control 32→31)、`scripts/old-name-exceptions.tsv`、`docs/contracts/extension-install-ledger.md`、`docs/architecture/modules.md`、`test-component/preload-stub.ts`(`nativeView` 缺席登记) |

### 顺序
1. 原生视图协调器与产物打开口(`4764a06de0`)。
2. 设置修复入口与类型收口(`88cca6ebe3`)。
3. 0.1.x 存量安装迁移死通道退役(`5a4383805a`);0.2.x 云 MCP 授权清扫退役(`9464cfaa6d`)。
4. 本计划与模块地图(`011c8ed67e`)。
5. `native-view-place` 改在协调器模块内以字面通道名登记(IPC 通道普查要求字面量),四个替身 `./windows` 的 cases 文件补 `updateZoom`(`dbe79ff2d1`)。

### 风险
- 协调器上线后,任何新的窗口内原生视图都必须登记为载体并经 `native-view-place` 认领,否则默认隐藏(失败方向是不显示,不会盖住别的页面)。
- `nativeView` 放置以 BrowserWindow 对象身份比对视图归属(Electron 的 `fromWebContents` 返回同一实例);若将来多窗口共享一个载体需改按 id 比对。

### 证明
| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-03(原生预览不盖住其他页面) | `src/main/native-view-coordinator.test.ts`(13 例:模式/强模态/空目标隐藏、缩放换算与重放、晚到旧视图不显示、MCP 尺寸只在可见目标生效、非法放置、目标缺失、窗口回收、独立 HTML 窗口不登记) | integration:受影响 PR 与夜间 | 去掉 `mode === "chat"`、`!modalOccluded` 或缩放乘法,对应用例转红 |
| AC-03(真组件) | `test-component/file-viewer.cases.ts` 经 `session-rail/files/file-viewer.test.ts` 宿主:强模态让位与恢复、模态已在场时打开即隐藏、切到扩展中心让位并返回不重开、关闭查看器释放位置 | integration | 放置源不并入模式/模态 ⇒ 最后一份放置的 `mode`/`modalOccluded` 断言不等 |
| AC-05/AC-06(产物打开口) | `src/main/rail-preview-host.test.ts` 「run artifact in the rail」3 例(verified 打开并供给自身字节、篡改带 mismatch 原因且不建视图、未知 id 原样带回 `artifact not found`)+「single writer」「coordinator's placement」两例 | integration | 去掉 verify 或 state 判定 ⇒ 篡改用例建出视图 |
| AC-04(恢复入口) | `codepuppy-ui/settings-authority-client.test.ts`(4 例) | integration | `repair` 退化为 `update` ⇒ 修复用例 reject |
| 退役 | `rg -n "ext-migrate-|migrateScan|sweepLegacyCloudMcpAuthEntry" packages/ui-mac` → 0 处;`old-name-scan.test.ts`、`ratchet-gate.test.ts`、i18n 三个测试、`subprocess-cases.test.ts` 的三个扩展中心宿主行通过 | 一次性 + integration | — |
| 一次性 | `bun run --cwd packages/ui-mac typecheck` → `No type errors`;`bun scripts/assert-frontend-design-system.ts` → 新五层零违规、存量 139 格 667 处;`bash scripts/docs-gates.sh` → exit 0;`bin/check-light` → exit 0;`ALPHA_ENV=dev bun run --cwd packages/ui-mac build` → exit 0,产物里 `native-view-place`、`rail-preview-open-artifact` 在 main 与 preload 各 1 处,`rail-preview-set-bounds/visible` 为 0 | 一次性 | — |

### 改动(2c,宿主接缝,只新增、未接线)
| 文件 | 改什么 |
| --- | --- |
| `src/shared/{desktop-menu-contract,updater-types,wsl-types,theme-contract,permission-fingerprint}.ts` | 冻结包里 main/preload/renderer 跨进程借用的菜单数据与原生英文文案、更新状态、WSL 类型、主题文件形状与窗口底色解析、审批快照指纹与目录写授权;零 import |
| `src/renderer/services/{platform,pty-client,markdown-stream,terminal-renderer}.ts` | 桌面宿主能力面;直连引擎 `/api/pty` 的 REST + WebSocket(游标续读、退避重连);marked + DOMPurify + morphdom 的分块补丁与 island 占位;Ghostty 仿真器视图(恒深底调色板、Fit 跟随、尺寸 100ms 合并回推、复制/粘贴/链接、终端开关键交还外层、合并写入) |
| `src/renderer/stores/{platform,theme,dialog,tabs,layout,commands,terminal-channel,markdown-view}.tsx` | 宿主/WSL 订阅、主题(`data-theme`/`data-color-scheme`)、命令式对话框栈(在场即强模态)、会话/草稿页签、按会话的已开文件页签、命令与快捷键、工作区 PTY 会话与常驻输出(`TerminalEngineHandle` / `useTerminalEngineChannel`:视图随页签与 `display: none` 搬动不断流,PTY 退出按标题顶替一次)、`StreamingMarkdown` |
| `package.json`、`bun.lock` | ui-mac 直接依赖 `morphdom@2.7.8`(ADR-058 决定 4 点名)与 `ghostty-web`(编排器裁决,沿用冻结 app 的同一 git 钉版 `83c0a07b`);都是锁文件里已有的同版本,不引新第三方 |

证明:`src/renderer/services/host-seams.test.ts`(19 例,fast)。一次性:旧解析器对 `codepuppy-ui/src/theme/themes/` 74 个主题明暗的 `background-base` 与新实现逐一相等;`DESKTOP_MENU`/`DESKTOP_NATIVE_ENGLISH`/语种清单与冻结包 JSON 相等(macOS、Windows 过滤后亦等);同一审批请求两版指纹相等;净化在真 Chrome(playwright-core `channel: "chrome"`)核过一次:`<script>`、`<iframe>`、事件与 `style` 属性去掉,外链加 `external-link` 与 `rel`。终端视图同样在真 Chrome 核过一次:写入一行输出后画布亮像素 414,搬到另一个容器并 `display: none` 再显示后仍是同一画布、382(对照:不写输出 32 / 0),尺寸只回推一次 `73x24`,销毁后元素脱离文档。

### 改动(2d 第一步,跨进程调用方)
| 文件 | 改什么 |
| --- | --- |
| `src/{shared/desktop-menu-policy,main/{menu,desktop-menu-actions,ipc},preload/types}.ts`、`test-component/desktop-menu-publication.cases.ts` | `DESKTOP_MENU`、`DESKTOP_NATIVE_ENGLISH`、菜单类型改读 `shared/desktop-menu-contract.ts` |
| `src/{main/updater-controller,preload/{index,types}}.ts`、`renderer/{index.tsx,sidebar/{updater-state-surface,codepuppy-sidebar}}`、`test-component/updater-surface.cases.ts` | `UpdaterState` 改读 `shared/updater-types.ts`;`ext-security-boundaries.test.ts` 的 preload 依赖白名单随之换成该路径 |
| `src/{preload/types.ts,renderer/wsl/connections.ts,renderer/surface-remount-test-runtime.tsx}` | WSL 类型改读 `shared/wsl-types.ts` |
| `src/main/windows.ts`、`renderer/theme-codepuppy.ts` | 首帧窗口底色由 `shared/theme-contract.ts` 的解析器对 oc-2 调色板求值(同值 `#f8f8f8` / `#121212`),不再读冻结 ui 的主题 JSON;品牌主题类型改读 shared |
| `src/shared/engine-types.ts`、`renderer/services/engine-approvals.ts`、`main/{server,directory-write-approval}.ts` | 审批请求投影 `toPermissionRequest` 收进 shared(main 回复前重读与 renderer 事件投影共用);engine-approvals 的指纹改用 `shared/permission-fingerprint.ts` 唯一算法;目录写审批改读 shared(`engine-v1:` 回落仍在,随审批卡切换同批删) |

证明:`directory-write-approval.test.ts`、`ext-security-boundaries.test.ts`、`host-seams.test.ts`、`engine-sync.test.ts`、`updater-state-surface.test.ts`、`desktop-menu-publication.test.ts`、`updater-feed-hosts.test.ts`、`updater-restore.test.ts`、`deep-link-queue.test.ts`、`engine-connection.test.ts` 全绿;`bun run --cwd packages/ui-mac typecheck` → `No type errors`。

### 偏离记录
- 2026-12-04 · Codex R1 审计(`ff28dc8e62`,FIX-THEN-MERGE)两处异步竞态已修:① `rail-preview-host.ts` 每个 sender 一个打开代数,`rail-preview-open` / `-open-artifact` 入口与 `rail-preview-close` 都加一;产物复核返回后代数已变就丢弃(`artifact-error`,reason `superseded by a newer preview`),不建视图、不替换后开的预览 —— 证明 `rail-preview-host.test.ts`「a slow artifact open that finishes after a newer preview opened…」(去掉代数比较即红)。② `stores/engine-sync.tsx` 每个目录一个引导代数,引导期间到达的事件按到达顺序暂存,快照落下后立刻重放再回到直接归约,被更新引导顶替的旧快照丢弃,引导抛错也会冲掉缓冲 —— 证明 `engine-sync.test.ts`「events that arrive while the bootstrap snapshot is in flight win over that snapshot」(去掉暂存即红);原「bootstrap racing live events」用例中途改为等事件到达并断言尚未进 store(旧行为是中途立即归约)。
- 2026-12-04 · **2d+2e 本车道只交付第一步(跨进程调用方,上表);消费方切换、卸 AppInterface 与删包未做**。实测剩余规模(第一步之后):生产代码 38 个文件仍从冻结包或 `src/engine-adapter/` 取东西(时间线 9、停靠区/工作区 6、审批 2、模型 5、侧栏 3、定制中心 2、`index.tsx` 等),另 4 个生产文件按相对路径读冻结 app 源码(`renderer/i18n/index.ts` 合并冻结 app 的 17 种语言词典,`en` 1,158 行);测试/用例/替身 121 个文件(约 7 万行)引用冻结包或适配器;`src/engine-adapter/` 70 个文件约 1 万行,其中 `permission-reply.test.ts`、`opencode2/v1-shapes.ts` 被权威登记册 `adr033-decision-receipt`、`l1r-review-turn-supply` 点名,删前要改指新 services 并带反向臂。`AppInterface` 另外供着几项 Code Puppy 在用的能力,卸壳时都要承接,不在 brief 清单里:路由(`/`、`/new-session` 的 draft 门、`/server/:serverKey/session/:id`、旧 `/:dir/session/:id` 重定向)、连接门(健康检查、启动屏、连不上时换服务器)、首页与新对话页的窗口顶栏(拖拽区、Windows 窗口按钮)、旧 layout 注册的菜单命令(`session.new`、`settings.open`、`sidebar.toggle`、`common.goBack/goForward` 等)、助手完成 / 出错 / 待审批的系统通知与提示音(spec 设置表点名「通知(助手/审批/错误)」)、`electron.vite.config.ts` 的 `@opencode-ai/app/vite`(Solid + Tailwind + 主题预载 + 渠道常量)与 `publicDir`。
- 2026-12-04 · 类型权威只能随数据源一起换:先把纯模块的类型 import 从 `engine-adapter/contract/v1` 改到 `shared/engine-types` 时,只要喂它数据的组件还读冻结 store,类型就在调用点断开,逐个回退会一路连锁(delivery-focus 规则 5),所以第一步不含这部分。实测到的形状缺口交 2d:① 输入框/模型选择器的模型引用是 `{id, providerID, variant?}`,与 `engine-types.ModelRef`(`{providerID, modelID}`,用户消息上的 v1 形状)同名不同形,要另立 `ModelSelection`;② 缺 `ModelInfo`(2.x `/api/model` 一项,读 `variants`/`status`/`limit.context`)、`QuestionInfo`、`ApprovalSource`、`McpElicitationSettled`、`AssistantMessage.summary`、`FilePart.source` 的 `resource` 一支;③ 审批卡与 `permission-watcher` 还带「本项目内允许」(`grantScope`/`grantExpiresAt`/`scope.kind === "project"`),`engine-types` 的审批形状只有会话范围,而 `engine-adapter` 从不发项目范围 —— 切审批卡时要先确认这条路是否仍是用户可达的能力。
- 2026-12-04 · 建议按依赖顺序接着拆:**2d-0** 在 `AppInterface` 之上挂 `EngineServerProvider`/`EngineSyncProvider` 与上条类型补齐;**2d-1** 审批面(`PermissionWatcher`/`PermissionDialog`/`session-permission-feed` 改读 `stores/engine-permissions`,同批删 `engine-v1:` 回落);**2d-2** 模型与输入框(`model-contract`/`model-picker-core`/`codepuppy-composer*`/`composer-autocomplete`);**2d-3** 会话工作区(时间线、停靠区、审阅、文件、产物、`timeline-markdown` 换 `stores/markdown-view`);**2d-4** 侧栏/项目/定制中心/自动化/后台问题/新对话;**2d-5** 卸 `AppInterface`、挂 `shell/root-shell.tsx`(路由、连接门、顶栏、菜单命令、通知、对话框宿主、主题、i18n 词典自有化、Vite 插件自有化,AC-03 保活);**2e** 删五包、两份 `.tgz`、`engine-adapter/`、`frontend/`、`tabs-preclean`,改门禁/CI/登记册/文档。`terminal-engine-adapter*.ts` 是 Code Puppy 自有文件,但命中 brief 验收里的 `engine-adapter` 正则,2e 的零引用检查要按 `/engine-adapter` 路径段判,或给它们改名。
- 2026-12-04 · **渲染端底座切换、卸 AppInterface 与删五个冻结包未在本车道完成**(brief 交付 1、3)。实测规模:`packages/codepuppy-app` 172,266 行、`codepuppy-ui` 33,966、`codepuppy-session-ui` 21,434、`codepuppy-sdk-v1` 30,449;`src/engine-adapter/` 约 1 万行代码 + 70 个测试/夹具文件;renderer 生产代码 41 个文件直接导入(`engine-adapter` 28 处、`@opencode-ai/app` 15、`@opencode-ai/ui` 7、`@opencode-ai/session-ui` 1),另有 8 个 `*-test-runtime.*`;会话时间线、输入框停靠区、审阅、文件栏、侧栏项目全部读冻结 app 的 v1 形状同步 store(`useServerSync`/`useServerSDK`,经 `engine-adapter` 从 2.x 翻译)。换成原生 `@opencode/client` 等于渲染端数据通路换代,按 ADR-037 决策 5 不能半代次落地。建议拆为:**2b** services/stores 引擎同步(server/workspace/session store:会话列表、消息/分片流、inbox、权限 feed、子代理、MCP 登录与 elicitation),先不接线,用真引擎契约用例证明;**2c** 宿主接缝(平台/WSL、主题、对话框宿主、tabs/layout、命令与快捷键、终端 PTY 宿主、流式 Markdown worker);**2d** 消费方改写与一次性切换(时间线、停靠区、审阅、文件、侧栏、新会话;卸 AppInterface、挂 `shell/` 根、AC-03 会话/草稿/滚动/PTY 保活),按 ADR-037 带能力清点与反向变红;**2e** 删包与登记(五包、两份 `.tgz`、`frontend/` pin 与补丁、`assert-frontend-patch-roundtrip.sh`、`[2/14]`、CI、north-star、`.gate-tests`、`tabs-preclean`)。
- 2026-12-04 · 跨进程类型(`desktop-menu`、`i18n/desktop-native`、`updater`、`wsl/types`、`theme/resolve` 及 `oc-2.json`)与目录写审批的 `engine-v1:` 指纹回落未在本车道搬入 `shared/`:冻结包仍在场时搬入会出现两份 `DESKTOP_MENU`/主题解析权威,且 `engine-v1:` 指纹形状由冻结 app 的审批卡决定,须与 2d 的审批卡切换同一提交改。归 2e。
- 2026-12-04 · design §6.1 中保留未删的项与证据:`tabs-preclean`(防冻结 app tabs 恢复白屏;`process-fence-workspaces.ts:47` 读其键常量)随 2d/2e 退役;命名迁移族(`naming-migration*`、`keychain-name-migration`、`project-hidden-dir-migration`)的共用件被 ADR-053 模块导入(`user-data-migration.ts:6` 读 `naming-migration-map`、`engine-data-migration.ts:6` 读 `naming-migration-db`),启动编排与 1a/1b 交织在 `main/index.ts` 同一段,需先把共用件拆出再删编排,建议单列 **2f**;`first-party-seed` 有 7 个稳态调用方(`packages-store/{catalog,packages}.ts`、`ext-install-planner.ts`、`ext-package-uninstall.ts`、`first-party-reconcile.ts`、`host-code-supervisor.ts`、`remote-catalog.ts`),不是一次性迁移,不在可删之列。
- 2026-12-04 · **2f 已交付**(U-06):删 `naming-migration*`(含 db/fs/journal/map/extensions/model-selection)、`keychain-name-migration`、`project-hidden-dir-migration` 及其测试与 `naming-before-v1-conversion` / `naming-resume.engine` 两份引擎用例,拆掉 `index.ts` 的命名 / 钥匙串改名 / 自检收尾编排、`codepuppy-workdir` 的旧隐藏目录收编与 `ext-ipc` 的新旧目录并存提示、`shared/project-directory-identity` 的旧目录拒认分支、auth/BYOK 的改名自检函数、`db-safety` 只为命名迁移存在的同步备份驱动、导出器的持久化取值清单。ADR-053 仍用的 `LEGACY_USER_DATA`、快照改写 SQL 与 `sqliteRunner` 收进 `main/legacy-data-names.ts`(138 行);原 `naming-migration-db.test.ts` 对这份 SQL 的覆盖改由 `legacy-data-names.test.ts` 2 例承接(去掉 session.agent 那条改写 ⇒ 第 1 例红)。权威登记册 `l1r-naming-resume` 按 U-06 记 `retired`;`old-name-exceptions.tsv`、`module-size-ratchet.tsv`(main 整层 65,177 → 61,481)、`docs-gates.sh`(锚点测试去掉 wiring,下界 35 → 28)、`.gate-tests`、`engine-cases.test.ts` / `subprocess-cases.test.ts` 的计数同步。`first-party-seed` 7 个稳态调用方不在可删之列,已写回 design §6.1。原生 `keychain_rename.c` 与其两份原生测试、`process-fence-apply.ts` 对该导出的校验不在本车道文件范围内,未动。
- 2026-12-04 · 2f · `test-component/codepuppy-engine.ts` 的 `afterAll` 在普通 `bun` 子进程里改为 `beforeExit` 收尾。修好后 `project-writable.engine.scenario.test.ts` 的子进程跑完 15 例:8 过 7 败,7 例都是 `grant: "failed" / reason: "grant-failed"`;在基线 `91cc61879d` 上只加同一处修复复跑,失败集合逐条相同 —— 原先被 `afterAll` 崩溃遮住的既有问题,不由本车道引入,归编排器另行处置。
- 2026-12-04 · `rail-preview-open` 的 `bounds` 只作合法性校验,打开即隐藏、由协调器显示;`mcp-view-act` 去掉 `bounds` 动作。二者是 design §4.3「唯一显隐/坐标写入口」的直接结果 · `4764a06de0`。
- 2026-12-04 · 协调器内部 generation 为每次放置递增的计数;防晚到旧视图靠「只显示当前放置点名的 id」,而不是比对 generation · `4764a06de0`。
- 2026-12-04 · `main/index.ts`(1790 行)、`preload/types.ts`(1440 行)本就超过 800 行,本切片只增改少量行,模块体积门报警告而非红 · `4764a06de0`。
- 2026-12-04 · 2c:`resolveThemeVariant` 只解出 `background-base`(返回类型只含此键)。旧实现展开数百个旧界面变量,ADR-057 后令牌唯一来源是 `tokens.css`,跨进程只剩窗口底色要用。
- 2026-12-04 · 2c:`layout` 只承接按会话的已开文件页签;侧栏收起与右栏宽度已有权威(`sidebar/sidebar-state.ts`、`codepuppy-ui/session-workspace/rail-width.ts`),不另存一份。
- 2026-12-04 · 2c:代码着色用设计系统 `tokenize`,不引 Shiki;`markdown-stream` 直取纯模块 `design-system/rich/code-tokens`(总入口会带入 Kobalte,进程内测试的服务端 Solid 无法加载)。
- 2026-12-04 · 2c:终端仿真器按编排器裁决用 `ghostty-web`(brief 原写 `@xterm/xterm`,不在仓内)。不移植冻结 app 的 642 行 SerializeAddon:每个 PTY 的视图在工作区 store 里常驻,卸载只把元素搬走,效果同「缓冲回写 + 从游标续读」且不重放;工作区释放或窗口重载后从游标 0 重连,由引擎保留的缓冲重放。调色板恒深底,不随应用明暗切换(已批稿 SW §term)。
- 2026-12-04 · 2c:在 2d 切走消费方之前,菜单/主题/指纹在冻结包与 `shared/` 各有一份(内容逐字相等,见证明);2d 必须同批切换,2e 删包。

## Slice 3 · 三条并行界面车道(#1911)

- 依据:spec v1 AC-01～AC-14;design §4.4～§4.6;V2 样张 [frames.html](../../design/2026-12-04-ux-v2-samples/frames.html)。
- 核对:三条车道各自补齐小节后交编排器核对。

| 车道 | 范围 | 主要 AC |
| --- | --- | --- |
| 3A 外壳 + 设置 + ⌘K | AppShell 挂 `.ui-root` 并删旧值层与依赖它的断言;四模块联动左栏;设置自动保存;统一搜索与命令 | AC-01、AC-02、AC-04、AC-13 |
| 3B 单一预览 + 时间线富块 | 文件「全部 / 本次产出」与唯一动态预览页签;富块注册表(morphdom 岛、高度缓存);行为提示与清单逐字一致 | AC-05～AC-09 |
| 3C 活动 + 账户用量 + 模型/BYOK + 记忆与组件 | design §4.6 五个领域服务;顶栏活动胶囊;近七日趋势;记忆管理;组件就绪状态 | AC-10～AC-12、AC-14 |

3C 开工前先核实 design §10「已知未闭合」②③(MCP 后台任务快照端口、CLI 与语音模型安装器入口)。

### 3A 改动(本车道已提交,未接线到入口)
- `shell/`:`RootShell`(Platform/Theme/Command/Dialog/Tabs/Layout/EngineServer 栈、引擎健康门与恢复、菜单命令桥、回合完成/出错/待批准系统通知、按服务器与目录键控的终端通道)与 `ShellRoutes`(规范路由、`/:dir` → 新对话入口、旧 `/:dir/session/:id` 单服务器时转规范地址否则回首页);`AppShell`(48px 窄栏 + 头像菜单、四模式 248px 左栏均带可见「搜索… ⌘K」、对话保活 `display:none`、顶栏「问题 N」与会话 ⋯ / 活动胶囊插槽、更新就绪胶囊)。`renderer/index.tsx` 未改,由整合方切换。
- `features/command-palette`:分组搜索(设置/对话/项目文件/扩展/快捷操作)、异步文件查询防抖可取消、上下回绕、回车先关后执行、Esc 归还焦点。
- `features/settings`:720px 分组卡片 + 左栏;`settings-store` 经 `settingsAuthorityCoordinator` 自动保存,行尾保存中/已保存/失败+重试且保留输入,`authority-invalid` 横幅与显式恢复;常规/外观/通知/快捷键/运行权限/工具权限/联网批准/记忆存储/诊断与恢复;账户/模型/记忆/运行环境四个插槽留给 3C(`registerSettingsSlot`)。
- `features/{extensions,automations}`:上下文左栏(分类与已装项、筛选与任务)+ 原面板经 `mount` 挂进主区,能力不减。
- 冻结 provider 退出两个面板(编排器裁决,第二次提交):`AutomationPanel` 不再借冻结 `useServer()`/路由;「打开运行会话」由外壳登记(`registerAutomationRunOpener`):新外壳在 `ShellRoutes` 出口把后台自动化引擎加进自有 `stores/engine-server`(新增 `add`)再导航,旧外壳在旧侧栏用原逻辑登记,行为逐条相同。`ExtensionHub` 本身没有冻结 provider 依赖(经查只剩 3D 的 `use-extensions.ts` 走 v1 客户端,未动)。自动化测试运行时去掉冻结 Platform/Server provider,编译改用 `vite-plugin-solid`。
- 提示音:`renderer/assets/audio/` 自有 45 段 `.aac`(冻结 app 实际播放的就是 `.aac`,不是 `.mp3`;全拷,用户设置里选过的任一段都还认得),`services/notification-sound.ts` 惰性加载;外壳按 `CodePuppySettings.sounds` 三个开关响,与系统通知各自独立;子会话的完成与出错不提醒(与原通知同口径)。
- 令牌:`design-system/tokens.css` 删旧 `:root` 值层,V2 三块同时作用于 `:root` 与 `.ui-root`;旧界面仍引用而 V2 没有的令牌并在各块末尾,10 个零引用旧令牌删除;对比度/权限色断言改读选择器列表。

### 3A 证明
- `bun scripts/assert-frontend-design-system.ts`:新五层零违规、存量 667 处与登记簿逐格相等;`bun run --cwd packages/ui-mac typecheck` 0 错;模块体积三条超阈告警均为既有大文件(+4～19 行)。
- `test-component/app-shell.cases.ts`(9 条,宿主表一行):外壳切模式且对话保活、设置页自动保存三态与失败保留选择后重试、本地设置损坏重基与显式恢复、⌘K 分组/高亮/异步文件/回绕/回车/Esc。反向验证实测:失败分支丢掉在途改动 ⇒ 重试条转红;`keepAlive` 去掉 chat ⇒ 外壳条转红。
- `app-shell.cases.ts` 增至 10 条:自动化与定制中心挂进新外壳主区(不在 AppInterface 里);在面板里放回冻结 `useServer()` 实测转红。`automation-cloud-refusal.test.ts` 39 条(去掉冻结 provider 后,运行会话改由宿主登记的打开方式接收,断言收到的服务器与会话)。
- 纯逻辑:`search.test.ts`、`keybinds.test.ts`、`shell/routes.test.ts`(含通知开关、提示音开关、子会话不提醒、45 段音频随 ui-mac 自带)共 16 条;相关既有 26 个测试文件 348 条全绿(含对比度、权限色、设置面、扩展 IPC 咽喉、auth 单点接线、P-15 导航登记)。

### 偏离记录
- 3A:用户气泡色随旧值层退役,由 #1550 蓝色取样值改为已批 V2 样张中性灰(U-05);对比度断言期望值改取样张,深色提及色回归对照比值 3.23 → 4.08(仍判红)。
- 3A:面板迁出冻结 provider 与提示音按编排器裁决补齐(见改动);音频用 `.aac` 而非裁决写的 `.mp3`,因为冻结 app 实际播放的是 `.aac`。旧侧栏(`codepuppy-sidebar.tsx`,既有超阈大文件)多 9 行用于登记旧外壳的打开方式,随旧外壳一起删。
- 3A:打包后提示音的真机播放未验(Vite 把 `.aac` 当静态资源打包,未跑 electron-vite 构建与真机)。
- 3A:工具权限「全局 | 当前项目」的全局档无后端(策略按目录分区),未虚构,作为待定意图返回;「按次计费」徽标加在既有工具权限组头。
- 3A:`route-manifest.ts` / `frontend-surface-manifest.ts` 本片无需新增条目,未改。

### 改动(3B,本车道已提交,未接线)

- `features/timeline/`:`RichMarkdown`(流式 morphdom + 读位保持 + `[mm:ss]` 跳转)、`createRichBlockRegistry`(岛身份 = 内容 hash × 布局键,同身份不重挂,卸载时释放)、`richBlockHeights` 高度缓存、mermaid / chart / datatable(排序、CSV、展开到预览)/ callout / `$`·`$$` 公式,坏内容保留原文并给出局部提示。
- `features/preview/`:`PreviewHistory`(四种来源描述符,`< >` 前后翻、打开新来源截掉前进段)、`createPreviewStore`、`SessionRightRail`(审查 | 文件 | 终端 + 唯一动态预览页签)、`FilesPanel`(全部 / 本次产出、本次对话 / 项目全部、项目用量)、`PreviewPane`(工作区文件、本机/云产物、MCP 应用、富块快照)、`createArtifactDelivery`(云产物下载 → 复核 → 失败可重试、可取消)、`NativeSlot`(经 `claimNativeView` 交给 main 协调器)、媒体跳转桥。
- `features/session-dock/`:`createInboxQueue`(list ∪ 实时事件,插入 = steer、移除 = 取消、编辑 = 取消后交回原文)、`SessionDock`(非阻断审批停靠卡与阻断同意框分开、子代理进度、`SchemaForm` 连接器提问含多选)。
- `main/codepuppy-behavior.ts`:行为提示末尾加富块窄摘要 `RICH_BLOCK_PROMPT_SUMMARY`(≤300 B),`config-injection-throat.test.ts` 与 `renderRichBlockPromptSummary()` 逐字比对;`context-injection-inventory.snapshot.txt` 重生。

### 证明(3B)

| AC | 判据 |
| --- | --- |
| AC-05～AC-07 | `preview-history.test.ts`、`artifact-delivery.test.ts`、`media.test.ts`;`session-preview-surfaces.cases.ts` 的右栏 / 文件面板 / 交付卡用例 |
| AC-08 | `math.test.ts`、`mermaid.test.ts`;cases 的富块挂载、坏格式(含真排版器报语法错、无孤儿节点)、合法流程图进图示外框、晚到结果丢弃、流式不重挂、排序导出展开、高度占位、`[mm:ss]`;真 Chrome(playwright-core `channel: "chrome"`)对 `renderMermaid` 实测:三节点流程图排成净化后的 SVG(深色主题、无 foreignObject/script)、语法错返回「流程图语法有误:第 3 行附近」、body 无残留,恶意 SVG 的 script / onload / onclick / foreignObject 被去掉;Vite 构建中 mermaid 为独立懒加载 chunk(入口 33 KB) |
| AC-09 | `config-injection-throat.test.ts`「#1911 富块模型感知」;`context-injection.test.ts` |
| AC-14(时间线 / 输入框回路) | `inbox-queue.test.ts`、`elicitation.test.ts`;cases 的停靠区审批 vs 同意、多选与排队 |

cases 文件头记录了逐条反向验证(去掉身份比较、坏格式收起原文、不截前进段、关闭预览顺序颠倒、流程图结果不核对岛是否还活着,各自对应用例转红)。`ALPHA_ENV=dev` 构建通过;三块界面尚未接线,所以生产包里暂时没有 mermaid chunk,懒加载拆包由同一模块的独立 Vite 构建确认。

### 偏离记录

- 3B:`katex` 由 ui-mac 直接依赖(锁文件已有同版本,经 codepuppy-ui 引入),不是新依赖。
- 3B:离线流程图新增依赖 `mermaid@11.17.2`(精确钉版;编排器 Wave 3B 裁决按 ADR-058 决定 4 授权,版本取 11.x 最新稳定)。`bun.lock` 仍只有一份 `solid-js`。`features/timeline/mermaid.ts` 第一次遇到流程图才 `import("mermaid")`,strict 安全级、关 HTML 标签,结果 SVG 再经 DOMPurify(SVG 档,禁 script / foreignObject / 事件属性)才进页面;语法错先在 parse 拦下,渲染失败也清掉排版器留在 body 的临时节点。深浅色进布局键,切换时重排。
- 3B:`services/markdown-stream.ts` 不在本车道文件清单,因同一调用链缺陷修改一行:岛 hash 不计围栏尾部空行(否则流式续写每段都拆掉重挂上一个岛);`host-seams.test.ts` 仍绿。
- 3B:工作区文件的文本/代码/表格类预览复用旧 `FileViewerView`,产物渲染复用旧 `RENDERER_COMPONENTS` 与 run 归属判定;迁移到新层留给后续切片。
- 3B:Office 版式失败时提示改用快速查看或其他应用;LibreOffice 组件引导归 3C 组件就绪状态,本车道未做。
- 3B:三块界面尚未接进生产会话页(接线归集成)。

### 3C 活动 + 账户用量 + 模型/BYOK + 记忆与组件

- 契约:§4.6 类型集中在 `shared/domain-services.ts`;main 各一个 `*-ipc.ts`(activity / memory / session-inspector / runtimes,账户在 `account-ipc.ts` 加 `account-daily-usage`),preload 同名命名空间,renderer `services/*` 只转发,界面在 `features/{activity,account,models,memory,runtimes}`,各自经 `index.ts` 导出。
- 顺序:main 服务与测试 → preload → renderer 服务与五个界面 → 真组件用例(`test-component/domain-surfaces.cases.ts`,宿主 `renderer/subprocess-cases.test.ts` 精确 10 条)。
- §10 ② 核实:MCP 后台任务没有快照端口,活动汇聚器从 `mcp.task.changed` 事件累积,`mcp.location.closed` / `mcp.engine.stopped` 时清掉;取消走 `tasks.cancel`。云任务与产物下载在 `cloud-ipc.ts` 原调用链上报。
- §10 ③ 核实:语音模型与 LibreOffice 复用 `pinnedFileAuthority` 下载;LibreOffice 只在核验后写的 `document-runtime.json` 对得上钉版且 soffice 在位时算就绪,只下载未解压算未就绪。CLI 原先在 main 没有处理器,按编排器裁决补上:`main/cli-installer.ts` 写 `~/.local/bin/codepuppy`(打开 app;`codepuppy <目录>` 走既有 `opencode://open-project` 深链),`ipc.ts` 注册 `install-cli`,运行环境页与菜单共用同一安装器;只装 macOS 安装版,不覆盖别人的同名文件。
- 记忆进对话(ADR-045,编排器裁决):OpenCode 2 的插件没有 `config` 钩子,注入配置里的 `instructions` 又是整个引擎共用的,所以 ext 改在每次请求的 `session.context` 钩子按本 Location 的 projectKey 现读 main 渲染的文件,追加登记过的外框 `user.memory-context`(背景、不是指令那句在外框里,文件只装用户的字)。projectKey / 目录 / 上限在零依赖的 `shared/memory-context.ts`,文件名在 `shared/memory-context-file.ts`;一键关 `CODEPUPPY_MEMORY_INJECT_DISABLE` / `ALPHA_MEMORY_INJECT_DISABLE` 由 main 读、经启动文档可选字段 `memory.injectDisabled` 交给 ext(`CODEPUPPY_*` 不进 sidecar 环境)。
- 证明:AC-10 `activity-ipc.test.ts`(快照 + 增量、取消转交来源、云任务七态投影、MCP 任务)+ 用例「空闲不占位 / 先快照后增量 / 取消与回到对话」;AC-11 `codepuppy-account.test.ts` 近七日聚合 + 用例「账户与用量」「模型矩阵与密钥测连通」;AC-12 `memory-ipc.test.ts`(写入即同步渲染、候选确认后才带入、未归属不带入)+ ext `context-injection.test.ts` ③l(真宿主 + 真 CodePuppyExt + main 的真记忆存储:保存后下一次请求多一段登记过的记忆段、删除后不再带入、一键关不带)+ `session-inspector-ipc.test.ts` + 用例「记忆与可回收缓存」「上下文圆环」;AC-14 会话统计 / 导出 `session-inspector-ipc.test.ts`、运行环境 `runtimes-ipc.test.ts`(含 CLI 安装 / 修复 / 不覆盖、启动脚本把任意目录逐字节编成深链)+ 用例。反向:去掉空闲门、去掉早到增量缓冲、去掉安装调用、拿掉记忆钩子、去掉 soffice 在位判据、去掉启动脚本的逐字节编码,对应用例各自转红。

### 偏离记录
- 2026-12-04 · 3C:ADR-045 的接缝在 2.x 上改走 `session.context` 钩子(见上);删除后**下一次请求**即不再带入,已发出的请求不改写。ADR-045 正文仍写 v1 的 `cfg.instructions`,订正归 ADR 维护方。
- 2026-12-04 · 3C:CLI 入口只是打开 app 的启动脚本 —— 本版本没有独立的命令行二进制(引擎嵌在 app 里,RunAsNode fuse 关);Windows / 开发版显示不支持;`~/.local/bin` 是否在 PATH 按主进程的 PATH 判断。
- 2026-12-04 · 3C:上下文构成不含 MCP 来源 —— 引擎不给 MCP 说明的字节数,不估算。
- 2026-12-04 · 3C:近七日花费按账本第一页 200 条、UTC 日切分聚合;超过 200 条的会少算。
- 2026-12-04 · 3C:主进程层非测试源码 +982 行,超 `scripts/module-size-ratchet.tsv` 的 tree 基线(警告不拦);该表不在本车道文件内,抬基线留给整合者按实测一次处理。
- 2026-12-04 · 3C:界面接进外壳所需的 props(`onOpenOrigin`、`onOpenSettings`、`projectDirectory`、`SessionRef`)由 3A 整合时传入,本车道不改 `shell/**`。
- 2026-12-04 · 3D · `electron.vite.config.ts` 不再引 `@opencode-ai/app/vite` 与冻结 app 的 `publicDir`:插件自有在 `scripts/renderer-vite.ts`(Solid、Tailwind、渠道常量、ES worker),图标/主题预载/字体在 `src/renderer/public/`。**仍保留一项过渡**:`@` 别名指向冻结 app 源码 —— 只要 `index.tsx` 还挂 `AppInterface`,冻结 app 内部的 `@/…` 导入就要靠它解析;卸壳删包的同一提交删掉它。
- 2026-12-04 · 3D · i18n 词典自有化:ui-mac 自有代码实际只读冻结 app 词典 1120 个键里的 97 个 —— 90 个 `desktop.*` 原生文案(跨进程契约,原生菜单要用)按语种放 `shared/desktop-native-translations.ts`(英文原文仍是 `desktop-menu-contract.ts`),另 7 个界面键并入 16 份自有词典。其余 1000 余键只服务冻结 app 自己的界面,随冻结包删除,不搬。
- 2026-12-04 · 3D · **有状态消费方的数据源切换未在本车道完成**:`PermissionWatcher`/`PermissionDialog`(含 `engine-v1:` 指纹回落与只在 v1 卡上可达的「本次会话/在此项目」三种按钮判定)、`terminal-engine-adapter.tsx`、`review-panel.tsx`、`use-projects.ts`、`use-extensions.ts`、`package-account-auth.ts`、`background-problem-watcher.tsx`、`codepuppy-composer.tsx`/`composer-autocomplete.tsx` 的客户端、`pending-image-sends.ts`、`UpstreamDialogHost.tsx`。它们要读的 `useServer`/`useServerSync`/`useTerminalEngineHandle`/MCP 登录登记处,都要由 3A 外壳在同一棵 provider 树里各建一份;在 `AppInterface` 仍挂载时单独切任何一个,都会出现两份同步、两份登录登记处或无 provider 可读(ADR-037 决策 5)。指纹回落须与审批卡改读 `stores/engine-permissions` 同一提交删,且按钮判定改按请求事实(`metadata.policy`)而不是指纹前缀;`v2` 那一支与 `grantScope: project` 是否仍可达,按 2d 记录③在该提交先确认(`engine-adapter` 从不发项目范围)。归集成提交(挂 AppShell 的同一提交)。
- 2026-12-04 · 3D · 纯模块只切了类型来源与数据源无关的部分(模型选择器/默认模型/输入框状态/模型契约/停靠区模型列表/MCP 登录卡改读 `shared/engine-types`);仍由冻结 store 喂数据的(`pending-image-sends`、时间线 `Message`/`Part`)保持 v1 类型,实测一切就在调用点断开(`session-timeline.tsx:152`)。
- 2026-12-04 · 3D · 权威登记册 `adr033-decision-receipt`、`l1r-review-turn-supply` 改指 `renderer/services/engine-{approvals,events}.ts`,证明用例在 `services/engine-sync.test.ts`(原生客户端走生产连线、引擎换成内存实现),各带一次变异转红记录;未新增真引擎 `*.engine.cases.ts`。

### 集成(3A + 3B + 3C + 3D 合入之后)

- 已接线(`b0a9355880`):`AppShell` 是组合点,挂上 3C 的四节设置页(账户与用量、模型与服务商、记忆与存储、运行环境;卸载时撤)与顶栏 `ActivityPill`(「回到对话」:来源会话在侧栏清单里就打开,否则在来源目录开新对话)。四个 3C 页面去掉自带的 `PageScaffold`,页头由设置页给,一节一个标题;「记忆与存储」里 3A 的扩展存储组只在 3C 页没挂时兜底,可回收缓存只出现一次。证明:`test-component/app-shell.cases.ts`「设置页的账户、模型、记忆、运行环境四节挂的是 3C 的页面」(宿主行 10 → 11 条);去掉一条 `registerSettingsSlot` 实测转红。
- 2026-12-04 · **`RootShell` 切换、卸 `AppInterface`、删五个冻结包 / `.tgz` / `engine-adapter/` / `frontend/` / `tabs-preclean` 未做**。brief 按「约 10 个有状态消费方」估算;实测(本分支 `e93301fa3d`):① 生产代码 34 个文件、15,822 行仍从冻结包或 `src/engine-adapter/` 取数据或类型 —— 时间线(`timeline-model` 1,614、`tool-card-model` 1,912、`tool-cards` 1,161、`process-fold` 766 等)、输入框停靠区与工作区、审阅、文件栏、终端、侧栏(`codepuppy-sidebar` 1,596、`use-projects` 809)、定制中心(`use-extensions` 1,191)、审批卡(766)、`composer-autocomplete`(852)、`index.tsx`(637,经 `AppInterface` 的 home / newSession / session 三个 surface、引导、恢复、深链);它们调的是冻结 v1 SDK(`client.session.promptAsync`、`client.file.list`、`client.find.files`…)与冻结 `useServerSync().session.data`,新 `services/engine-client` 与 `stores/engine-sync` 的入口与形状不同,逐个改调用点;② 96 个测试 / 用例 / 替身文件引冻结包或适配器(含单一审批面、会话第二次发送、时间线、`use-projects` 的真组件闸门),删包前要改到新 store 或随旧件删除;③ `src/engine-adapter/` 约 6 万行(含测试)。按 ADR-037 决策 5 这些只能在同一次切换里一起换代,不能先挂 `RootShell` 再逐个迁。建议拆分(依赖顺序,各自带真组件闸门):**I-1** 会话工作区数据层(时间线、停靠区、审阅、文件、终端改读 `stores/engine-sync` / `services/engine-client`;`timeline-markdown` 换 `features/timeline` 的 `RichMarkdown`,右栏换 `features/preview` 的 `SessionRightRail`,停靠区换 `features/session-dock`);**I-2** 侧栏项目、定制中心、后台问题、新对话、审批卡(同提交删 `engine-v1:` 指纹回落);**I-3** `index.tsx` 改挂 `RootShell` + `ShellRoutes` + `AppShell`(⌘K 文件结果打开到唯一预览页签),删 `@` 别名;**I-4** 删五包、`.tgz`、`engine-adapter/`、`frontend/`、`tabs-preclean`,同步 `codepuppy-check.sh` / `codepuppy-ci.yml`、north-star、`.gate-*`、各登记簿与文档。
- 2026-12-04 · 运行环境页 WSL 的「打开设置」本次没接:新外壳里没有 WSL 设置面(旧入口在 `renderer/wsl/`),按钮在缺 `onOpenSettings` 时不显示;随 I-3 接到 WSL 连接管理。
- 2026-12-04 · **I-4 已做(删包与登记)**:五个冻结包与 `.tgz`、`src/engine-adapter/`、`frontend/`(pin + 补丁)、`brand-i18n`/`patch-upstream`/锚点审计、`assert-frontend-patch-roundtrip.sh`、`tabs-preclean`(键常量并入 `process-fence-profile.ts`)删除;`bun install` 后单一 solid-js;`packages/ui-mac` 下(含测试)零处导入冻结包或适配器。本地门 `[2/14]` 与 CI 同名步、`bun-test-app` 两侧同删;north-star 自有包清单暂留五个已删包名(删除本身相对 `origin/alpha` 是 D,落主线后拿掉);`.gate-tests`/`.gate-light`/旧名、导航、设计与墙钟登记表去掉已删文件;权威登记册两项改指 `services/engine-sync.test.ts` / `engine-mcp-signin.ts`;界面清单的路由、侧栏、设置、搜索指向 `shell/` 与 `features/`。
- 2026-12-04 · **I-4 之后仍红、归后续**(均因 Pass 1 的消费方改写而非删包):① P-15 `project-writable-navigation.test.ts` —— 新外壳的侧栏开项目 / 开会话与 ⌘K 打开会话不再先 `await recordWorkspaceOpen`(原 R1/R2/R4 在已删的旧侧栏与会话搜索里),这是围栏工作区登记的安全缺口,要在 `shell/chat-sidebar.tsx` 与命令面板接回再重登导航表;② `sessionNotFound`(`stores/engine-sync.tsx`)没有任何界面渲染,旧「找不到对话」页随冻结 app 删除;③「未恢复问题」入口 `sidebar/problems-entry.tsx` 保留但新外壳未挂载;④ 真组件用例里按旧形状写的:审批卡 12 条(卡片已不再画范围/期限事实)、终端适配器胶水与保活 8 条、文件栏 2 条、后台问题入口 5 条、时间线 binding 段(其替身改到 `stores/engine-sync` 前不生效)、`subprocess-cases` 中 `useCommand` 缺 provider 的 9 行、`model-contract.test.ts` 挂起;⑤ 打包版原生资源 `test-live/packaged-natives` 已改到原生客户端与 `pty-client`,未在打好的包上实跑。

- 2026-12-04 · **Wave 3 Pass 3B(`a4efcdf44f`…本提交,PARTIAL)**。
  - 已做:WSL「打开设置」接上 `features/runtimes/WslSettingsDialog.tsx`(118 行,设计系统零违规;读 `wslServers`:运行时、待重启、各发行版连接 / 启动 / 终端 / 移除、刷新),取代上一条「本次没接」;外壳重新写 `opencode.global.dat` 的 `tabs.recent`,main 的模型目录探针认新外壳的会话页签目录;深链回到自有消费端 `renderer/deep-link-bridge.ts`(校验、按序分发、只在本机服务器上消费;Pass 1 的 `drainDeepLinks` 只跳最后一条且不校验);`cli-installer` 启动脚本的深链前缀改由清单派生;`route-upstream-shape.test.ts` 随上游 Route 树删除而退役(外壳只经清单解析路径,`shell/routes.test.ts`);账户页改用单一登录态订阅;P-15 导航表重登深链三处。
  - AC-14 审批卡:停靠审批只有 `PermissionDialog` 一张(编排器 Wave 3 派发书裁决);`features/session-dock` 的 `approvals` 槽生产不传,仅设计系统样张用例覆盖,未删。
  - 测试夹具:`test-component/fake-engine.fixture.ts`(真原生客户端 + 真页签 / 布局 / 引擎服务器 / 同步 store,引擎在 `fetch` 后面)。

| 证明 | 结果 |
| --- | --- |
| `bun run --cwd packages/ui-mac typecheck`、`--cwd packages/ext typecheck` | 0 错误(2,219 / 1,461 文件) |
| `bun scripts/assert-frontend-design-system.ts` | exit 0(新五层零违规,存量 111 格 552 处与登记簿相等) |
| `bash scripts/assert-module-size.sh` | exit 2(告警,不拦) |
| `north-star-guard.sh` / `docs-gates.sh` / `bin/check-light` | 0 / 0 / 0 |
| `ALPHA_ENV=dev bun run --cwd packages/ui-mac build` | exit 0 |
| P-15、本地门对齐、旧名扫描、审批挂载棘轮 | 全绿 |
| `app-shell.cases.ts` 14、`domain-surfaces.cases.ts` 12、`home-right-panel.cases.ts` 3 | 全绿 |
| `model-contract.test.ts` 21(不再挂起)、`PermissionDialog.test.ts` 77、`files-core` 15、后台问题 9、深链 / 路由棘轮 73 | 全绿 |

  - 本条记下的「仍红」已由 Pass 3D(`624cf92285`…`6c35bda981`)转绿,见下方 Pass 3D 一条;设置「自动批准」由 Pass 3C 接回。

- 2026-12-05 · **Wave 3 Pass 3C(`5b08bf3bb6`…本提交,PARTIAL)**。
  - 已做:设置「自动批准权限」接回消费方(#668):窗口唯一审批面 `PermissionWatcher` 读 `settings.permissions.autoApprove`,开时普通会话审批经同一本收据账本直接回「允许一次」、不弹卡;工作区外目录(`external_directory` / `metadata.directoryAccess`,写须经 main 围栏授权)、定制中心安装(`metadata.policy.install` / `codepuppy_hub_*`)与自动回复失败的那条照旧弹卡。判定在 `codepuppy-ui/permission-auto-approve.ts`;设置行说明改成它现在做的事(样张原文「命中自动接受规则」已无对应机制)。审批提交入口清单未增项(仍是 `services/engine-approvals.ts`)。
  - 共享 preload 桩补 `sessionInspector`(输入框自带上下文圆环,缺它页面在模型 chip 前就抛错 —— 浏览器 `tooltip` / `composer-popover-gap` 超时的根因);视觉 harness 的输入框场景给 `EngineClient` 形状的客户端;`plugin-search-layout` 本就绿。
  - `codepuppy-composer-model.cases.ts` 经 `engineClientOf` 把记账假体摆成 `services/engine-client` 边界(载荷原样记账,`{ error }` 信封 = 抛错);命令登记是 accessor;载荷不再带目录(客户端按会话自己解)。
  - 右栏联动用例改指 `SessionRightRail`:`openFileViewer` 落唯一预览页签、第二个文件就地替换;常驻三页签、跳审查、顶栏开合。`SessionRailFiles` 只剩首页右栏在用。
  - 时间线选区浏览器页去掉已删的 `MarkedProvider` / session-ui 样式。

| 证明 | 结果 |
| --- | --- |
| `session-preview-surfaces.cases.ts`(宿主行 13 → 15)「设置「自动批准权限」(#668)」两条 | 全绿;判定不再排除工作区外目录 ⇒ 第一条转红(实测) |
| 审批挂载棘轮、`takeover-adapter-coexistence`、`PermissionDialog`、P-15、进程围栏工作区、注入咽喉、目录写审批、本地门对齐、旧名扫描 | 180 / 0 |
| `codepuppy-composer-model.component.test.ts` | 绿(子进程 127 条,原 64 红) |
| `tooltip` / `composer-popover-gap` / `plugin-search-layout` 浏览器用例 | 4 / 3 / 1 全绿 |
| `file-viewer.test.ts`、`session-rail-files.test.ts`、`session-timeline-selection.test.ts` | 全绿;`openFileViewer` 不开预览 ⇒ 转红(实测) |
| `ui-mac` / `ext` typecheck、设计系统门、north-star、docs-gates、`bin/check-light`、`ALPHA_ENV=dev` 构建 | 0 错误 / exit 0 |

  - 本条记下的「仍红」已由 Pass 3D 转绿,见下一条。

- 2026-12-05 · **Wave 3 Pass 3D + Gemini R1 修复(`624cf92285`…本提交)**。
  - Pass 3D:`hub-three-pages`、`mcp-needs-auth-wiring`、`use-projects`、`session-second-send`、`new-session-workspace` 改由 `fake-engine.fixture.ts` / `EngineClient` 边界驱动;终端、时间线与 `session-mounted-slots` 用例跑在原生引擎 store 上;停靠区、上下文圆环、会话 `⋯`、右栏角标与离开守卫的外壳挂载断言在 `session-mounted-slots.cases.ts`。
  - Gemini 4 Carbon R1(`FIX-THEN-MERGE`,0 Blocker / 6 Major / 4 Minor + 2 ARCH)全部吸收:① 外框顶栏是唯一顶栏,会话面包屑挂进它的标题位,顶栏右侧加右栏开关;⌘K 文件与富块「在预览中打开」展开右栏,新对话 / 首页右栏取走 ⌘K 文件;② `session.inbox.cancelled` 撤掉排队气泡、`delivery.changed` 重读,排队栏动作做完立即重读;③「所有项目」记忆单独渲染、启动渲染一次,ext 与上下文圆环同读 `readMemoryContext`,空文件计 0 字节;④ 每张 `datatable` 富块默认可导出 CSV;⑤ 问题与后台活动四个模式都在,「回到对话」直接打开归档项目里的会话;⑥ 连接器应用在右栏唯一「预览」页签打开(进前后历史),删掉独立的 `McpAppRail`,换会话清空预览;另:冷启动页签读回即写回、系统通知点开回到会话、`isAppRenderer` 改读 `productWindows()`、`session-mounted-slots` 并入子进程宿主表(第 19 行)。

| 证明 | 结果 |
| --- | --- |
| `subprocess-cases.test.ts` | 19 / 0(app-shell 15、session-preview-surfaces 17、session-mounted-slots 6) |
| `session-timeline.test.ts` + `codepuppy-session-workspace.test.ts` | 26 / 0(时间线子进程 135 条) |
| `memory-ipc`、`session-inspector-ipc`、`engine-sync`、`host-seams`、P-15、`locale-regression` | 63 / 0;ext `context-injection` 48 / 0 |
| 变异转红(实测) | 去掉 `inbox.cancelled` 投影 / 排队栏重读 / CSV 默认导出 / 换会话清空预览,各自那条转红 |
| `ui-mac` / `ext` typecheck、设计系统门(110 格 550 处)、`docs-gates`、north-star、`ALPHA_ENV=dev` 构建 | 0 错误 / exit 0 |

  - 未覆盖:系统通知点开回到会话只有类型检查与 P-15 登记簿证明(`index.tsx` 的 `Window` 没有组件用例);`.gate-tests` 改动让本 PR 的门选全部测试。

## Slice 4 · 发版 v0.3.2(#1912)

- 依据:owner U-05「本session 作为 0.3.2 的发包全部纳入本期开发」;发布流程归 delivery-ship。
- 范围:版本号、`CHANGELOG.md`、签名与公证的 macOS 包;发布与流量切换须 owner 明确授权(生产门)。

- 准备(2026-12-05,#1912):`ALPHA_ENV=prod OPENCODE_CHANNEL=prod bun run release:prep 0.3.2` 一次完成版本号、两处 consumer pin、`bun.lock` 与离线目录回放(目录仍为 `2026-12-03.1`,无变化);`CHANGELOG.md` 写入 `0.3.2`;北极星自有包清单拿掉已删除的五个冻结前端落点。打包、签名公证与发布留待 delivery-ship 与 owner 授权。
- 发布(2026-12-05,#1912):`Code Puppy v0.3.2` 签名并经 Apple 公证后发布为 GitHub Release `v0.3.2`(非 draft/prerelease,2026-12-05T04:12:29Z),tag 指向来源提交 `d117e2b56946a59c07c5612e1249511d96dd9c05`,资产含 dmg/zip、两个 blockmap、`latest-mac.yml`、release manifest 与 `.sig`、SBOM;`release:verify 0.3.2` 通过,GitHub 与香港中继的 `latest-mac.yml` 均回 HTTP 200。

### 偏离记录
- `release:prep` 的预检要在 `ALPHA_ENV=prod OPENCODE_CHANNEL=prod` 下跑:不带时 prod 构建配置检查报 `[environments] ALPHA_ENV missing`(第一次运行即停在此处,版本文件已写、重跑幂等)。
