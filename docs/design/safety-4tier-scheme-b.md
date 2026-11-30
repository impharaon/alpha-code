---
id: DESIGN-safety-4tier-scheme-b
title: 四档权限与方案 B（沙盒下沉到子进程）技术设计
summary: 引擎进程不再给自己套 Seatbelt；改为在引擎进程里装一层「派生地板」，凡是从引擎进程派生的子进程默认套上与今天同一份引擎围栏，只有经主进程确认、属于「全部批准（无沙盒）」会话的交互式 shell/文件操作才不套；受围栏档的内置文件操作交给一个受围栏的文件工作进程执行（内核判定，不写 TypeScript 路径替身）；第三方扩展子进程（hook/monitor/LSP/本地 MCP/会话环境脚本）在类型上只能受围栏；无人值守自动化由主进程拒绝解除围栏。新增一处上游接管（core environment.ts 的驱动分派），扩展两处既有接管（core tool.ts、core shell.ts）。
kind: tech-design
status: draft
spec: pending
spec_version: 0
review:
  rounds: 0
  reviewed_sha: ""
  verdict: ""
owners: [owner]
last_reviewed: 2026-11-30
---

# DESIGN-safety-4tier-scheme-b｜四档权限与方案 B 技术设计

只放决定：契约、落点、失败处理、裁决。文件清单、提交顺序与测试归实施方的 `plan.md`。§3、§7 已退役，编号不复用。

坐标约定：`A` = `origin/alpha@63fcac160c`（本设计的读码基线）。「读」= 读码得出；「推」= 推断，未验证（集中列在 §2 末尾 U-1..U-4）。本设计**没有跑任何实验**，所有运行期性能与覆盖面结论都标为待验。

## 1. 基线

- **Spec：尚无已批规格。** 本设计只能以已批意图为输入：impharaon/alpha-work@`9fdabe4` 的 [INT-safety](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-safety.md) I-71（U-49 批四档，U-50 选方案 B）、[INT-mcp-and-plugin-platform](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-mcp-and-plugin-platform.md) I-09（U-02）与 I-06（U-03 选 B + 4 道护栏），以及审计 [scope-16 §3.2](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/governance/audits/2026-11-30-full-portfolio/scope-16-mcp-plugin-ecosystem-audit.md)。I-71 原文写明「后续随 Scope 14 Phase 2 协同立规格」，规格未立。
  - **冻结前置（BLOCKED 范围，见 §10）**：①由 `delivery-spec` 立 I-71 规格（用户可见：档位名、四档各自说明、Windows 上的如实说明、终端面板与联网工具的边界）；②同一规格变更改写已批规格里所有「全部批准」的指代与「引擎进程被内核拒绝」类 AC：`SPEC-child-process-write-fence` v9、`SPEC-tool-network-egress` v2、`SPEC-unattended-run-permissions` v2、`SPEC-engine-config-fence`、`SPEC-stored-credentials-fence`、`SPEC-secrets-usable-not-visible`；③owner 批准 §6 的新上游接管。三项齐之前本设计只供技术审查，不得 `approved`。
- **覆盖（意图结论编号，规格立好后替换为 AC 编号）**：
  - O1 现行「全部批准」改名「自动（Auto，带沙盒）」并为默认档；
  - O2 新增「全部批准（无沙盒）」：不套 OS 写入沙盒、不走出网代理围栏、无审批拦截；
  - O3 会话级零重启切换（U-50）；
  - O4 主进程保管凭据 + 工具输出密钥遮盖在四档都开着；
  - O5 无人值守自动化只跑 Auto；
  - O6 第三方扩展子进程在任何档位都受围栏，无沙盒只作用于用户会话的交互式 shell / 文件操作（I-09）；
  - O7 scope-16 §3.2 四条逃逸路径关闭。
- 不覆盖：I-06 的 4 道护栏本身（归 I-06 的设计，这里只保证与之一致）；I-63 的插件环境变量隔离（同一派生入口可承载，规则归 I-63）；I-08/I-09 的 `ExtensionRuntimeSnapshot` 直推与 Scope 14 Phase 2 的 `@codepuppy/engine-host` 合包（本设计不依赖它们落地，见 §6）。

## 2. 地面真相

- **P-01 今天的围栏装在引擎进程自己身上。** `sidecar.ts:205` `start()` 第一句 `installProcessFence` → `process-fence-apply.ts:86` `applyProcessFence` 在本进程 `sandbox_init`，不可撤销；引擎派生的一切经继承受围栏（`process-fence-profile.ts:1-5`；`docs/architecture/2026-09-09-req159-process-fence.md` §1 五条派生原语实测）。（读）
- **P-02 嵌套 Seatbelt 只在策略逐字相同时放行。** `process-fence-profile.ts:15-19`：否则 `sandbox_apply: Operation not permitted`。⇒ 受围栏的进程**派生不出**无围栏子进程，也给不了子进程另一份策略。方案 B 要求的「无沙盒档的 shell 原生执行」因此只能由一个**本身不受围栏**的进程派生。（读）
- **P-03 档位的载体是每条消息的 agent。** `shared/permission-tier.ts:1-9`：`PermMode = "allow" | "ask" | "readonly"`，allow 不带 agent（落到 build）；`composer-state.ts:33,36` 默认 allow；档位不落盘，从最后一条用户消息恢复（`composer-state.ts:214`）。（读）
- **P-04 引擎执行工具只有一个入口，且带会话与 agent。** `core/src/tool.ts:136-160` `executeTool` 的 `context.sessionID` / `context.agent`；该文件已是 L3 接管（ADR-050，`north-star-guard.sh:141`）。（读）
- **P-05 Environment 是文件与派生的上游接缝，但按 Location 绑定、不认会话。** `core/src/environment/environment.ts:18-34` 只在「远端工作区驱动 / `makeLocalDriver(spawner)`」之间选；`Driver = { spawner, overrides }`（`driver.ts:4-8`）；本地文件操作是裸 `node:fs`（`local.ts:8-13`：「Nothing above the environment seam touches node:fs」）；无 overrides 时由派生脚本实现文件操作，要求 GNU coreutils，macOS 不可用（`exec-defaults.ts:8-14`）。`environment.ts` **不在**接管清单里。（读）
- **P-06 shell 工具的派生跑在另一个 fiber 上，调用方的上下文到不了。** `core/src/shell.ts:151` `runFork = Effect.runForkWith(context)`（层建立时捕获的上下文），`:359-365` 在该 fork 里 `environment.spawner.spawn`；`create.before` 钩子的入参没有会话（`plugin/src/effect/shell.ts:15-21`）；工具只在 `metadata.sessionID` 与钩子之后的回调里带会话（`tool/plugin/shell.ts:190-205`）。`shell.ts` 与 `plugin/src/effect/shell.ts` 已是 L3（`north-star-guard.sh:130-131`）。（读）
- **P-07 本地 MCP 走 Environment 派生，在 Location 作用域。** `core/src/mcp/stdio.ts:103`。（读）
- **P-08 大量派生不经 Environment。** `AppProcess` 使用者：`core/src/{project,worktree,integration,git,config,formatter}.ts`、插件 vcs、`ext/src/plugin-package-process.ts:20-30,56-62`（hook / `CLAUDE_ENV_FILE` / monitor，私有 `ManagedRuntime(AppProcess.node)` + `extendEnv: true`）、`ext/src/plugin-package-language.ts:121,329`（插件 LSP，同形）；`node-pty`（`core/src/pty/pty.node.ts:12-13`）；ripgrep 二进制。今天它们全靠继承受围栏。（读）
- **P-09 进程内 JS 插件在引擎进程里执行。** `ext/src/plugin-fanout.ts:193-201`（审计坐标）；I-06 已批选 B：标「宿主代码 · 无沙盒」+ 独立风险确认 + 仓库内默认禁用 + 自动化不装载 + 熔断。（读意图）
- **P-10 运行期放行（X1）发给引擎进程的 pid。** `server.ts:950-980` 主进程 `issueFileExtensionToProcess(…, child.pid)`，`sidecar.ts:185` 消费。（读）已在跑的子进程拿不到之后签发的扩展。（推）
- **P-11 出网。** 引擎进程环境带 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY` 指向主进程内的策略代理（`sidecar-env.ts:255-276`）；进程内 fetch 经 `setGlobalProxyFromEnv`（`sidecar.ts:228,361`）；profile 的 N1/N4 由内核强制子进程（以及今天的引擎进程本身）只能连代理。（读）
- **P-12 自动化会话由主进程建、主进程登记。** `automation-scheduler.ts:254-291`（`unattendedRuns.register(sessionID, …)`），agent 只取自动化 agent（`automation-types.ts:109-111`）。（读）
- **P-13 已有「每个子进程各套一份 profile」的先例。** 市场 `source: command`：`plugin-command-fence.ts:9-14` + `renderCommandSourceProfile`（`process-fence-profile.ts:468`），经 `sandbox-exec`。（读）
- **P-14 Homebrew 在围栏外跑的通道。** `ext/src/plugin.ts:160-162` `delegatePackageManagerShell` → 主进程 `package-manager-execution.ts`（darwin）。（读）
- **P-15 Code Mode 是自写解释器。** `packages/codemode/src/interpreter`，没有宿主原语；对宿主的效果只经注册工具。（读）嵌套的工具调用走 `executeTool`。（推）
- **P-16 非 darwin 没有围栏。** `sidecar.ts:308-311` 如实告警后不装。（读）

**待验（承重，冻结前由切片 S0 给出证据）：**

| 编号 | 问题 | 为什么承重 | 停止条件 |
| --- | --- | --- | --- |
| U-1 | 每次派生经 `sandbox-exec -f` 重新编译 profile 的开销 | 默认档的每条命令、每个 MCP/LSP 启动都付这笔 | 测 p50/p95；可感知时改用原生跳板（同一份 profile 字节，契约不变，§4.6） |
| U-2 | 受围栏文件工作进程处理读 / 写 / 列目录序列的开销 | 默认档的每次文件工具调用都付这笔 | 对真实编辑回合（读→改→写）测往返；只影响实现选择，不影响契约 |
| U-3 | 在 Electron utilityProcess（Node 24）里，模块级改写 `node:child_process` + `syncBuiltinESMExports()` + `registerHooks` 包住 `node-pty`，是否覆盖引擎与 ext 的全部派生 | 这是「默认受围栏」的唯一保证 | 照 REQ-159 §6.2 的五条原语各派生一次，全部落在围栏里；反向臂去掉地板后全部落在围栏外 |
| U-4 | 子会话（subagent）怎样查到根会话 | §4.3 的根会话档位判定要它 | 映射到一个可调用符号；映射不到则 `BLOCKED: design — §4.3` |

## 4. 接口契约

### 4.1 档位（既有权威：`ui-mac/src/shared/permission-tier.ts`）

```ts
export type PermMode = "auto" | "ask" | "readonly" | "unsandboxed"   // "allow" 改名 "auto"：值不落盘（P-03），无迁移
export const READONLY_AGENT = "codepuppy-readonly"
export const ASK_AGENT = "codepuppy-ask"
export const UNSANDBOXED_AGENT = "codepuppy-unsandboxed"
export const PERM_AGENT: Record<PermMode, string | null> = {
  auto: null,                       // 落到 build，行为与今天的「全部批准」逐字节相同
  ask: ASK_AGENT,
  readonly: READONLY_AGENT,
  unsandboxed: UNSANDBOXED_AGENT,
}
export const DEFAULT_PERM: PermMode = "auto"
export const PERM_MODES: readonly PermMode[] = ["auto", "unsandboxed", "ask", "readonly"]  // 顺序与文案归规格
```

档位与 agent 一一对应；引擎侧判定「这一回合是不是无沙盒」只看回合 agent 是否为 `UNSANDBOXED_AGENT`（§4.3），不新增第二条载体。

### 4.2 无沙盒 agent（既有权威：`codepuppy-config-injection.ts` 注入 `ASK_AGENT`/`READONLY_AGENT` 的同一处，`:362`、`:410`）

| 字段 | 值 | 依据 |
| --- | --- | --- |
| `mode` / `hidden` | `primary` / `true` | 同 ask/readonly（不进 agent 选择器） |
| 模型、提示词 | 与 build 相同 | 只有权限不同 |
| `permission` | build 默认集合之上：`external_directory: { "*": "allow" }`、`read: { "*": "allow" }`（去掉 `*.env` 询问） | O2「无审批拦截」 |
| `doom_loop` | 保持 `ask` | 它是失控循环保护，不是沙盒审批；去留归 I-70 |
| 第三方工具文档轴 | `tool-policy-default` 与 auto 相同（直接执行） | 与今天「全部批准下直接执行」一致 |
| 逃生开关 | 无 | 同 `ASK_AGENT`：agent 缺席 = 引擎具名报错（fail-closed），不静默回落 |

### 4.3 执行来源与围栏判定（新文件 `packages/schema/src/codepuppy-execution-trust.ts`，Code Puppy 自有）

```ts
/** 谁要派生进程或碰文件。只有 session-tool 一种来源可能被判为 unfenced —— 其余来源在类型上没有这条路。 */
export type ExecutionOrigin =
  | { readonly kind: "session-tool"; readonly sessionID: string; readonly agent: string; readonly callID: string }
  | {
      readonly kind: "extension"
      readonly packageId: string
      readonly role: "hook" | "monitor" | "language-server" | "mcp" | "session-environment" | "command-source"
    }
  | { readonly kind: "location"; readonly role: "mcp" | "language-server" | "formatter" | "vcs" | "terminal" | "search" | "engine" }

export type FenceDecision =
  | { readonly fenced: true; readonly reason: "origin" | "tier" | "not-authorized" | "no-scope" }
  | { readonly fenced: false; readonly rootSessionID: string; readonly callID: string }
```

判定规则（单一实现，住在 ext policy，与工具策略同一所有者）：

1. 来源不是 `session-tool` ⇒ `fenced: origin`。
2. 找根会话：`sessionID` 沿父会话链到根（U-4）；根会话当前回合的 agent 不是 `UNSANDBOXED_AGENT` ⇒ `fenced: tier`。子会话（subagent、委派、Code Mode 嵌套调用）继承根会话回合的档位。
3. 向主进程请求解除（§4.8）；主进程不确认 ⇒ `fenced: not-authorized`。
4. 否则 `fenced: false`。

没有执行来源的派生（地板兜住的一切，§4.6）恒为 `fenced: no-scope`。

### 4.4 执行作用域（新文件 `packages/core/src/codepuppy-execution-scope.ts`；扩展既有接管 `core/src/tool.ts`、`core/src/shell.ts`）

```ts
import { Context } from "effect"
export interface ExecutionScopeValue { readonly sessionID: string; readonly agent: string; readonly callID: string }
/** 默认 undefined：没有作用域的执行 = 不是某次工具调用 = 受围栏。 */
export const ExecutionScope = Context.Reference<ExecutionScopeValue | undefined>("@codepuppy/ExecutionScope", { defaultValue: () => undefined })
```

- `tool.ts` `executeTool`：在 `execute(tool, input, context)` 外层提供 `{ sessionID: context.sessionID, agent: context.agent, callID: context.id }`。只包工具体，不包 `execute.before/after` 钩子（钩子里派生的东西本来就该受围栏）。
- `shell.ts` `create`：在调用方 fiber 读出 `ExecutionScope`，在 `runFork` 的派生 fiber 内重新提供（P-06 证明不这样做作用域会丢）。后台 shell 同理，作用域在 `create` 那一刻定格。
- 不用 AsyncLocalStorage：Effect 的调度器不保证 ALS 透传（推），而 `Context.Reference` 在 Effect 内天然沿 fiber 传递。

### 4.5 执行生命周期宿主（新模块，ui-mac sidecar 发布；发布形状同 `publishConnectorLaunchHost`，`sidecar.ts:217`）

```ts
export interface SubprocessSpec {
  readonly command: string
  readonly args: readonly string[]
  readonly cwd: string
  readonly env: Readonly<Record<string, string | undefined>>   // 显式环境；extendEnv 规则归 I-63，不在此定
  readonly stdin?: "pipe" | "ignore"
  readonly detached?: boolean
}

export interface ExecutionLifecycleHost {
  /** I-09 的唯一派生入口：第三方扩展、Location 共享进程、会话工具都从这里派生。 */
  readonly spawnSubprocess: (spec: SubprocessSpec, origin: ExecutionOrigin) => Effect.Effect<ChildProcessHandle, ExecutionError, Scope.Scope>
  /** 按来源给出文件操作实现：受围栏 = 文件工作进程；不受围栏 = 本进程 makeLocalDriver 的同一份实现。 */
  readonly files: (origin: ExecutionOrigin | undefined) => Effect.Effect<FilesImpl, ExecutionError>
  /** 当前生效的围栏判定（只读，供诊断与审批卡文案）。 */
  readonly decide: (origin: ExecutionOrigin | undefined) => Effect.Effect<FenceDecision>
}

export class ExecutionError extends Schema.TaggedError<ExecutionError>()("ExecutionError", {
  reason: Schema.Literal("fence-unavailable", "file-worker-failed", "spawn-failed"),
  detail: Schema.String,          // 不含令牌、不含 profile 正文
}) {}
```

- `spawnSubprocess` 对 `fenced: false` 的唯一额外动作：向环境写一枚一次性派生凭证（§4.6），并去掉 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY` 及其小写形式（`sidecar-env.ts:274-276` 写入的那几个键），实现 O2「不走出网代理围栏」。`NO_PROXY` 保留。
- 对 `fenced: true` 不做任何包装 —— 包装由地板统一做（§4.6），宿主不第二次实现。
- 宿主未发布（上游测试、非 Code Puppy 宿主）时，所有消费者退回上游原行为。

### 4.6 派生地板（引擎进程，`import("virtual:opencode-server")` 之前装好；darwin）

**不变量：引擎进程派生的每一个子进程，要么持有一枚由宿主为它签发、尚未用过、与本次 `command`+`args` 绑定的派生凭证，要么在当前围栏 profile 下执行。没有第三种结果。**

- 覆盖面：`node:child_process` 的 `spawn`、`spawnSync`、`execFile`、`execFileSync`、`exec`、`execSync`、`fork`（`fork` 内部调用模块私有的 spawn，要单独改写），改写后 `syncBuiltinESMExports()`；`@lydell/node-pty` 的 `spawn` 经 `sidecar.ts:3` 已有的 `registerHooks` 在装载时包住（U-3）。
- 包装形状：`/usr/bin/sandbox-exec -f <profile 文件> <原 command> <原 args…>`；profile 文件 = 当前修订的字节，按 sha256 落在引擎 scratch 目录（W3 之下）。U-1 测出可感知开销时改为原生跳板（`codepuppy-fence` addon 的 `apply` + `execve`），profile 字节与本不变量不变。
- 派生凭证：环境变量 `CODEPUPPY_EXEC_GRANT`，256 位随机，只存在引擎进程内存的一张表里，绑定 `{ command, argsHash, rootSessionID, callID }`，地板命中即删除并从子进程环境里剥掉；不匹配、已用、过期一律按受围栏执行（不报错、不放行），并记一行不含凭证值的日志。
- 启动自证搬到地板：装好之后、import 引擎之前，经地板派生两个探针子进程（集合外写不进、集合内写得进），沿用 `process-fence-apply.ts` 的四种失败与原文；任何一步失败 = 本代引擎不起（与今天 AC4 同语义）。`applyProcessFence` 不再对引擎进程自己调用。
- 地板装不上（模块钩子注册失败、`sandbox-exec` 不在）= 本代引擎不起，不降级。

### 4.7 围栏 profile 修订（主进程 → 引擎进程）

```ts
// 既有：StartCommand.fence = { profile, addonPath }（sidecar.ts:104），profile 由 main 渲染并试编译（process-fence-plan.ts planProcessFence）。
// 新增：运行期放行改为推送修订，不再给引擎进程签发 X1 扩展。
type FenceRevisionCommand = { type: "fence-revision"; revision: number; profile: string }   // revision 单调递增
type FenceRevisionAck = { type: "fence-revision-ack"; revision: number } | { type: "fence-revision-failed"; revision: number; detail: string }
```

- 修订 = 用同一个计划器把本代已放行目录作为 W1 之后的 `(subpath …)` 重新渲染、试编译（`trimUntilCompiles`）。字节墙丢尾时该次放行判失败，走今天放行失败的那条路（卡片如实说没生效），上一份修订继续有效。
- 新派生用最新修订；已在跑的子进程不变（与今天扩展的覆盖面相同，P-10）。
- 文件工作进程（§4.9）收到修订后，下一次文件操作前换成新修订的工作进程；进行中的那次在旧进程上做完。
- `server.ts:950-980` 的 X1 签发与 `sidecar.ts:183-191` 的 `grant-write` 消费在 darwin 上随之退役（同一变更内，§5 A1）。写入探针（`write-probe`）改在文件工作进程里跑。

### 4.8 解除围栏的授权（渲染进程 → 主进程 → 引擎进程）

```ts
// renderer → main（invoke，带确认）：每次提交消息之前，先登记这条消息的档位。
type ExecutionTierDeclare = { rootSessionID: string; tier: PermMode }
// sidecar → main：宿主判定到第 3 步时请求。
type UnfenceRequest = { type: "unfence-request"; id: string; rootSessionID: string; sessionID: string; callID: string }
type UnfenceReply = { type: "unfence-reply"; id: string; granted: boolean; reason?: "tier" | "automation" | "unknown-session" }
```

- 主进程只在内存里保存「每个根会话最近一次提交的档位」，应用重启清空，不落盘。
- 主进程同意的唯一条件：该根会话最近一次登记是 `unsandboxed`，**且**它不在自动化登记表里（`automation-scheduler.ts:291` 的 `unattendedRuns`）。O5 由主进程这条硬判兑现，不依赖引擎进程的自述。
- 一次同意对该 `callID` 的生命周期有效（同一次工具调用里的多次文件操作不重复往返）；之后同一根会话登记了别的档位，主进程推 `{ type: "unfence-revoke", rootSessionID }`，宿主立刻停止为该根会话签发新凭证。已在跑的无围栏进程不会被套回围栏（做不到），这一点归规格说明。
- 渲染进程要等登记确认后再把消息发给引擎，否则首个命令可能先于登记到达而被判为受围栏。
- 为什么要主进程这一道：引擎进程在方案 B 下不受围栏，进程内代码（含 I-06 的进程内插件）都能直接调宿主；有了主进程这道，任何进程内代码最多只能在**用户已经亲手选了无沙盒**的会话里拿到无围栏执行。

### 4.9 Environment 驱动分派（新 L3：`packages/core/src/environment/environment.ts`）

```ts
// 接管后的唯一改动：本地分支（无 workspaceID）不再直接用 makeLocalDriver(spawner)，而是：
//   宿主已发布 ⇒ files / spawner 在每次调用时读 ExecutionScope，交给宿主按来源分派；
//   宿主未发布 ⇒ 原样 makeLocalDriver(spawner)（上游行为）。
// 远端工作区分支（location.workspaceID）一字不改。
```

- 分派表：作用域判为 `fenced: false` ⇒ 本进程 `makeLocalDriver` 的文件实现 + 带凭证的派生；其余 ⇒ 受围栏文件工作进程 + 不带凭证的派生（地板包装）。
- 受围栏文件工作进程：经地板派生（受当前修订约束），在进程里执行与 `core/src/environment/local.ts` 同一份 `FilesImpl` 实现，标准输入输出上帧化传字节；每代引擎一个、按修订替换；崩溃时对当前操作重启一次，再失败返回 `Failed`（`files.ts` 既有错误）。内置读 / 写 / 改 / 补丁 / 列目录在 Auto、请求审批、只读三档因此仍由内核判定，凭据存放点（C1）与受保护配置（CF）在这三档照旧拒读拒写。
- 为什么不在引擎代码里写路径判定：`process-fence-profile.ts:37-45` 记录了 U2 裁决 §5.2 的实测（subpath 按段匹配、解析软链、随卷大小写），字符串谓词在三处说谎；`SPEC-stored-credentials-fence` 要求硬链、firmlink、`/.vol`、克隆等变体都失败。让同一个内核做判定是唯一不写别人文法替身的做法。

### 4.10 第三方扩展与 Location 共享进程的派生（I-09，关闭四条逃逸）

| 逃逸（scope-16 §3.2） | 改动 | 关闭依据 |
| --- | --- | --- |
| ① `plugin-package-process.ts` hook / `CLAUDE_ENV_FILE` / monitor | 改调 `spawnSubprocess(spec, { kind: "extension", role: "hook" \| "monitor" \| "session-environment" })` | 来源类型没有 unfenced 分支；即使漏改，地板也按受围栏执行 |
| ② `plugin-package-language.ts` 插件 LSP | 改调 `spawnSubprocess(…, { kind: "extension", role: "language-server" })` | 同上 |
| ③ `plugin-fanout.ts` 进程内 JS 插件 | 不在本设计内搬出进程。它们派生的子进程经地板受围栏；拿无围栏执行要过 §4.8；进程内的文件与网络操作不受内核约束 —— 与 I-06 已批的「宿主代码 · 无沙盒」标示一致 | I-06 的 4 道护栏 + 本设计的地板与主进程授权 |
| ④ Location 共享的本地 MCP / LSP / `always` monitor | 本地 MCP 经 Environment 派生、无作用域；其余经宿主 `kind: "location"` | 无作用域 = `no-scope` 受围栏；同一实例被 Auto 与无沙盒会话共用时恒受围栏，正是 O6 要的结果 |

用户在设置里自配的本地 MCP、随包的第一方连接器（Office、文档运行时）同样按 `location`/`extension` 受围栏 —— 无沙盒只作用于会话的交互式 shell 与文件操作。

### 4.11 其它消费点

- **Homebrew 通道（P-14）**：只对受围栏的会话 shell 生效；作用域判为不受围栏时不委派，`brew` 在无围栏 shell 里原生执行。
- **应用内终端面板（PTY）**：来源 `location/terminal`，四档都受围栏，与今天相同。终端不属于某个会话的回合，档位到不了它；规格需写明。
- **进程内联网工具（webfetch / websearch）**：仍在引擎进程里经全局代理（P-11），四档都受代理策略；无沙盒档打开的是「它跑的命令」的直连，不是这两个工具。规格需写明。
- **输出遮盖（O4）**：无围栏 shell 的输出仍经 `shell.ts` 的 capture 钩子（ADR-050 SC-01）；无围栏读文件的结果仍经 ext 的 `tool.execute.after` 遮盖（I-57）。两者都在引擎进程里，不受派生方式影响。
- **自动化（O5）**：调度器只用自动化 agent；主进程拒绝为自动化会话解除围栏（§4.8）；自动化配置若出现无沙盒档值，读取时按无效任务拒绝并说明（自动化真源由主进程读，`automation-types.ts`）。

### 4.12 平台

| 平台 | 受围栏 | 不受围栏 | 差别 |
| --- | --- | --- | --- |
| macOS | 地板 + `sandbox-exec`（或原生跳板），文件工作进程 | 本进程直接派生 / 直接读写 | 内核围栏 + 出网代理 |
| Windows | 无 OS 围栏（今天即如此，P-16），本进程直接派生；带代理环境变量 | 本进程直接派生；去掉代理环境变量 | 只有出网代理变量与 agent 规则不同；文件工作进程不启用 |

Windows 上「自动」不得宣称有沙盒（规格文案事项）。将来有 Windows 进程沙盒时，它是地板的另一个平台实现（ADR-026 平台接缝），契约不变；本设计不预建。

### 4.13 能力映射（冻结前须全部为「已映射」或「已决定的上报」）

| 依赖的能力 | 符号 / 落点 | 状态 |
| --- | --- | --- |
| 工具调用时的会话与 agent | `core/src/tool.ts:136-160` `executeTool` | 已映射（既有接管内扩展） |
| fiber 局部引用 | effect `Context.Reference` | 已映射 |
| shell 派生 fiber 重新提供作用域 | `core/src/shell.ts:151,359-365` | 已映射（既有接管内扩展） |
| Environment 分派 | `core/src/environment/environment.ts:18-34` | **上报：新 L3，待 owner** |
| 文件实现复用 | `core/src/environment/local.ts` `makeLocalDriver` | 已映射 |
| 地板的模块钩子 | `sidecar.ts:3` `registerHooks`；`node:module` `syncBuiltinESMExports` | 已映射；覆盖面待 U-3 |
| profile 渲染与试编译 | `process-fence-profile.ts:399` `renderProcessFenceProfile`；`process-fence-plan.ts:498` `planProcessFence`；`trimUntilCompiles` | 已映射 |
| 已放行目录进修订 | 计划器入参扩展（ui-mac 自有代码） | 已决定（无需 owner） |
| 宿主发布形状 | `publishConnectorLaunchHost`（`sidecar.ts:217`） | 已映射（同形新模块） |
| 主进程的档位登记与授权 | 新 IPC（ui-mac 自有） | 已决定 |
| 自动化会话登记 | `automation-scheduler.ts:291` `unattendedRuns` | 已映射 |
| 子会话 → 根会话 | — | **未映射（U-4）** |
| 无沙盒 agent 注入 | `codepuppy-config-injection.ts:362,410` 同形 | 已映射 |
| 代理环境变量键 | `sidecar-env.ts:274-276` | 已映射 |

## 5. 数据与失败

不涉及持久数据：档位不落盘（P-03），主进程登记只在内存，profile 修订只在内存与 scratch 目录。现有用户升级后，旧消息的 agent 为空 ⇒ 恢复为「自动」，行为与今天的「全部批准」逐字节相同，无迁移。

| # | 失败 / 窗口 | 处理 |
| --- | --- | --- |
| F1 | 地板装不上、`sandbox-exec` 不在、启动探针任一失败 | 本代引擎不起，原因经既有 error IPC 报给 main（同今天 AC4） |
| F2 | profile 修订试编译失败（字节墙） | 该次放行判失败，沿用今天放行失败的卡片路径；上一份修订继续有效 |
| F3 | 派生凭证不匹配 / 已用 / 过期 | 按受围栏执行，记日志（不含凭证值），不报错 |
| F4 | 主进程不回复 / 回复拒绝 | 按受围栏执行；拒绝原因记日志。命令若因此写不进，会走既有的「被围栏拦下」说明与 BR-11 卡片 |
| F5 | 回合中途用户在同一会话提交了别的档位 | 主进程推撤销；新操作按受围栏；已在跑的无围栏进程跑完为止 |
| F6 | 文件工作进程崩溃 | 当前操作重启一次后重试，再失败返回 `Failed` |
| F7 | 修订替换与文件操作并发 | 进行中的操作在旧工作进程完成，下一次用新的 |
| F8 | 自动化会话请求解除 | 主进程拒绝（`automation`）；记为缺陷日志 |
| F9 | 进程内第三方 JS 绕过地板（`process.binding`、原生模块、FFI） | 不封堵：它本就是 I-06 标示的「宿主代码 · 无沙盒」；残余如实登记 |
| F10 | 引擎进程退出时还有无围栏子进程 | 沿用今天的作用域终结与进程组清理（`shell.ts` `detached` + `forceKillAfter`） |

**落地原子性（决定，不是顺序计划）：**

- A1 「引擎进程不再给自己套围栏」与「地板 + 启动自证 + 受围栏文件工作进程 + 修订推送 + X1 退役」必须同一个变更落地；中间不允许存在「引擎进程不受围栏、子进程也没包」的提交（与 REQ-138/REQ-159「同一次变更拆装」同一条规矩，`process-fence-profile.ts:15-19`）。
- A2 无沙盒档在界面上可选，晚于或同于 A1 与 §4.8 授权链路；界面不得先于执行链路暴露。
- A3 改名（全部批准 → 自动）是纯文案与枚举值，可以独立先落，但须在规格批准之后。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| 档位枚举、无沙盒 agent 名 | `ui-mac/src/shared/permission-tier.ts` | — | 同文件 |
| 无沙盒 agent 注入 | `ui-mac/src/main/codepuppy-config-injection.ts` | permission-tier | `:362`、`:410` 的 ask/readonly 注入 |
| 执行来源与判定类型 | `schema/src/codepuppy-execution-trust.ts`（新） | — | schema 的 `codepuppy-*` 自有文件约定（ADR-043） |
| 执行作用域引用 | `core/src/codepuppy-execution-scope.ts`（新，自有） | effect | — |
| `executeTool` 提供作用域 | `core/src/tool.ts`（既有 L3，ADR-050） | 作用域引用 | 同文件既有 `codepuppy(...)` 块 |
| shell 派生 fiber 重新提供 | `core/src/shell.ts`（既有 L3） | 作用域引用 | 同上 |
| Environment 分派 | `core/src/environment/environment.ts`（**新 L3**） | 作用域引用、宿主 | `makeLocalDriver` |
| 围栏判定（四步） | `ext/src/policy/` | schema 类型、宿主 | 工具策略同一所有者（gate.ts 已持有 session/agent） |
| 宿主、地板、文件工作进程 | `ui-mac/src/main/` sidecar 侧新模块 | profile、addon | `process-fence-apply.ts` 的自证与失败原文；`renderProcessFenceProfile` |
| 修订推送、授权、撤销 | `ui-mac/src/main/server.ts` 与 sidecar 消息 | 计划器 | `codepuppy-sidecar-messages.ts` 的消息形状 |
| 档位登记 | renderer 提交路径 → main | — | `composer-state.ts` 提交点 |
| 扩展派生改道 | `ext/src/plugin-package-{process,language}.ts` | 宿主 | — |

- **上游接管（ADR-029 / ADR-048）**：`environment.ts` 是新的 L3 —— Environment 是唯一同时握着「文件实现」与「派生器」、又被所有内置文件工具使用的点（P-05），插件钩子到不了它；不接管它就只能在每个内置文件工具里加判定（多份接管，且必然写路径替身）。`tool.ts`、`shell.ts` 是既有接管内扩展。三处都在同一变更里登记 `north-star-guard.sh` 的 `UPSTREAM_EXCLUDES`（仅新文件一行）与权威登记册（新条目 `execution-fence-scope`：机制 = 本设计 §4.4/§4.6/§4.9，证明 = 五原语地板测试 + 文件工作进程拒读 C1 + 撤掉地板的反向臂）。随实现提交一份 ADR（暂编 ADR-051）记录：接管理由、威胁边界的移动、回退方式。
- **威胁边界的移动（方案 B 的本质代价，如实写进 ADR）**：今天内核边界是「引擎进程」；方案 B 后内核边界是「由模型驱动的执行单元」—— 子进程与受围栏文件工作进程。引擎进程内的代码（上游引擎、ext、进程内第三方 JS）不再受内核约束：凭据存放点与受保护配置对进程内代码只靠「它不去读写」，出网对进程内代码只靠全局代理约定。由模型驱动的路径（shell、文件工具、MCP、扩展子进程）在 Auto / 请求审批 / 只读三档仍由内核判定。这正是 U-50 选定的「引擎主进程本身不全局套 Seatbelt」。
- **安全面不变量**：①除 `session-tool` 外没有任何来源能被判为不受围栏（类型保证）；②地板对没有有效凭证的派生恒包围栏（运行期保证，U-3 证明）；③不受围栏需要主进程对「用户最近一次亲手选的档位」的确认，自动化会话恒被拒；④受围栏三档的内置文件操作由内核判定；⑤输出遮盖与凭据保管不依赖派生方式。
- **Scope 14 Phase 2 的关系**：`ExecutionLifecycleHost` 就是 Phase 2 的同名 SPI 的第一个实现；Phase 2 合包时它从 ui-mac sidecar 模块搬进 `@codepuppy/engine-host`，契约不变。本设计不等 Phase 2。
- **架构约束**：不新增 `experimental.*` 依赖；前后端只走 SDK（档位登记是 renderer→main IPC，不是引擎接口）；平台差异只在 §4.12 的平台实现里（ADR-026）。
- **被否决的替代**：
  - *引擎围栏不动、把无沙盒操作抬到围栏外的执行进程*：改动小、默认受围栏，但 P-02 决定了受围栏进程的子进程永远只能用同一份策略 —— 每个子进程各自的策略（会话级放行、按会话归因出网）从此不可能，而那正是方案 B 被选中的理由之一；且 owner 已在 U-50 选定沙盒下沉。
  - *方案 A（进出无沙盒重建引擎）*：U-50 已否。
  - *内置文件工具在引擎代码里做路径判定*：见 §4.9，字符串谓词与内核判定在三处不一致，且过不了凭据存放点的变体用例。
  - *只在 Environment 的派生器里加包装、不装地板*：P-08 列出的派生点大半不经 Environment，任何遗漏都是静默的无围栏执行。
  - *用 AsyncLocalStorage 传档位*：Effect 调度器不保证透传，丢了就是静默失效。

## 8. 拆分决定

不适用。全部产出在 alpha-code；规格在本仓 `docs/specs/`，意图在 alpha-work，均为既有所有权。

## 9. 回滚

不涉及数据迁移，档位不落盘，主进程登记只在内存。回退 = 撤回 §5 A1 那个变更（引擎进程恢复自套围栏，X1 签发恢复），无数据后果；无兼容期、无旧行为保留。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| R1 按字面实现方案 B：引擎进程不再自套围栏，围栏下沉到每个子进程 | U-50 owner 原话「方案 B：沙盒下沉到子进程（会话级零重启切换）选择方案b」；P-02 证明围栏外执行进程那条路会永久排除每个子进程各自的策略 |
| R2 「默认受围栏」靠引擎进程内的派生地板，而不是逐个改派生点 | P-08：派生点散在上游与 ext 多处；地板 + 一次性凭证让遗漏只会多套围栏，不会少套 |
| R3 受围栏三档的内置文件操作交给受围栏文件工作进程，不写路径判定 | P-05、`process-fence-profile.ts:37-45`、SPEC-stored-credentials-fence 的变体用例；owner 意图文字「在引擎代码层按会话档位守路径边界」的结果由内核判定兑现，界面无差别 |
| R4 档位载体只用每条消息的 agent，新增 `codepuppy-unsandboxed` | P-03；ADR-036 每条消息带 agent |
| R5 子会话继承根会话回合的档位 | 委派与子任务是同一用户会话的一部分；判定依赖 U-4 |
| R6 解除围栏需主进程确认「用户最近一次亲手选的档位」，自动化会话恒拒 | P-12；方案 B 下引擎进程内代码不受内核约束，必须有进程外的确认点 |
| R7 运行期放行从「给引擎进程签扩展」改为「推送 profile 修订」 | P-10；引擎进程不再受围栏后扩展签给它没有意义；修订让新派生直接带上放行目录 |
| R8 第三方扩展与 Location 共享进程在类型上只能受围栏 | I-09 原文「强制第三方扩展子进程在任意会话档位下始终运行在沙盒内」 |
| R9 无沙盒 agent 去掉 `external_directory` 与 `*.env` 询问，保留 `doom_loop` | O2；doom_loop 归 I-70（pending） |
| R10 无沙盒只去掉它所跑命令的代理环境变量；进程内 webfetch / websearch 与终端面板维持现状 | P-11；进程内工具的逐次直连需要改上游工具文件，不在 AC；终端不属于会话回合 |
| R11 Windows 不新增沙盒实现，只区分代理变量与 agent 规则 | P-16；ADR-026 |

**留给 owner / 编排的事（不得作为已批记录）：**

1. **BLOCKED — 规格**：I-71 尚无规格；冻结前需 `delivery-spec` 立规格并同批改写 §1 列出的六份已批规格（档位名、各档边界、「引擎进程被内核拒绝」类 AC 改为「执行单元被内核拒绝」）。
2. **BLOCKED — 新上游接管**：`packages/core/src/environment/environment.ts` 新 L3 需 owner 批准（ADR-029 §3 / ADR-048），连同 ADR-051。
3. **待验 U-1..U-4**：S0 证据齐之前不冻结；U-4 映射不到即 `BLOCKED: design — §4.3`。

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| 无沙盒会话能写 Code Puppy 的受保护配置（如工具策略目录），从而改变之后 Auto 自动化的行为 | 跨档位的持久影响；owner 定义的无沙盒档只保留凭据保管与遮盖 | 拦它是新增限制，按原则 1 只能回到意图（建议作为 INT-safety 的 pending 项） | owner 对该 pending 项裁决 |
| 每个子进程带会话专属的出网代理凭证，解决 SPEC-tool-network-egress「分不清是谁发起」 | 方案 B 后可行（子进程各自派生） | 不在本次 AC | 出网归因再成为需求时 |
| 已放行目录按会话隔离（今天全局） | 方案 B 后可行 | 会改变 BR-08/BR-11 语义，须规格 | owner 要求会话级放行时 |
| Homebrew 围栏外通道并入地板（Auto 档仍需在围栏外跑 brew） | 意图提到「可淘汰 brew 围栏外特例通道」 | brew 自己套沙盒，受围栏进程里跑不了，地板解决不了这一点 | 有不经嵌套沙盒的 brew 执行办法时 |

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| （尚未送审） | — | — | — | — |
