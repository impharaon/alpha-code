---
id: DESIGN-opencode-js-runtime-plugins
title: OpenCode JS/TS 运行时插件托管技术设计
summary: Option B 的宿主代码准入、独立自动化引擎、完整性绑定与进程外崩溃熔断；附实现分工和可证伪判据。
kind: tech-design
status: draft
version: 1
spec: "alpha-work:INT-mcp-and-plugin-platform I-06 (U-02/U-03)"
spec_version: e0eebb026901837688e1a713ba29f797976ec36c
review:
  rounds: 0
  reviewed_sha: ""
  verdict: pending
owners: [owner]
last_reviewed: 2026-11-30
---

# OpenCode JS/TS 运行时插件托管技术设计

## 1. 基线

- 产品依据：[已接受意图 I-06、I-08、I-09](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-mcp-and-plugin-platform.md)，[U-02/U-03 原话](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/originals/INT-mcp-and-plugin-platform.chat.md#u-03)。U-03：「选 b，确认。」四道护栏按 I-06 原文执行。
- 运行权限依据：[alpha-work:INT-safety I-71（Scheme B）](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-safety.md)：后台自动化仅 Auto；其他第三方扩展子进程在所有档位始终沙盒运行。
- 代码勘察基线：`alpha-code@ce806350d1806cc44c1679d37f81c9ed46267af9`。本稿覆盖本次 brief 的 D1 ADR、D2 生命周期、D3 四护栏、D4 平台协调、D5 分工/验证；不虚构未提供的 SPEC 或 AC 编号，不重做 S4a 声明式半片。
- **本稿是已选定方案的送审基线，尚非获批执行规则。** [ADR 修订草案](../../decisions/ADR-040-host-code-amendment.md)须 owner 签署，设计须由编排器安排独立审查后才能升 `approved`。本提交不改生产代码、现行 ADR、Issue 或 Project。

## 2. 地面真相

只勘察安装 → 模块求值 → 自动化选引擎 → 进程退出这条链；已有合法端口或明确新增端口后停止勘察。

| 证据 | 承重事实（上述代码基线） |
| --- | --- |
| P-01 | [ADR-040 决策三、四、方案 C 与判据①](../../../.claude/rules/adrs/ADR-040-extension-package-taxonomy.md)禁止安装写 `plugin[]` 和引擎内第三方代码；`engine-plugin-seal.ts:109` 的 `sealEnginePluginAdditions` 同时封住 `plugin`、`plugins` 的磁盘新增。项目原生来源已有后果 4 的信任例外。 |
| P-02 | `core/src/plugin/module.ts:44–57` 在 npm 解析、`Host.resolve`、`Host.load` / `sources.read` **之前**判 `ManagedPolicy(..., "plugin.use", target)`；`:168` 的 `loadServer` 求值后才验证 default 的 `id + effect/setup`。因此验 ABI 本身也会执行顶层代码，不能当安全预检。 |
| P-03 | `core/src/plugin/supervisor.ts:16` 的 `resolve`、`:127` 的 layer 按 Location 激活、捕获可恢复加载异常、保留失败更新的旧 generation；无法捕获 `process.exit`、原生崩溃或阻塞事件循环。`config/plugin/source.ts:119` 的 `scan` 合并配置与目录发现，不带会话身份。 |
| P-04 | [ADR-049](../../../.claude/rules/adrs/ADR-049-project-opencode-config-behind-trust.md)的唯一规则在 `core/src/config/codepuppy-project-gate.ts`；`install:119`、`begin:423`、`nativeView:519`、`pluginResource:376` 已有信任、原生绑定与策略优先序。`ui-mac/engine/engine-embed.ts:78` 的 `startEngine` 在 `start()` 前安装闸门。 |
| P-05 | `ui-mac/src/main/index.ts:1135–1136` 将同一个 `serverReady` 给调度器和解析器；`automation-scheduler.ts:245–296`、`automation-llm.ts:44–62` 先取得引擎/创建会话，后登记 unattended。会话登记挡不住此前的模块求值。当前并非已实现的“每项目隔离引擎池”。 |
| P-06 | `ui-mac/src/main/plugin-sources.ts:74` 的 `createPluginSources` 持有 capture；`:261–267` 校验 npm integrity；`:452–457` 钉 Git commit。`install-from-source.ts:105` 排除 OpenCode 整包，`:467` 的 `sourceOf` 丢弃 Git/本地定位信息。`ext-ipc.ts:1468–1504` 与 `:1312` 的写通道登记是安装/写入边界。 |
| P-07 | `ui-mac/src/main/server.ts:639` 的 `spawnLocalServer`、`:1186` 的 `onExit`，`sidecar.ts:204` 的 `start`、`:289` 的 ext-ready 与 `index.ts` 的恢复链可复用；`engine-runaway-guard.ts:1–5` 只是日志失控计数，不是持久插件熔断。`server.ts:158` 的启动停滞常量为 60 秒。 |
| P-08 | `packages/kernel`、`packages/engine-host` 及 `PluginPackageV2` / `ExtensionRuntimeSnapshot` 的实现不在此基线。I-08/I-09 是已接受的目标，不能把它们当现成调用接口。现有模块位置见 [modules.md](../../architecture/modules.md)。 |
| P-09 | 当前 `PluginModule` 支持 V2 的 `effect/setup`，没有 V1 函数式插件的通用适配器。外部核对仅到作者仓库：[`oh-my-openagent` 的入口](https://github.com/code-yeongyu/oh-my-openagent/blob/0f5e564e27b4290d550be60c1c879e38be125dc6/packages/omo-opencode/src/index.ts)已有 `setup`；这不是 npm 已发布包或功能兼容性的证明。不得凭关键词或包名宣布所有版本兼容。 |
| P-10 | `ext/src/plugin.ts:625` 直接调用 `plugin-fanout.ts:163` 的 `loadProjectPlugins`，后者在约 `:199` 通过 `deps.importModule` 求值 `.codepuppy/plugins/*.js`，绕开 PluginModule；它当前只有项目信任判断。ADR-040 所说第二注入点仍在，只给 Module 加闸不能满足自动化禁载。 |

代码定位中的 `core/`、`ui-mac/` 均相对 `packages/`。行号用于复核，符号为定位权威。

## 4. 接口契约

### 4.1 ADR 替代边界

精确条文以 [修订草案](../../decisions/ADR-040-host-code-amendment.md)为唯一文本。本设计选择：**账本管理安装，内存快照投影已准入的固定路径，不往磁盘 `plugin[]` / `plugins[]` 加条目**。现有磁盘 seal 保留，无需向任意 npm 导入开洞。

替代的是 ADR-040 决策三第 2/3 项、决策四条件③、方案 C 的绝对禁令及判据①中与“受管 OpenCode JS/TS 宿主代码”冲突的部分；决策三第 1 项收窄为禁止安装修改磁盘数组。Bundle/来源与载荷分离、声明式路径、非 JS 扩展的沙盒边界不变。旧 Phase 4、旧 profile/engine capability 不复活。ADR-049 的项目分类与信任记录不重建；其“允许后原样加载”增加本例外共同遵守的显式宿主代码同意与隔离条件。

### 4.2 安装记录、来源与 I-08 交汇面

以下是 **I-08 的 `PluginPackageV2` 新增载荷分支及其账本字段契约**，不是另建整份 IR 或第二本 installs 文件。转换器只产数据；main 管来源/同意/安装，Core 管运行准入。

```ts
type Digest = `sha256:${string}` // 校验为 64 位小写十六进制
type EnginePurpose = "interactive" | "automation"
type HostCodeOrigin =
  | { kind: "npm"; name: string; version: string; integrity: string }
  | { kind: "git"; url: string; ref?: string; commit: string; subdirectory: string }
  | { kind: "local"; directory: string }

type HostCodePayload = {
  kind: "opencode-runtime" // 执行种类，不是每个生态各建 profile
  abi: "opencode-v2"
  entrypoint: string // 包根内的规范相对路径，不能逃出已准备的运行树
  execution: "host-code"
}
type HostCodeRevision = {
  packageId: string
  sourceKey: string // main 从规范来源身份生成；npm 名/Git URL+子目录/本地 realpath
  origin: HostCodeOrigin
  contentDigest: Digest // capture 的规范树摘要
  runtimeDigest: Digest // 准备后的入口、依赖闭包、锁文件及构建输出摘要
  policyResources: readonly string[] // main 绑定的原始 npm 名或规范本地 target；不由包填写
}
type HostCodeConsent = {
  packageId: string
  sourceKey: string
  scope: { kind: "all-projects" } | { kind: "project"; projectIdentity: string }
  disclosure: "host-code-unsandboxed-v1"
  acceptedAt: string // UTC ISO 8601
}
```

- npm 固定版本 + dist SRI；Git 固定 commit + 子目录 + 树摘要；本地托管安装复制当次 capture，保留真实来源供更新。依赖闭包也必须锁定，不能在运行时让 `Npm.add` 重新解 floating tag。安装脚本/构建若需要运行，必须在同意之后经 I-09 唯一沙盒派生器执行；main 不 import 插件做探测。TS 使用现有插件源码加载/构建能力，不自造解释器。
- `runtimeDigest` 的文件清单、摘要算法沿 I-08 的内容寻址实现；运行树不包含插件可写数据，写数据走现有包 DATA 目录。每次 import 前重验运行树；不符返回 `integrity-mismatch`，不以重新下载掩盖差异。来源缺 SRI 等错误返回既有来源错误，不执行模块补猜格式。
- 首次同意覆盖同一包、同一来源身份及作用范围的宿主代码能力；**没有同意到期、每次启动确认或每版本重确认**。更新预览绑定确切新 revision；同来源更新复用 consent，来源/作用范围扩大或声明式包首次加入 host-code 才走独立风险页。
- 原生配置来源沿 ADR-049 的引用管理：用户文件不改写/复制，保留实时编辑语义；其摘要表示本代观察值，不谎称永久固定。本地“托管安装”才使用固定副本。原生 JS 同样须登记宿主代码 consent，并在装载前检查政策、信任、用途及熔断；首次发现只列为待启用，不能先 import 再补确认。
- ABI 以被装载的真实 revision 在真实引擎中的结果为准。缺少 V2 `effect/setup` 返回 `abi-incompatible`，保留包与错误供更新，不回退 V1 引擎、不新增兼容循环。`oh-my-opencode` 必须取实际发行包验收；若指定发行版没有 V2 入口，向编排器交回该版本缺口，不能交付一个静默无效的“已启用”。

### 4.3 护栏①：独立风险页与 IPC

复用定制中心安装/详情/列表。所有 host-code 候选和已装行显示固定标签 **「宿主代码 · 无沙盒」**，不可用“安全/已沙盒”替代。点击“安装”后，先展示独立一步：

| 元素 | 冻结文案/行为 |
| --- | --- |
| 标题 | 允许「{插件名}」运行宿主代码？ |
| 标签 | 宿主代码 · 无沙盒 |
| 正文 | 此插件会在 Code Puppy 的引擎中运行，不受沙盒保护，可以读取和修改你电脑上的文件，也可以访问网络。只安装你信任的插件。 |
| 辅助一句 | 后台自动化不会加载此类插件。 |
| 信息 | 名称、来源、固定版本/commit 或本地路径；不把摘要、策略名或内部状态放上屏。 |
| 按钮 | 主按钮「允许并安装」；次按钮「取消」。已装待启用来源用「允许并启用」。无额外复选框。 |

风险同意不等于项目信任、包其他权限授权或 Auto 的沙盒承诺。列表停用/启用沿现有开关；首次缺 consent 的启用进入此页，不再叠第二个同意弹窗。受策略拒绝显示「此插件已被管理策略停用」；未信任项目复用已有允许项目入口。此稿只冻结文案/状态/传输，不改视觉稿；UI 消费者须沿现有定制中心组件与 live frame 补受影响状态的渲染核对。

```ts
// 新增共享 DTO；preview 为读通道，confirm/recover 必须登记在现有 gated write 表。
type HostCodeAction = "install" | "enable" | "update"
type HostCodePreviewRequest = {
  action: HostCodeAction
  ref: { kind: "candidate"; candidateId: string } | { kind: "installed"; packageId: string }
  scope: { kind: "all-projects" } | { kind: "project"; directory: string }
}
type HostCodePreview = {
  previewId: string
  name: string
  sourceLabel: string
  revisionLabel: string
  disclosure: "host-code-unsandboxed-v1"
  consentRequired: boolean
}
type HostCodeConfirmRequest = { previewId: string }
type HostCodeRecoveryRequest = { packageId: string; action: "retry" | "disable" | "uninstall" }
type HostCodeError =
  | "unknown-preview" | "source-changed" | "project-changed"
  | "consent-required" | "policy-denied" | "project-untrusted"
  | "integrity-mismatch" | "abi-incompatible" | "quarantined" | "runtime-unavailable"
  | "transaction-failed"
type HostCodeResult<T> = { ok: true; value: T } | { ok: false; code: HostCodeError }
```

- 通道：`ext-host-code-preview` → `HostCodeResult<HostCodePreview>`；`ext-host-code-confirm` → `HostCodeResult<{ packageId: string; enabled: boolean }>`；`ext-host-code-recover` → `HostCodeResult<{ packageId: string }>`。I/O/提交失败沿既有稳定码 `transaction-failed`，不吞错误；上述稳定码由 UI 翻译。
- main 用随机 previewId 留存 capture、revision、action、scope、原安装代和 `event.sender.id`；renderer 不回传任意入口、路径、包声明、digest 或 `confirmed: true`。只有同一 sender 的确认可消费。preview 无额外 TTL；窗口销毁即撤销，成功事务才消费，同 request 重试返回原结果。
- preview 不执行第三方代码，也不安装 package scripts。confirm 重验 sender、项目身份、来源和旧安装代，再在同一账本事务写 consent + 安装/开关。源变、更新代变返回 `source-changed`，项目变返回 `project-changed`，不得把旧同意挪给新来源。取消不提交、不求值。
- 聊天安装、市场安装、目录/npm/Git、导入、native 启用共用此准入；模型工具不得代点风险同意，先返回现有定制中心入口。renderer 只能请求动作，main 是批准记录的唯一写者。

### 4.4 护栏②/④：运行准入端口

新增 **Core 自有 `CodePuppyRuntimePlugins`**，通过 `engine-embed.startEngine` 必填 hooks 安装；借 `PluginModule.load` 最前的一处窄调用，在任何 npm 解析/源码编译/模块求值之前完成准入。它复用现有 `ManagedPolicy` 和 `CodePuppyProjectGate`，不在 main 重写策略解释器。

```ts
type RuntimePluginRef = {
  target: string // ConfigPluginSource 已归一化的原始 target，不是模块自报 id
  directory: string // 当前 Location
}
type HostPluginAdmission =
  | { admitted: false; reason: HostCodeError | "automation" | "disabled" }
  | { admitted: true; attemptId: string; packageId: string; revision: HostCodeRevision; loadTarget: string }

type RuntimePluginHost = {
  purpose: EnginePurpose // 启动必填、进程生存期不可改变；无默认 true 开关
  admit: (ref: RuntimePluginRef) => Promise<HostPluginAdmission>
  checkpoint: (event: {
    attemptId: string; packageId: string; runtimeDigest: Digest
    phase: "before-import" | "setup-complete" | "load-failed"
  }) => Promise<void> // main 持久提交后才 ACK；失败不 import
}
```

`attemptId` 由 main 为该次装载发放；不得由插件填写。`purpose` 属启动文档/进程身份，不能由 Session agent、项目配置或 renderer 改。`admit` 在 main 读取同一 packages.db 安装/同意/隔离状态；Core 在同一代配置内额外执行下面的合取判定，不信任包自报的 permission 或 source：

1. Core 先按 P-02 的资源规则检查原 target 的 `ManagedPolicy("plugin.use")`；主机绑定的 npm 原名、原生 target 与最终固定物理路径也分别检查，**任一 deny 即拒绝**。路径重写不得洗掉对 `oh-my-opencode` 的拒绝；`@scope/name@version` 正确去版本，普通绝对路径不剥 `@`。
2. 已安装且 enabled，来源/作用范围相符，有匹配 consent，未 quarantine，完整性通过；项目原生来源还必须通过 **ADR-049 的同一项目身份/信任读取**。全局安装不以此替换既有工作区权限；项目自写 allow 不能抵消未信任。
3. 自动化进程直接拒绝所有第三方目标，早于 `admit` 的下载/准备及 `PluginModule` 私有 `load`；只允许随应用固定的内置插件及 ext 接缝。第一方依据来自应用构建固定入口与内容身份，不能只比较 `id`、`opencode.*`、包名、目录前缀或模块声明。
4. 通过后用 `loadTarget` 装载；托管包指向固定运行树，绝不让原 npm 字符串进入 `Npm.add`。`before-import` ACK 之前禁止 `Host.load` / `sources.read`。返回 generation 的 effect 包装 setup 完成/失败 checkpoint；沿原 Supervisor 及 registry 生命周期激活，不造第二条 hook/tool 执行循环。

这是独立于配置 allow 优先序的必经合取，**不能仅插一条低于 MDM 的 deny 策略代替**。既有 `PluginModule` 的政策判断保留；新增端口让来源别名、同意与进程用途在求值前有实际控制点。模块加载后导出的 id 不参与安装/隔离归属，重复 id 仍由 Supervisor 原逻辑处理。

**第二注入点同样收口（P-10）**：新增 `@opencode/plugin/codepuppy-runtime-plugins` 纯端口模块，由 Core 安装绑定，供 ext 调用同一个 Core 准入和检查点 authority；ext 不 import Core 或 Electron main，不复制判定。其 `admit(ref)` 返回上述 `HostPluginAdmission`，`checkpoint` 复用上述签名。`loadProjectPlugins` 在 `deps.importModule` 前 await 准入及 before-import ACK，按获准 loadTarget import，原 setup/cleanup 行为保留并回报结果。端口未绑定时不加载第三方。automation 用途必须在 ext preload/setup 前安装，项目已信任也不能跳过；原生扇出文件纳入同一来源登记、同意与隔离。不得把“ext 属第一方”推导为“ext 自己再 import 的项目 JS 也属第一方”。此为四护栏的必需同链改动，不扩成第二套插件平台。

### 4.5 护栏③：独立自动化引擎，禁止同进程复用

| 候选 | 结论与依据 |
| --- | --- |
| 同一引擎按 Session 筛 hook/tool | 否决：模块已在 Location 激活时求值，timer、全局修改、后台任务不需要 hook/tool；unattended 登记也晚于会话创建（P-02/03/05）。 |
| 同一 Node 进程内两个 Location / 两张 Layer 图 | 否决：模块缓存、globalThis、事件循环及任意顶层副作用仍共享。 |
| **独立 OS 引擎进程 + 不可变 automation 用途** | **采纳**：模块缓存/事件循环分开，导入咽喉在进程首次 Location 激活前禁止第三方目标。即使交互引擎先加载了 JS，也不会污染自动化进程的加载图。 |

main 按 `EnginePurpose` 管理现有 sidecar 的两个用途实例，自动化按需启动并复用自己的实例，不按任务多建进程、不加 UI 模式开关。二者都用当前 OpenCode 2 SDK 与同一 `startEngine`，不切换 v1/v2 API。`startAutomationScheduler` 与 `initAutomationLlm` 的 awaitServer 统一改接 automation 实例；定时、手动“立即运行”、解析临时会话及其 subagent/延续都归这一实例。不可用时沿现有任务失败结果返回 `runtime-unavailable`，不回落交互引擎。

**冻结的数据隔离选择：两个引擎使用不同的会话数据库。** automation 库路径由现有 `engineDatabasePath` 的同一根派生固定用途后缀；main 自动化 run record 保存 `{ sessionID, enginePurpose: "automation" }`。这样交互侧的 resume / advisory wake / ID 重用不能把自动化 Session 在带插件的进程里执行，不需要改 SessionRunner/SessionExecution 的会话契约或跨进程所有权。用户仍在同一自动化详情看到报告和会话；main/engine-adapter 依据记录选对应客户端，详情、订阅、interrupt、remove、恢复全部跟随该 connection。不是把会话复制进交互库。自动化详情允许查看、沿自动化方式重跑；既有会话交互入口若存在，同样路由原 automation 引擎，不能借“查看”换执行环境。

两进程可共享 main 的只读包快照/同意和信任 authority，但不共享已装载模块、插件实例、effect runtime、engine credential/bootstrap 全局槽。各自拥有连接口令、进程消息路由、generation、launcher/egress 实例身份及取消链。main 的包状态改变发布给两个实例，automation 始终忽略 host-code 载荷；第一方 ext 的 MCP/hook 路径继续消费过滤后的声明式快照并强制沙盒。

**工程隔离的准确承诺**：产品装载链不会在自动化进程求值第三方 JS，也不会调用其 hook/tool。宿主代码本来具有本机用户权限；独立进程不是抵抗恶意代码攻击同用户文件/进程的安全沙盒，不能承诺已获用户同意的任意恶意 JS 无法主动攻击另一进程。这也正是独立风险页必须披露的边界。

## 5. 数据、生命周期与失败

### 5.1 托管生命周期

| 动作 | 原子持久化与运行效果 |
| --- | --- |
| 安装 | capture/静态识别 → 风险同意 → 沙盒内准备依赖/构建 → 验固定运行树 → packages.db 一次提交 revision + consent + enabled。先提交再投影；失败不发布半包；不在主进程/renderer 求值。 |
| 启用 | 重验准入后提交 enabled；交互引擎加载原生 generation。显示“已启用”须拿到 setup-complete/真实状态，不能把账本 enabled 冒充已运行。 |
| 停用/卸载 | 先提交 enabled=false / 移除安装与 consent，再撤 generation。**已 import 的代码不能可靠热卸载**：main 关闭交互引擎并经现有换代路径重启，完成后才报告已停用/卸载。运行中会话按已有断线恢复展示，不自动重放 provider 请求；自动化进程继续运行。卸载不删除用户原生目录或包 DATA。 |
| 更新 | 同一来源重新 capture，给出现有“更新”动作；准备完成后一次切换当前 revision，随后重启交互引擎清除旧模块。新 revision 激活失败进入隔离，不以旧 generation 继续谎报更新成功；不新增自动降版/回滚流程。 |
| 原生来源变化/撤销信任/新增政策 deny | 复用 watcher 与原生绑定；变更重验准入。已求值目标被撤销或 revision 变化时同样换代，不能仅移除 hooks 后宣称代码已停止。 |

`packages.db` 是安装、consent、隔离与装载尝试的唯一持久 authority；I-08 SQLite WAL 事务发布快照 revision。内容目录先准备，事务只切引用；崩溃重启读已提交值，不靠 renderer 补写、不新增 ext-transaction/WAL 文件。并发动作带旧 revision 比较，旧 preview 不能覆盖新状态。

### 5.2 护栏④：main 持久熔断，先隔离再重启

熔断不依靠插件自己的异常处理。**冻结阈值：滚动 10 分钟内 1 次非计划失败即隔离；隔离无自动到期。** 10 分钟为诊断计数窗口，不是十分钟后自动重试。选择 1 次是因为第一次插件启动就可能结束整个引擎，没有必要用用户会话再试第二次。只对插件自动恢复，不改变任务预算。

最小账本关系（I-08 同库，不另建 crash JSON）：

```ts
type HostCodeQuarantine = {
  packageId: string // 跨 revision 生效，避免 watcher/更新改摘要无限绕开
  since: string // UTC ISO 8601
  reason: "load-failed" | "engine-exit" | "startup-stall" | "incomplete-start"
  attemptsInWindow: number // >= 1；10 分钟窗内按 attemptId 去重
  runtimeDigests: readonly Digest[]
}
type HostCodeAttempt = {
  attemptId: string
  engineGeneration: string
  packageId: string
  runtimeDigest: Digest
  startedAt: string // UTC ISO 8601
  phase: "importing" | "active" | "healthy" | "planned-stop" | "failed"
}
```

1. `before-import` 在 main 提交 attempt 后 ACK；顶层代码立即 `exit(0)` 也算非计划失败，不能只看非零 exit。setup 成功为 active；engine/ext ready 且外部 heartbeat 连续正常 60 秒后为 healthy。已知 load/setup 抛错记 load-failed 并立即隔离，不让 watcher 不断重试；初始化计时复用 P-07 的 60 秒停滞界限，heartbeat 由 sidecar 发、main 看，事件循环卡死由 main 终止。
2. 任一装载阶段失败能唯一归属时隔离该 package；进程退出/卡死不能可靠定责时，**隔离本代所有已经开始求值的第三方包**，不只猜“最后一个包”。UI 表述为“启动失败后已暂时停用”，不指控每个都是坏包。普通运行期非计划崩溃也走同一归属/隔离路径，避免延迟崩溃绕过启动计时。
3. main 在同一事务标失败、写 quarantine、切快照，再至多启动 **一次**不含这些第三方包的干净交互引擎；已有 respawn 入口必须消费此结果，不能与熔断器各自开恢复循环。持久化失败也只准用全第三方禁用的快照启动，不能用旧快照重试；干净引擎仍失败则停止自动重启，进入既有 Recovery。
4. 应用再次启动先读取未闭合 importing/active attempt，归为 incomplete-start 并隔离，再启动引擎，堵住 main/整应用一起崩溃的重开循环。正常退出/用户停用在杀进程**之前**记 planned-stop，不计失败。重复 exit 消息按 generation + attempt 去重；迟到 checkpoint 不能清除隔离。
5. quarantine 与 consent、enabled 分开：用户意图仍可保留 enabled=true，但有效运行态为 quarantined；时间流逝、重开应用、更新、改变档位均不清除。恢复 UI：“「{名称}」启动失败后已暂时停用。” 主动作「重新启用」，次动作沿原列表的停用/卸载；无第二个风险弹窗（原 consent 仍匹配）。retry 清该包隔离并发放一次显式尝试，失败立即重新隔离。policy deny、未信任或 consent 缺席仍须先满足原条件，retry 不越权。

main 活着时能捕获副进程终止/卡死；任意恶意宿主代码对 OS 的主动破坏不在“自动熔断”等价沙盒的承诺内。计数与恢复均由 main 驱动，熔断从不回放 prompt 或模型工作。

## 6. 架构落点

| 所有者 | 责任与依赖 |
| --- | --- |
| Schema | 启动用途、准入/检查点纯 DTO；不依赖 Core/Server。 |
| I-08 Kernel / PluginPackageV2 | `HostCodePayload` 分支、来源 revision/consent/隔离/attempt 的 SQLite 记录与快照；只有一份 IR/校验器，不保留第三方 JS 专用平行账本。该包尚未存在，须由 I-08 建立并更新模块图后集成。 |
| ui-mac main / shared / renderer | main 承接来源、写通道、确认、用途实例路由和进程外熔断；shared 提供 DTO；renderer 只画同一状态。`ext-ipc`、source installer 与现有 native binding 复用同一安装 authority。 |
| Core `CodePuppyRuntimePlugins` / Plugin 纯端口 / ext | 新增自有模块：本代 ManagedPolicy + 来源身份 + host admission 的唯一合取；`PluginModule.load` 与既有 `loadProjectPlugins` 在求值前调用同一 authority，分别在已有生命周期回报检查点。Plugin 仅持端口类型/绑定，ext 不依赖 Core，不再写一套准入。 |
| engine-embed / sidecar / I-09 engine-host | 用途在 start 前必填安装；复用同一插件 Supervisor。当前入口升级到 engine-host SPI 时直接携带同一契约，不重建配置翻译胶水。用途隔离的实例与路由是新增能力，不声称当前 spawnLocalServer 的模块级单例已支持它。 |
| I-71 / I-09 ExecutionLifecycleHost | 第三方声明式 hook/monitor/LSP/本地 MCP/启动器全部走唯一 `spawnSubprocess`，所有会话档位强制沙盒；不因同包还有 host-code 而豁免这些进程。 |

**Option B 的 JS/TS 本体是唯一显式 opt-in 的宿主代码例外**，包括其同进程模块依赖，不向 MCP/LSP/命令 hook 扩散。不得把普通 hook 包装成 JS 壳自动获取例外；进入 host-code 分支须走完整披露、同意、政策与熔断。宿主 JS 自己任意调用 `child_process` 无法被普通 JS wrapper 严格约束，属于已披露风险；产品拥有的扩展派生路径仍须受 I-09 沙盒强制，不能宣称 wrapper 防住任意宿主代码。GUI/TUI 入口不因安装 server 插件而被自动激活到 Electron main/renderer；本片只加载 engine server 入口。

依赖方向遵守 [模块图](../../architecture/modules.md#依赖方向)；Client 不导入 Core/Server 运行时代码；不增加外部依赖，不改 Protocol/HttpApi，不触发引擎代际切换。`constraints.md` 的 **K1 不变**（Auto 档权威仍属 I-71，purpose 不是新档位），**K2 收敛**（一个准入、一个安装账本、一个派生器）。生产新增模块/所有者须在其实现片同步更新模块图；本次没有生产模块变更。

**明确新增的合法端口，不留给实现者再选方案：**

| 端口/现有落点 | 决定新增的能力与集成条件 |
| --- | --- |
| `engine-embed.startEngine` / bootstrap / `CodePuppyRuntimePlugins.install` | 必填 RuntimePluginHost，双进程独立安装；缺失拒绝 Code Puppy 启动，上游未安装入口保持原行为。 |
| `PluginModule.load` / 返回 generation.effect | 准入在第一次求值之前；包别名/实际路径双政策，before-import 持久 ACK，setup 完成/失败检查点。属于新增上游窄接管，ADR 草案一并列明，获批前不改。 |
| `@opencode/plugin/codepuppy-runtime-plugins` / `ext.loadProjectPlugins` | Core 绑定纯端口，ext 在现有 import 前调用；未绑定/automation 均不执行项目 JS，setup/cleanup 不重写。与 Module 共用全部准入和熔断状态。 |
| `spawnLocalServer` / main 引擎宿主 | 从单实例槽提升为按 purpose 的实例状态，独立 boot、连接、消息、恢复；automation 单独数据库；现有全局 publication 不得串代/串用途。 |
| I-08 ledger / I-09 snapshot | 同库事务写 consent/quarantine/attempt，投影 revision/purpose/host-code 选择；I-08/I-09 实现者消费 §4 的形状后集成，不写临时 v3 兼容分支。 |
| `ext-ipc` / gated write / preload | §4.3 三通道、main sender 绑定，沿现有安装动作提交；旧安装入口不得绕过 host-code 判断。 |

## 8. 分工边界与验证判据（本次 brief 要求）

以下为同仓并行实现的**责任交汇与验收输入**，不是已派发 Task 或 `plan.md`。具体文件顺序/测试落点由实现者按现有模块测试写执行计划；D1–D5 只对应本次分配项。

| 责任面 | 消费契约/可并行边界 | 集成前依赖 |
| --- | --- | --- |
| 来源与 I-08 账本 | §4.2、§5，capture/锁定树/事务及快照；不碰 UI、Core loader。 | I-08 的唯一 IR/SQLite 入口，ADR 签署；不可先建第二本账后迁移。 |
| Core 装载准入 | §4.4，原 Module/Supervisor 生命周期及 ext 项目扇出同一准入端口；可用真实现有插件样本验证。 | 新窄接管获批；集成消费账本/快照，不自行存同意。 |
| main 用途实例/自动化 | §4.5、§5.2，独立 db/连接/恢复及调度器、解析器/详情路由；不改 Session 算法。 | bootstrap/host SPI 携用途与检查点；I-71 的 Auto 与 I-09 派生器。 |
| 定制中心 IPC/UX | §4.3、§5.1，复用组件/安装命令/状态，补 live frame。 | 账本事务入口；现有视觉 authority 的受影响状态渲染核对。 |
| 集成验证 | 真实来源 → 确认 → 导入 → 自动化 → 崩溃 → 重开全链。 | 上述交汇完成；oh-my 实际包 revision + integrity，不拿名字做 fixture。 |

| 判据 | Red（已知坏必须可失败）→ Green（实际入口证据） |
| --- | --- |
| D1 禁令边界 | 任意安装向磁盘 `plugin/plugins` 新增仍红；完成同意的固定运行树经内存准入加载绿；移除准入调用后无同意顶层哨兵执行，使负向断言红。 |
| D2 生命周期/完整性 | npm SRI 错、Git commit 换、capture 后本地变化、依赖/入口篡改、旧 preview 覆盖新代均在求值前失败；真实 npm/Git/本地各一包安装/启停/更新/卸载绿，无浮动运行时安装。停用后旧 timer 也不再执行。 |
| D3① 同意边界 | 未确认/取消/伪造 previewId/另一 sender/换来源与项目/聊天直接 install 均不 import；同 sender 正确确认只提交一次，列表标签与独立风险页逐字可见，普通声明式安装不新增此页。 |
| D3② 项目信任 | 沿 ADR-049 真实 `.opencode/plugin/*.ts`、`plugins/*.js`、项目 plugin 配置、file URL、相对/绝对/包名样本：未信任哨兵零次，信任且有 consent 后可运行；项目 allow、同名第一方伪装不能放行。撤信任重启后无残留 timer。 |
| D3③ 顶层隔离 | 同项目先交互加载，再定时/立即运行/解析临时会话/子会话/恢复自动化：自动化 PID 与交互 PID 不同，顶层、hook、tool 三种哨兵在自动化均零次；即使交互实例崩溃也不回落。`.codepuppy/plugins/*.js` 同测；只给 Module 加闸或只加 Session hook gate 的变异必须失败。自动化详情继续走其独立库/客户端，交互 resume 不可执行该 ID。 |
| D3④ 政策 | 对原 npm 名、带 scope/版本、原生路径与最终加载路径设置真实 ManagedPolicy deny；各入口含恢复均零求值。移除原名政策检查后以固定路径洗来源的变异应红。 |
| D3④ 熔断 | 真实子进程覆盖 import/setup throw、`exit(0)`、非零退出、事件循环卡死、main 未闭合 attempt、重复/迟到消息；首次失败持久隔离，重开仍隔离，只起一次干净引擎；干净引擎再失败停止恢复。显式 retry 只有一次尝试，计划退出不误计。时间窗不清 quarantine。 |
| D4 边界 | 同包的 JS 在交互按 consent 运行，其声明式 MCP/hook/LSP/monitor 仍走真实沙盒派生器；Automation 无 host-code。新分支不得激活 GUI/TUI；实际发行的 oh-my 固定包在当前 V2 引擎 setup + 一个真实 hook/tool 成功，未支持 ABI 明确报错。 |

纯算法/解析放最低层；Module/IPC/双进程装载属于 integration，使用本仓现有模块测试入口和真实子进程。真实自动化调度/打包沙盒与发行包验收属于 scenario/一次性证据；本片不把它们扩大为每个 PR 的全量门。fixture 从 P-04 的 `engine-plugin-policy.engine.cases.ts`、P-06 的真实 capture、实际发行包取得并记版本/来源；恶意行为探针是本系统插件 API 的故障注入，不手造 npm tarball/第三方 manifest 冒充真格式。实现片结束报告 `affected-tests --list` scope；新增依赖须由 import、literal path 或精确 `.gate-tests reads` 可追踪，不加 `all`。

## 9. 回滚

本设计提交无数据变更，无回滚方案。实现使用新载荷及字段，不迁移旧安装记录、不引入双读或自动降版。用户停用/卸载与崩溃恢复是已要求的生命周期，按 §5 执行。

## 10. 裁决与审查结论

| 裁决 | 依据与版本 |
| --- | --- |
| Option B 采用四护栏，其他扩展继续强制沙盒 | I-06 U-03、I-09、I-71；不重开 A/B 产品选择。 |
| 自动化独立 OS 引擎 + 独立会话库，启动用途不可变 | P-02/03/05；同进程 Session gate 拦不住顶层副作用，独立库避免改 Session 执行所有权。 |
| 磁盘 seal 保留，新增求值前准入 | P-01/02/04；不能让 managed allow 的优先序覆盖必需的用途/同意/隔离合取。 |
| 首次失败即隔离、无自动解除、一次干净重启 | P-03/07；阈值为本设计工程裁定，非虚构 owner 原话；避免用下一次用户会话试坏插件。 |
| 单一 I-08 账本/IR；已选新端口显式列出 | P-08，§6；依赖并行实现，不新增临时存储和迁移。 |

**交接（送审稿 v1）**

- 依据版本：§1 的 intent SHA、代码 SHA 及本次 S17 brief。
- 已核：S17 designer / Codex（GPT-6）；核对 P-01–P-10 与职责/端口闭合，作者自检不冒充独立审查。文档命令与结果见提交交接报告。
- 已定勿重开：§4.2–4.5 的来源/IPC/准入、独立用途进程+库及 §5 熔断；若反证失效只返回受影响小节。
- 下一步：编排器独立审查本稿及 ADR 替代条款；owner 签署 ADR 草案后安排上述实现责任面。签署前现行 ADR-040 继续有效，不能仅拿 `status: draft` 设计放行 loader 修改。
- 遗留去向：ADR 签署、I-08/I-09/I-71 的合法接口实现与实际 oh-my 发行包验证归原实现/集成责任；本次未创建 Issue、未批准视觉稿、未运行行为验收。没有本片外代码修复或新产品限制提案。

**文档验证与范围说明**

文档影响分类为 architecture/decision。两份正文是唯一设计/ADR 草案；`docs/README.md` 由规范生成器更新。按本次 brief 明确要求，§8 包含实现责任交汇及红绿判据，但不另写实现者的 plan.md；现行 `.claude/rules/` 与全部生产代码不变。

- `docs_index.py --write` / `--check`：exit 0；生成器同时收敛基线已有索引漂移，不手改生成块。三份改动文档的 `check-doc-links.py`：exit 0，456 个相对链接；`git diff --check`：exit 0；`north-star-guard.sh`：exit 0。
- owning alpha profile 只读检查（临时投影到本 worktree 的 alpha-code 项，不改治理配置）：`check-docs-contract --changed-since origin/alpha` exit 1。新增两份正文无契约 finding。固定代码基线的临时 detached worktree 同命令有 56 个 error；当前有 57 个：消除了 1 个 index.stale，余下 55 个原有 error，生成索引又显露 2 个来源摘要的跨仓裸引用（`docs/README.md` 的 alpha-work:INT-safety、alpha-work:INT-upstream-upgrade-readiness）。基线对照工作树已移除。
- 从 `packages/ui-mac` 执行五个 docs-anchor 测试文件：exit 1，67 pass / 1 fail；唯一失败为 `old-name-scan.test.ts` 方向 A。生成索引带出的 `PLAN-domestic-cloud-connectivity`、`PLAN-video-understanding` 元数据增加了旧仓名命中，`scripts/old-name-exceptions.tsv:58` 等计数未同步。其余四文件通过；没有放宽判据或改登记表。
- `affected-tests --list`：exit 0，scope 为 `affected tests: 20 of 772 test files`；只做文档锚点验证，不把此设计提交说成运行时行为已验收。

OPTIONAL / 编排器接收：上面两类索引衍生红项须由文档治理/机械登记同步负责方处置；其他 55 项既有契约错误保留原处，本片不扩展修复。完整只读输出在本机 `/tmp/s17-docs-contract/result.json` 与 `baseline.json`，不作为规范或提交内容。ADR 独立审查、owner 签署与实现验证仍按前述责任交接。
