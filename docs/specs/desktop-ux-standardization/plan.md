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
- 核对:Slice 2 车道在计划阶段补齐本节后交编排器核对。

### 改动
| 文件 | 改什么 |
| --- | --- |
| `renderer/services/`、`renderer/stores/` | 承接 ADR-056 表中的借用接缝(serverSync / serverSDK / MCP 登录、平台宿主与 WSL、主题与对话框宿主、tabs/layout、命令与快捷键、权限 feed、终端 PTY、流式 Markdown worker),原生 `@opencode/client` |
| `main/` 新协调器、`preload` | `native-view-place` 与 `rail-preview-open-artifact`(design §4.3);窗口缩放后重放;MCP 视图显隐与 guest resize 收归协调器 |
| `shared/settings-adapters.ts` 与设置 store | `authority-invalid` 默认值重基恢复入口(design §4.5) |
| 五个冻结 v1 包、两份 `.tgz`、`engine-adapter/`、`frontend/` pin 与补丁、`codepuppy-check.sh` `[2/14]` | 生产导入清零后整体删除;同时删 design §6.1 列出的 0.1.x/0.2.x 兼容迁移 |

### 顺序
1. services/stores 承接,每个接缝带一条从真实入口驱动的回归。
2. 原生视图协调器与产物打开口。
3. 导入清零 → 卸 AppInterface → 删包与兼容迁移(同一 PR 内按 ADR-037 的形状验证,不半代次)。

### 风险
双路由、快捷键分裂与 PTY 生命周期断裂(ADR-056 否决先套壳的理由);以「导入清零」作为删包的机械前提。

### 证明
由 Slice 2 车道在计划阶段填写;至少覆盖 AC-03(切模块后草稿、滚动与终端保留,原生预览不盖住其他页面)与删包后的生产导入扫描。

### 偏离记录
暂无

## Slice 3 · 三条并行界面车道(#1911)

- 依据:spec v1 AC-01～AC-14;design §4.4～§4.6;V2 样张 [frames.html](../../design/2026-12-04-ux-v2-samples/frames.html)。
- 核对:三条车道各自补齐小节后交编排器核对。

| 车道 | 范围 | 主要 AC |
| --- | --- | --- |
| 3A 外壳 + 设置 + ⌘K | AppShell 挂 `.ui-root` 并删旧值层与依赖它的断言;四模块联动左栏;设置自动保存;统一搜索与命令 | AC-01、AC-02、AC-04、AC-13 |
| 3B 单一预览 + 时间线富块 | 文件「全部 / 本次产出」与唯一动态预览页签;富块注册表(morphdom 岛、高度缓存);行为提示与清单逐字一致 | AC-05～AC-09 |
| 3C 活动 + 账户用量 + 模型/BYOK + 记忆与组件 | design §4.6 五个领域服务;顶栏活动胶囊;近七日趋势;记忆管理;组件就绪状态 | AC-10～AC-12、AC-14 |

3C 开工前先核实 design §10「已知未闭合」②③(MCP 后台任务快照端口、CLI 与语音模型安装器入口)。

### 偏离记录
暂无

## Slice 4 · 发版 v0.3.2(#1912)

- 依据:owner U-05「本session 作为 0.3.2 的发包全部纳入本期开发」;发布流程归 delivery-ship。
- 范围:版本号、`CHANGELOG.md`、签名与公证的 macOS 包;发布与流量切换须 owner 明确授权(生产门)。

### 偏离记录
暂无
