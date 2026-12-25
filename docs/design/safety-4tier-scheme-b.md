---
id: DESIGN-safety-4tier-scheme-b
title: 四档权限与方案 B（沙盒下沉到子进程）技术设计
summary: 引擎进程不再给自己套 Seatbelt；改为在引擎进程里装一层「派生地板」，凡是从引擎进程派生的子进程默认以 `sandbox-exec -p <当前 profile>`（profile 只走参数，不落任何可写盘）套上与今天同一份引擎围栏；只有「全部批准（无沙盒）」会话里白名单内置交互工具（shell/read/write/edit/patch/glob/grep）的执行，经主进程确认后才不套。执行来源以调用级作用域显式传给这几个工具，跨过 Promise 插件包装时由不可伪造句柄恢复，其余工具与内部钩子一律清空。受围栏档的内置文件操作与引擎进程里一切按路径读写盘的 FSUtil 调用交给受围栏文件工作进程（内核判定，不写 TypeScript 路径替身）。第三方扩展子进程在类型上只能受围栏；无人值守自动化由主进程拒绝。新增一处上游接管（core environment.ts 的驱动分派），扩展三处既有接管（core tool.ts、core shell.ts、plugin promise/adapter.ts），新增一处构建期模块替换（FSUtil，L1）。
kind: tech-design
status: approved
spec: SPEC-safety-4tier-scheme-b
spec_version: 1
coverage:
  - {spec_version: 2, clauses: [BR-04], evidence: "§4.8 主进程拒绝自动化解除沙盒"}
  - {spec_version: 2, clauses: [BR-04], by: DESIGN-unattended-run-permissions, evidence: "自动化一律按自动档"}
  - {spec_version: 3, clauses: [BR-07, AC-10, AC-11, AC-12], evidence: "§4.15 步骤与许可分离，原生执行与权限 §4.1"}
review:
  rounds: 3
  reviewed_sha: "d9022f96febc30ed39d8adb6b2fe56d7bf39fa28"
  verdict: pass-with-notes
owners: [owner]
last_reviewed: 2026-12-25
---

# DESIGN-safety-4tier-scheme-b｜四档权限与方案 B 技术设计

> **当前增量（2026-12-25）**　按 v1 冻结，v2 保留。v3 的生命周期按 §4.15 解释 §4.3、§4.7、§4.8。下文“已登记”只证明通道与来源，不能单独证明本次调用仍有权解除围栏。

> **规格 v1 → v2 差量（2026-12-23 登记）**　差量：只改 BR-04 括注，存着只读档的自动化任务也按自动档执行。承接：[无人值守规格](../specs/unattended-run-permissions/spec.md)及其设计。实现：随 #2000。旧端场景：`unattended-run.engine.cases.ts`。其余条款不变。§1、§2、§10 的「草稿」「待批准」「不提前冻结」是 2026-11-30 当日状态，规格 v1、v2 已先后获批。本次只登记对应关系，没有重跑场景。
>
> **原生端**　共用边界、哪些条款仍有约束、还缺什么，见[原生执行与权限](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/execution-permissions.md)。下文 Electron 路径和行号是旧端实现证据。

只放决定：契约、落点、失败处理、裁决。文件清单、提交顺序与测试归实施方的 `plan.md`。§3、§7 已退役，编号不复用。

坐标约定：`A` = `origin/alpha@63fcac160c`（本设计的读码基线，R1 修订沿用同一基线）。「读」= 读码得出；「测」= 本次实跑；「推」= 推断，未验证（集中列在 §2 末尾的待验表）。§2 记录 2026-11-30 本机限定 S0 实测；未测的完整 profile、Electron 派生覆盖与文件工作进程性能仍列待验，不用最小命令实测替代。

## 1. 基线

- **Spec：[SPEC-safety-4tier-scheme-b v0（draft）](../specs/safety-4tier-scheme-b/spec.md)**：本次将 INT-safety I-71（U-49 四档、U-50 方案 B）落为草稿，与 `docs/design/2026-11-30-safety-4tier-selector/frame.html` 配套界面稿一并待 owner 批准；界面稿尚未提供。意图基线为 impharaon/alpha-work@`9fdabe4` 的 [INT-safety](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-safety.md) I-71，以及 INT-mcp-and-plugin-platform I-09（U-02）与 I-06（U-03）。
  - owner 2026-11-30「全部按照你的推荐。」已授权起草及同批六规格改写：child-process-write-fence v10、tool-network-egress v4、unattended-run-permissions v3、engine-config-fence v4、stored-credentials-fence v2、secrets-usable-not-visible v8。历史批准原话保留，新增四档规格仍是草稿。
  - 新增 environment.ts L3 及 tool.ts/shell.ts/adapter.ts 扩展已授权，登记于 [ADR-051](../../docs/decisions/ADR-051-scheme-b-subprocess-sandbox.md)；守卫与权威册随实现登记，本次不改生产代码。
  - AC-05 已选 (a)：新开终端与新启动连接器对新项目立即生效，已有终端或连接器需新开或重连；已有进程保持当前状态，不静默终止。
  - **冻结前置仍未齐（2026-11-30 当日，规格其后已批准）**：规格与 UX 待 owner 批准；§2 的最小命令 S0 已测，完整应用证据仍待验。因此当日仍登记为草稿，不得据本次登记提前冻结。
- **覆盖（草稿 AC 映射，待规格批准后作为冻结基线）**：
  - AC-01 / O1 现行「全部批准」改名「自动（Auto，带沙盒）」并为默认档；
  - AC-02 / O2 新增「全部批准（无沙盒）」：不套 OS 写入沙盒、不走出网代理围栏、无审批拦截；
  - AC-03 / O3 会话级零重启切换（U-50）；
  - AC-08 / O4 主进程保管凭据 + 工具输出密钥遮盖在四档都开着；
  - AC-07 / O5 无人值守自动化只跑 Auto；
  - AC-04～06 / O6 第三方扩展子进程在任何档位都受围栏，无沙盒只作用于用户会话的交互式 shell / 文件操作（I-09）；
  - O7 scope-16 §3.2 四条逃逸路径关闭。
- 不覆盖：I-06 的 4 道护栏本身（归 I-06 的设计，这里只保证与之一致）；I-63 的插件环境变量隔离（同一派生入口可承载，规则归 I-63）；I-08/I-09 的 `ExtensionRuntimeSnapshot` 直推与 Scope 14 Phase 2 的 `@codepuppy/engine-host` 合包（本设计不依赖它们落地，见 §6）。

## 2. 地面真相

- **P-01 今天的围栏装在引擎进程自己身上。** `sidecar.ts:205` `start()` 第一句 `installProcessFence`（定义 `sidecar.ts:308-315`）→ `process-fence-apply.ts:86` `applyProcessFence` 在本进程 `sandbox_init`，不可撤销；引擎派生的一切经继承受围栏（`process-fence-profile.ts:1-5`；`docs/architecture/2026-09-09-req159-process-fence.md` §1 五条派生原语实测）。（读）
- **P-02 嵌套 Seatbelt 只在策略逐字相同时放行。** `process-fence-profile.ts:15-19`：否则 `sandbox_apply: Operation not permitted`。⇒ 受围栏的进程**派生不出**无围栏子进程，也给不了子进程另一份策略。方案 B 要求的「无沙盒档的 shell 原生执行」因此只能由一个**本身不受围栏**的进程派生。（读）
- **P-03 档位的载体（R1 订正）。** 渲染端：`shared/permission-tier.ts:1-9` `PermMode = "allow" | "ask" | "readonly"`、`PERM_AGENT`、`tierAgent`；默认档与菜单顺序在 `renderer/codepuppy-ui/composer-state.ts:33,36`（不在 `permission-tier.ts`，R0 写错）；档位不落盘，从最后一条用户消息恢复（`composer-state.ts:214`）。**引擎端不是「每条消息的 agent」**：OpenCode 2 适配层在提交时立即改会话级字段 —— `engine-adapter/opencode2/routes.ts:130-147` `selectAgent` → `session.switchAgent`，然后才 `prompt`；会话忙时提交的消息被并进正在跑的这一轮（`schema/src/session-message.ts:291-296` Idle 注释：「every step since the previous marker belongs to one turn, including prompts steered in while it was busy」）。每个助手步骤自己记录它跑在哪个 agent 上（`session-message.ts:224` `Assistant.agent`）。（读）**档位值 `"allow"` 会落盘**：出网放行记录 `network-egress-passes.ts:16` 校验 `entry.tier !== "allow"`、`network-egress-wire.ts:40`。（读）
- **P-04 引擎执行工具只有一个入口，且带会话与 agent。** `core/src/tool.ts:148-161` `executeTool`（`:161` 调 `execute(tool, input, context)`），`context.sessionID` / `context.agent` / `context.messageID` / `context.id`（`tool.ts:165-172`）；该文件已是 L3 接管（ADR-050，`north-star-guard.sh:141`）。Code Mode 的嵌套调用经 `codemode/tool.ts:143-147` 回到同一条执行路径（`tool.ts:334` 注释「shared root boundary, including synthetic Code Mode」）。（读）
- **P-05 Environment 是文件与派生的上游接缝，按 Location 绑定、不认会话；但引擎进程里还有大量绕过它的读写盘（R1 订正）。** `core/src/environment/environment.ts:11-34` 只在「远端工作区驱动 / `makeLocalDriver(spawner)`」之间选；本地文件操作是裸 `node:fs`（`local.ts:8-13`），`ENOENT/ENOTDIR` 映射为 `NotFound`、其余为 `Failed{ path, cause }`（`local.ts:90,98`；错误类 `files.ts:17-29`）。`environment.ts` **不在**接管清单里。R0 把 `local.ts` 注释「Nothing above the environment seam touches node:fs」当成全引擎事实，**不成立**：`FSUtil.Service`（`util/src/fs-util.ts:33-50`，extends effect `FileSystem`）被 core 39 个文件使用（`grep -rln "FSUtil.Service" packages/core/src | wc -l` = 39；2026-11-30 复测 44 命中行 / 39 文件，见本节 S0），其中模型或仓库能左右路径的读：`tool/plugin/read.ts:132-149`（读文件后沿目录向上 `fs.up` 找 `AGENTS.md`）→ `session/instructions.ts:64-83`（`fs.readFileStringSafe` 读出全文，以 `SessionEvent.Synthetic` 进上下文，不经 `tool.execute.after`）；`config/variable.ts:65`（`{file:…}` 替换 `fs.readFileString`）；`session/prompt.ts:172-222`（附件 `readFileAttachment`）；`tool/plugin/skill.ts:58`（`Skill.prepare(fs, …)`）；`filesystem.ts:150-208`（文件面板读写）。ext 里 `plugin-package-language.ts:420,450` 直接 `readFileSync` 并把全文经 `textDocument/didOpen` 发给第三方 LSP 进程。另有 18 个 core 文件直接 import `node:fs`（`grep -rln 'from "node:fs"\|from "node:fs/promises"\|from "fs/promises"\|from "fs"' packages/core/src`）。（读）
- **P-06 shell 工具的派生跑在另一个 fiber 上，调用方的上下文到不了。** `core/src/shell.ts:150-151` `runFork = Effect.runForkWith(context)`（层建立时捕获的上下文），`:362-370` 在该 fork 里 `environment.spawner.spawn`（带 `forceKillAfter`）；`create.before` 钩子在 `:303` 于调用方 fiber 触发，`capture` 钩子在 `:334`；`create.before` 入参没有会话（`plugin/src/effect/shell.ts:15-21`）。`shell.ts` 与 `plugin/src/effect/shell.ts` 已是 L3（`north-star-guard.sh:130-131`）。（读）
- **P-07 本地 MCP 走 Environment 派生，在 Location 作用域；池化连接另起驱动。** `core/src/mcp/stdio.ts:103`；断线重连在当前 fiber 里 `stop`/`start`（`mcp/connection.ts:161-178`，准备步骤 `:255-268`）；池化 MCP 直接 `Environment.makeLocalDriver(yield* ChildProcessSpawner)`，**绕过** `Environment.Service`（`mcp/pool.ts:113-114`）。（读）
- **P-08 大量派生不经 Environment。** `AppProcess` 使用者：`core/src/{project,worktree,integration,git,config,formatter}.ts`、插件 vcs、`ext/src/plugin-package-process.ts:20-30,56-62`（hook / `CLAUDE_ENV_FILE` / monitor，私有 `ManagedRuntime(AppProcess.node)` + `extendEnv: true`，参数里的密钥值包成 `Redacted`，`:59`）、`ext/src/plugin-package-language.ts:121,329-333`（插件 LSP，同形，流式 `stdin`）；`node-pty`；ripgrep 走 `environment.spawner`（`core/src/ripgrep.ts:121`）。今天它们全靠继承受围栏。（读）
- **P-09 进程内 JS 插件在引擎进程里执行。** `ext/src/plugin-fanout.ts:193-201`（审计坐标）；I-06 已批选 B：标「宿主代码 · 无沙盒」+ 独立风险确认 + 仓库内默认禁用 + 自动化不装载 + 熔断。（读意图）
- **P-10 运行期放行（X1）发给引擎进程的 pid，并作用于它已经在跑的子进程（R1 订正）。** `server.ts:962` 主进程 `issueFileExtensionToProcess(…, child.pid)`，`sidecar.ts:183-191` 消费。R0 推断「已在跑的子进程拿不到之后签发的扩展」，**与实测相反**：`docs/specs/child-process-write-fence/design.md:50` 实验 E2「消费前已 fork 的子进程在父进程消费后写 OK」；真引擎用例 `project-writable.engine.cases.ts:344`（「existing PTY/MCP … write B」）。这正是 AC-05 末句的机制：**扩展作用于整棵共享同一个沙盒实例的进程树**。（读）
- **P-11 出网。** 引擎进程环境带八个代理变量指向主进程内的策略代理（`sidecar-env.ts:266-276`，仅 darwin 写入：`server.ts:726-733`）；进程内 fetch 经 `setGlobalProxyFromEnv`（`sidecar.ts:228,361`）；profile 的 N1/N4 由内核强制子进程只能连代理。改写之前用户原有的值保存在 `server.ts:724` `originalProxies`，包管理器那条围栏外通道已按它还原（`server.ts:831-835`）。非 darwin 上代理变量就是用户自己的值（`server.ts:722-723` 注释）。（读）
- **P-12 自动化会话由主进程建、主进程登记。** `automation-scheduler.ts:254-291`（`unattendedRuns.register(sessionID, …)`），agent 只取自动化 agent（`automation-types.ts:109-111`）。（读）
- **P-13 已有「每个子进程各套一份 profile、profile 只走参数」的先例。** 市场 `source: command`：`plugin-command-source.ts:40` `spawn(SANDBOX_EXEC, ["-p", fence.profile, "/bin/sh", "-c", …])`；`shell-env.ts:138` 同形；profile 编译后数据上限 65535 字节（`process-fence-compile.ts:10`），`ARG_MAX` = 1048576（测：`getconf ARG_MAX`）。`/usr/bin/sandbox-exec -p '(version 1)(allow default)' -- /bin/echo dashdash-ok` 输出 `dashdash-ok`、rc=0（测：`--` 被正确识别为选项终止符）。（读 + 测）
- **P-14 Homebrew 在围栏外跑的通道。** `ext/src/plugin.ts:160-162` `delegatePackageManagerShell` → `ext/src/hub-bridge.ts:424-443` → 主进程 `package-manager-execution.ts`（darwin）。触发点是构建期改写进 `shell.ts` 的 `codepuppy.prepared` 钩子（`ui-mac/engine/package-manager-shell-transform.ts:44-48`），入参 `PreparedShellExecution` 只有 shellID/会话/消息/调用/命令/目录/shell，**没有 agent 也没有围栏判定**。（读）
- **P-15 Code Mode 是自写解释器。** `packages/codemode/src/interpreter`，没有宿主原语；对宿主的效果只经注册工具，嵌套调用见 P-04。（读）
- **P-16 非 macOS 没有围栏。** `sidecar.ts:308-311` 以 `!== "darwin"` 如实告警后不装 —— 覆盖 Windows 与 Linux。（读）
- **P-17 Promise 插件包装会丢掉调用方 fiber 上的引用（R1 新增）。** `plugin/src/promise/adapter.ts:244` 在插件 `setup` 时捕获 `runtime = Effect.context<Scope>()`；`:255-264` `promiseExecutor` 用 `Effect.runPromiseWith(runtime)` 重跑被包装的内置工具体；`:708-717` `executePromiseTool` 经 `Effect.tryPromise` 进入 Promise 世界，传的是 `{ ...context, signal, progress }`。生产里 ext 用 `editor.update` 包了全部工具（`ext/src/policy/index.ts:603-621`：`wrapForDisplay`、`secrets.wrap`、`editor.update("shell", …)`；包装体以 `{ ...context }` 透传，`policy/display.ts:38-64`）。⇒ 内置工具体看到的是插件 setup 时的上下文，调用方的 `Context.Reference` 全部回到默认值。`adapter.ts` 已在 `UPSTREAM_EXCLUDES`（`north-star-guard.sh:126`）。（读）
- **P-18 引擎 scratch 目录在子进程可写区里（R1 新增）。** `ui-mac/src/main/engine-scratch-cwd.ts:5-10` = `<userDataPath>/engine-scratch-cwd`；profile 把整个 `<userDataPath>` 列为 W3 可写（`process-fence-profile.ts:62,424`），受保护配置清单 `configFenceLocations`（`:124-159`）不含它。（读）
- **P-19 派生原语的形状（R1 新增）。** `util/src/cross-spawn-spawner.ts:551` 把 `command.options.shell` 原样交给 `spawn`；打包时 `@lydell/node-pty` 被改指平台包（`ui-mac/electron.vite.config.ts:86-90`）；`core/src/pty/pty.node.ts:8` 以 CJS `createRequire(…)(process.env.OPENCODE_NODE_PTY_PATH ?? "@lydell/node-pty")` 装载原生模块；引擎构建把 `#pty` 指到 Code Puppy 自有的 `ui-mac/engine/package-manager-pty.ts`（`ui-mac/scripts/build-engine.ts:67`），它的 `spawn`（`:9-11`）是引擎里 PTY 派生的唯一出口；同一构建已有「上游模块 → Code Puppy 适配器」的替换表（`build-engine.ts:35-38`：`cross-spawn-spawner`、`npm-config`、`core/pty`）。（读）
- **P-20 主进程已经有一份档位登记（R1 新增）。** `ui-mac/src/main/network-egress-activity.ts:94-115`：`setTier(session, tier)` 记到 `tiers: Map<SessionRef, RuntimeTier>`，`tier(session)` 沿 `inspect.session` 的父链（`:104-113`）找到第一个登记，链上任一会话在 `unattendedRuns` 里即返回 `"unknown"`；渲染端三个提交点在发给引擎之前都 await 登记：`codepuppy-composer.tsx:1968`、`sidebar/use-projects.ts:485`、`session-timeline/session-timeline.tsx:284`（共用 `renderer/codepuppy-ui/network-egress.ts:20-29` `setSessionNetworkTier`，失败只告警不阻断）；出网自动放行判据 `network-egress-approval.ts:110` `tiers.some((tier) => tier !== "allow")`，IPC 校验 `network-egress-ipc.ts:16`。（读）
- **P-21 档位相关的四处既有白名单（R1 新增）。** ①`ext/src/policy/index.ts:455` → `:661-678` `evaluateDirectoryWrite`：工作区外写入按围栏结果改成 `ask` / `deny`；②`ui-mac/src/main/codepuppy-builtin-policy.ts:57` `CODEPUPPY_INJECTED_AGENTS`（`:142-166` 拒绝治理禁用 / 隐藏）；③`composer-state.ts:40` `INTERNAL_AGENTS`（不进任何选择器）；④插件助手只读动作豁免：build 由 `ext/src/plugin.ts:557-564` 插入，ask / readonly 由 `codepuppy-config-injection.ts:383-385,416` 写入；注入的 agent 字样登记在 `ext/src/context-injection.ts`（`:273` 说明 `codepuppy-ask` 无 prompt）与 `context-injection-inventory.snapshot.txt`。（读）
- **P-22 子会话的父链与「谁在驱动它」都有现成符号（R1 新增，原 U-4）。** `schema/src/session.ts:34,40` `Session.Info.parentID` / `agent`；ext 已经能读会话（`ext/src/policy/index.ts:134,218` `context.session.get`）；子代理工具在建好子会话之后、给它发消息之前先报一次进度 `context.progress({ sessionID: child.id, status: "running" })`（`core/tool/plugin/subagent.ts:201`，`.prompt` 在 `:206`）；根进度在交给发布者之前先触发 ext 的 `execute.progress` 钩子（ADR-050 SC-02）。（读）
- **P-23 `packages/util` 在依赖图最底层（R2 新增）。** `util/package.json` 的依赖里没有任何 `@opencode/*`；`core/package.json:113-114` 依赖 `schema` 与 `util`；`util/tsconfig.build.json` `rootDir: "src"`。util 里既有的跨包引用只有两处、都是只引类型的相对路径（`codepuppy-connector-launch.ts:5` → `schema/src/tool.js`，`codepuppy-document.ts:2` → `schema/src/location.js`），没有一处引 `core`。core 的 `Files`（`core/src/environment/files.ts:31-52`）只有 7 个方法（`read`/`write`/`stat`（不跟随软链）/`list`/`remove`/`move`/`mkdir`），没有 `realPath`、`readLink`、`chmod`、`copy`、跟随软链的 `stat`、`scan`；这些都在 `FSUtil.Interface`（`util/src/fs-util.ts:33-48`，extends effect `FileSystem`）里。（读）
- **P-24 ext 的 `setup` 每个 Location 跑一次（R2 新增）。** `ext/src/plugin.ts:71-77` 注释：OpenCode 2 给每个 Location 各求值一次本模块，两个目录 ⇒ 求值 2 次、`setup` 2 次，重载后再各 1 次；进程级对象挂在 `globalThis` 的 `Symbol.for("codepuppy.ext.process")` 上复用（`processState()`，`:77-99`）；sidecar 在 `start()` 之前先预载一次（`ui-mac/src/main/sidecar.ts:236-243`），之后 prewarm 初始 Location（`:275-278`）。每个 Location 的清理挂在 `cleanups`（`plugin.ts:138`）。重载调度器只看进程级「前台运行」的会话（`ext/src/reload-scheduler.ts:12-19`），后台会话可能跨过一次重载。（读）
- **P-25 子代理有后台与嵌套两种形态（R2 新增）。** `subagent.ts:200-243`：`background: true` 或运行中被转入后台时工具立即返回 `backgroundResult`，结果元数据 `status: "running"`（`:19-24`、`:264`）；前台完成时为 `"completed"`。嵌套深度由 `experimental.subagent_depth` 放开（`:135-138`），嵌套子代理那一层的工具调用里 `context.agent` 是子代理类型（如 `general`），不是用户选的档位 agent。会话一轮执行的三个终止事件 `session.execution.succeeded` / `failed` / `interrupted` 都带 `sessionID`（`schema/src/session-event.ts:29-31,248-259`），ext 已按同一组事件订阅（`plugin.ts:109,589`）。（读）
- **P-26 打包态 PTY 与引擎在同一个 chunk 里（R2 新增）。** 引擎包被打进 `out/main/chunks/` 的某个 ESM chunk（`ui-mac/electron.vite.config.ts:100-103` 注释：其 `import.meta.url` 落在 `chunks/`），`#pty` 指向的 `ui-mac/engine/package-manager-pty.ts` 与它 `await import` 的 `core/src/pty/pty.node.ts`（`package-manager-pty.ts:7`）随之进同一个 chunk；`@lydell/node-pty` 被改指平台包并作为外部依赖保留（`electron.vite.config.ts:80,86-90`）。⇒ 运行期没有一个文件名叫 `pty.node.ts`，按 `require` 调用方文件名区分模块的判据在打包态必然失配。（读）
- **P-27 工具注册的同名覆盖与命名空间（R2 新增）。** `core/src/tool.ts:231-245`：`editor.add` 经 `commit`（`:419-434`）直接 `editor.tools.set(id, tool)`，不拒绝同名；`editor.update` 保留原 `id` 与原命名空间（`:242-243`）。内置工具由 core 内部插件不带命名空间地 `editor.add`（如 `tool/plugin/shell.ts:102,180`，插件 id `opencode.tool.shell`）；MCP 工具恒带命名空间（`tool/mcp.ts:68`），`effectiveName` 于是是 `<server>_<name>`（`tool/runtime.ts:290-293`）。ext 用 `editor.update("shell", …)` 包装内置工具（P-17），命名空间仍为空。ADR-041 的同名拒绝在 ext 扇出（`plugin-fanout.ts`）与 MCP 注册（`tool/mcp.ts`）两处，不在 `tool.ts` 的 `add`。（读）

**S0 本机实测（测，2026-11-30；macOS 26.3.1 / arm64）：**

本次只运行命令行临时实验，不修改生产代码。Python `subprocess.run` 等待退出，用 `time.perf_counter_ns()` 记录端到端墙钟耗时；裸命令与沙盒命令交替各 10 次，无预热。median 取中间两值均值；p95 用 nearest-rank（10 样本的最大值），不作为稳定性能预算。

| 项目 | 实测结果 |
| --- | --- |
| `/usr/bin/true` | 10 样本（ms）：1.770、1.437、1.374、1.272、1.288、1.372、1.280、1.352、1.328、1.342；median **1.347 ms**，p95 **1.770 ms** |
| `/usr/bin/sandbox-exec -p '(version 1)(allow default)' /usr/bin/true` | 10 样本（ms）：6.495、6.023、5.894、5.876、6.228、5.767、5.809、5.900、5.822、5.826；median **5.885 ms**，p95 **6.495 ms**；median 差 **4.538 ms** |
| 工具可用性 | `/usr/bin/sandbox-exec` 存在且可执行；上述 10 次均 rc=0 |
| `-p` 真实拒写与放行 | `TemporaryDirectory` 下建 allowed/outside 两目录，根取 resolve 后的真实路径；profile 为 `(version 1)(allow default)(deny file-write*)(allow file-write* (subpath "<allowed>"))`，执行 `/bin/sh -c 'printf s0 > "$1"' s0 <目标>`。allowed/probe：rc=0、内容 s0；outside/probe：rc=1、`Operation not permitted`、文件不存在。临时目录退出即清理。profile 只经参数传入，无 profile 文件 |
| `rg -n 'FSUtil\.Service' packages/core/src` | **44 命中行 / 39 文件** |
| `rg -n 'FSUtil\.Service' packages/util/src` | **3 命中行 / 2 文件** |
| `rg -n '\bFSUtil\b'`，同上两目录 | core **183 行 / 56 文件**；util **13 行 / 4 文件**。四次 grep 共 **0.045 s**，未追读调用链 |

计数是源码文本命中行数，不冒充运行期调用次数；`FSUtil.Service` 与所有 FSUtil 引用两种口径分开。最小 profile 的测量不能推出生产完整 profile 编译、IPC 文件操作或 Electron 打包派生地板的性能与覆盖。

**剩余待验（承重，冻结前补齐）：**

| 编号 | 问题 | 为什么承重 | 停止条件 |
| --- | --- | --- | --- |
| U-1 | 最小 profile 已测 median 5.885 / p95 6.495 ms（上表）；生产完整 profile 的编译开销仍待验 | 默认档的每条命令、每个 MCP/LSP 启动都付这笔 | 测 p50/p95；可感知时改用原生跳板（同一份 profile 字节，契约不变，§4.6） |
| U-2 | 受围栏文件工作进程处理两类调用的开销：内置文件工具的读→改→写，以及 FSUtil 适配器转过去的引擎读盘（启动时配置装载、技能扫描、`up`/`globUp`/`scan`） | 默认档每次文件工具调用与每次引擎启动都付这笔 | 对真实编辑回合与冷启动测往返；可感知时把 `up`/`globUp`/`scan` 改成工作进程端一次往返批量执行，契约不变 |
| U-3 | 在 Electron utilityProcess（Node 24）里，模块级改写 `node:child_process` + `syncBuiltinESMExports()` 与 CJS `Module._load` 钩子（含打包 chunk 里 `createRequire` 装载的 node-pty），是否覆盖引擎与 ext 的全部派生 | 「默认受围栏」的唯一保证 | 照 REQ-159 §6.2 的五条原语，**加** `spawn({shell:true})`、`exec`、`execSync`、`fork`（IPC 往返一次；打包态目标是启动文档带来、主进程已校验的随包 Node 启动器，`ELECTRON_RUN_AS_NODE` 被剥掉 —— C27 的 `runAsNode` 熔丝已关，Electron 二进制不再当 Node 跑，#1891）、打包态 PTY（平台包 + `OPENCODE_NODE_PTY_PATH`；子进程的 argv 里 `sandbox-exec` 恰好出现一次）、Code Mode 嵌套 shell，各派生一次全部落在围栏里；反向臂去掉地板后全部落在围栏外 |
| U-4 | 一个助手步骤内，工具上下文的 `context.agent` 是否恒等于该步骤 `Assistant.agent`（会话中途被 `switchAgent` 改写时，已开始的步骤不跟着变） | §4.3 第 2 步用它把调用绑到步骤 | 一个运行中的 auto 步骤期间对会话 `switchAgent` 到 `codepuppy-unsandboxed`，该步骤后续调用的 `context.agent` 仍为原值；不成立则改为在步骤开始时由 ext 记录绑定（`execute.before` 首次见到该 `messageID` 时），契约不变 |

## 4. 接口契约

### 4.1 档位（既有权威：`ui-mac/src/shared/permission-tier.ts`；默认与顺序在 `renderer/codepuppy-ui/composer-state.ts`）

```ts
// permission-tier.ts
export type PermMode = "allow" | "ask" | "readonly" | "unsandboxed"   // "allow" 的值不改（P-03：出网放行记录会落盘）；界面标签改「自动」归规格
export const READONLY_AGENT = "codepuppy-readonly"
export const ASK_AGENT = "codepuppy-ask"
export const UNSANDBOXED_AGENT = "codepuppy-unsandboxed"
export const PERM_AGENT: Record<PermMode, string | null> = {
  allow: null,                       // 落到 build，行为与今天的「全部批准」逐字节相同
  ask: ASK_AGENT,
  readonly: READONLY_AGENT,
  unsandboxed: UNSANDBOXED_AGENT,
}
// composer-state.ts
export const DEFAULT_PERM: PermMode = "allow"
export const PERM_MODES: readonly PermMode[] = ["allow", "unsandboxed", "ask", "readonly"]  // 顺序与文案归规格
export const INTERNAL_AGENTS = new Set([/* 既有四个 */, UNSANDBOXED_AGENT])
```

`RuntimeTier = PermMode`（`network-egress-wire.ts:6`）随之多一个值。改名不改值的传播记录（命令：`grep -rn --include=*.ts --include=*.tsx -E '(PermMode|RuntimeTier|tier)[^\n]{0,40}"allow"|"allow"[^\n]{0,20}(PermMode|perm|tier)|tier !== "allow"|tier: "allow"' packages/ui-mac/src`，9 处）：`composer-state.ts:33,36` 不动；`network-egress-ipc.ts:16` 校验加 `"unsandboxed"`；`network-egress-approval.ts:110-111`、`network-egress-wire.ts:40`、`network-egress-passes.ts:16` 按 §4.8 接受 `"allow" | "unsandboxed"`；`session-timeline-view.tsx:519` 的 agent→标签表加 `[UNSANDBOXED_AGENT, { tier: "unsandboxed" }]`；`permission-tier.ts:1` 即本节。

### 4.2 无沙盒 agent（既有权威：`codepuppy-config-injection.ts` 注入 `ASK_AGENT`/`READONLY_AGENT` 的同一处，`:362`、`:410`）

| 字段 | 值 | 依据 |
| --- | --- | --- |
| `mode` / `hidden` | `primary` / `true` | 同 ask/readonly |
| 模型、提示词 | 与 build 相同；**不写 prompt**（同 `codepuppy-ask`，写了会顶掉底座，`context-injection.ts:273`） | 只有权限不同 |
| `permission` | build 默认集合之上：`external_directory: { "*": "allow" }`、`read: { "*": "allow" }`（去掉 `*.env` 询问）；插件助手只读动作 `plugin:*:<HUB_READ_ACTIONS>` 在顶层与 `tool-policy-default` 里都为 `allow`（与 `:383-385,416` 同形） | O2「无审批拦截」 |
| `doom_loop` | 保持 `ask` | 它是失控循环保护，不是沙盒审批；去留归 I-70 |
| 第三方工具文档轴 | `tool-policy-default` 与 allow 档相同（直接执行） | 与今天「全部批准下直接执行」一致 |
| 逃生开关 | 无 | 同 `ASK_AGENT`：agent 缺席 = 引擎具名报错（fail-closed），不静默回落 |

O2 同时要求四处既有白名单认它（P-21），缺一处即 O2 失效：

1. `ext/src/policy/index.ts` `evaluateDirectoryWrite`：`event.agent === UNSANDBOXED_AGENT` 时首句返回，引擎自己的 `external_directory: allow` 决定生效。（该事件带 `agent`：同文件 `:444` 已用 `event.agent`。）
2. `codepuppy-builtin-policy.ts:57` `CODEPUPPY_INJECTED_AGENTS` 加入它（治理不能禁用 / 隐藏）。
3. `composer-state.ts:40` `INTERNAL_AGENTS` 加入它（不进 agent 选择器）。
4. `ext/src/context-injection.ts` 登记 `agent.codepuppy-unsandboxed.description`（无 prompt 那格），`context-injection-inventory.snapshot.txt` 同步。

### 4.3 执行来源与围栏判定（新文件 `packages/util/src/codepuppy-execution.ts`，Code Puppy 自有；与 §4.4、§4.5 同一文件）

类型全部定义在 util 自己的文件里，**不 import `@opencode/schema` 也不 import `@opencode/core`**（R2-B1；P-23：util 在依赖图最底层，`core` 依赖它）。需要这些类型的 core / ext / ui-mac 都从 `@opencode/util/codepuppy-execution` 引；schema 里不放它们。

```ts
/** 谁要派生进程或碰文件。只有 session-tool 一种来源可能被判为 unfenced —— 其余来源在类型上没有这条路。 */
export type ExecutionOrigin =
  | {
      readonly kind: "session-tool"
      readonly directory: string   // 调用所在 Location 的目录（tool.ts 从 Location.Service 取，§4.4）；用来选该 Location 的判定函数（§4.5）与组成 SessionRef（§4.8）
      readonly sessionID: string
      readonly agent: string
      readonly messageID: string
      readonly callID: string
      readonly tool: SessionToolName
    }
  | {
      readonly kind: "extension"
      readonly packageId: string
      readonly role: "hook" | "monitor" | "language-server" | "mcp" | "session-environment" | "command-source"
    }
  | { readonly kind: "location"; readonly role: "mcp" | "language-server" | "formatter" | "vcs" | "terminal" | "search" | "engine" }

/** 能拿到调用级作用域的内置交互工具（§4.4）。只列今天同一条执行路径服务的工具，不是开放集合。 */
export type SessionToolName = "shell" | "read" | "write" | "edit" | "patch" | "glob" | "grep"
export const SESSION_TOOL_NAMES: readonly SessionToolName[] = ["shell", "read", "write", "edit", "patch", "glob", "grep"]

export type FenceDecision =
  | { readonly fenced: true; readonly reason: "origin" | "tier" | "not-authorized" | "no-scope" | "no-decider" }
  | { readonly fenced: false; readonly rootSessionID: string; readonly callID: string }
```

判定规则（单一实现：ext policy 给出前两步，宿主做第 3 步，§4.5）：

1. 来源不是 `session-tool` ⇒ `fenced: origin`。
2. 这次调用的档位 `tierOf(call)`（R4 取代：不读会话当前的 agent；R2-M1：递归、按子代理生命周期维护）：
   - 调用所在会话没有 `parentID`（P-22）⇒ `tierOf = { tier: call.agent, root: call.sessionID }`，`call.agent` 即它所在助手步骤开始时的 agent（U-4）。用户在本轮运行中改档并提交，只影响之后开始的步骤，不改已开始的步骤。
   - 调用所在会话有 `parentID` ⇒ `tierOf = bindings.get(call.sessionID)`；表里没有 ⇒ `fenced: tier`（命令子任务等不经子代理工具建的子会话恒受围栏；须写进规格，§1）。**不读 `call.agent`**：嵌套子代理那一层的 `context.agent` 是子代理类型（P-25），不是档位。
   - 档位不是 `unsandboxed` ⇒ `fenced: tier`。

   **子会话绑定表**（进程级，ext 的 `processState()` 上，P-24；键 = 子会话 ID，值 = `{ directory, root, tier, drivingCallID }`，冻结，不随根会话之后改档而变）：

   | 时机 | 动作 |
   | --- | --- |
   | 子代理工具调用报出 `{ sessionID: child.id, status: "running" }` 进度（`execute.progress`，`subagent.ts:201`） | 写入 `child.id → { directory, ...tierOf(这次子代理调用), drivingCallID: 这次调用的 id }`。`tierOf` 用的是**驱动它的那次调用**的档位：根会话里的调用取它自己的 agent，嵌套的调用取它所在子会话的绑定（递归一层，表里已有）。续跑同一个子会话的新一次子代理调用覆盖旧值 |
   | 该子代理调用的 `execute.after` | 仅当 `event.status === "error"` 或 `event.result.metadata?.status !== "running"` 时删除 `drivingCallID` 等于本次调用的那一项；`metadata.status === "running"` = 已转入后台（P-25），保留 |
   | 子会话自己的 `session.execution.succeeded` / `failed` / `interrupted`（P-25，与 `plugin.ts:589` 同一订阅方式，按 `event.data.sessionID` 找） | 删除该子会话的绑定。覆盖后台子代理跑完、以及前台子代理被打断而跳过 `execute.after` 两种情形 |
   | 某个 Location 的 `dispose` | 不删绑定（后台子会话可能跨过一次重载，P-24）；只注销该 Location 的判定函数（§4.5） |

   v3 按 §4.15 处理订阅空档。重载后核对原驱动调用与子会话是否仍在执行，保留确实在途的绑定。漏收终止事件时，残留绑定不能给后续独立步骤提供档位，不能确认时不解围。
3. 宿主向主进程请求解除（§4.8）；主进程不确认 ⇒ `fenced: not-authorized`。
4. 否则 `fenced: false`。

没有执行来源的派生（地板兜住的一切，§4.6）恒为 `fenced: no-scope`。ext 未装载或未注册判定函数时恒为 `fenced: no-decider`（§4.5）。

### 4.4 执行作用域（新文件 `packages/util/src/codepuppy-execution.ts`，Code Puppy 自有；扩展既有接管 `core/src/tool.ts`、`core/src/shell.ts`、`plugin/src/promise/adapter.ts`）

```ts
import { Context } from "effect"
// ExecutionOrigin / SessionToolName / FenceDecision 定义在本文件（§4.3），不从 schema 或 core 引（P-23）

/** 不可伪造的调用级句柄：只有 mintExecutionOrigin 造得出，isExecutionOrigin 只认本模块造的对象（模块私有 WeakSet，不挂 globalThis）。 */
export interface ExecutionOriginHandle { readonly origin: Extract<ExecutionOrigin, { kind: "session-tool" }> }
export function mintExecutionOrigin(origin: ExecutionOriginHandle["origin"]): ExecutionOriginHandle
export function isExecutionOrigin(value: unknown): value is ExecutionOriginHandle

/** 默认 undefined：没有作用域的执行 = 不是白名单工具的一次调用 = 受围栏。按字符串键匹配，模块多份拷贝也指同一个引用。 */
export const ExecutionScope = Context.Reference<ExecutionOriginHandle | undefined>("@codepuppy/ExecutionScope", { defaultValue: () => undefined })

/** Promise 世界里的携带键：Symbol 键、可枚举，`{ ...context }` 透传时一起复制。 */
export const EXECUTION_ORIGIN_KEY: unique symbol
```

作用域只在一处被造、在四处被显式处理（B2 + M1 同根：作用域不再宽挂在 `executeTool` 入口）：

- **造**：`tool.ts` `executeTool`（`:161` 的 `execute(...)` 外层）。判据就一条：`SESSION_TOOL_NAMES.includes(tool.name) && tool.options?.namespace === undefined`（MCP 工具恒带命名空间，P-27，所以 MCP 服务器上同名的 `read` / `shell` 不会命中；ext 用 `editor.update` 包装后命名空间仍为空，照常命中）⇒ `Effect.provideService(ExecutionScope, mintExecutionOrigin({ kind: "session-tool", directory, sessionID, agent, messageID, callID: context.id, tool: tool.name }))`，其中 `directory` 由 `tool.ts` 的 layer 取一次 `Location.Service`（`core/src/location.ts:16`；`tool.ts:477-480` 的 `deps` 加 `Location.node`，Tool 本就是 Location 节点）。`tool.ts` **不**新增同名拒绝：进程内插件经 `editor.add` / `editor.update` 顶替这几个名字的工具体（P-27），其代码本就是 I-06 标示的「宿主代码 · 无沙盒」（F9），它在这个作用域里能拿到的无围栏执行不超过 §4.8 主进程对该根会话的确认；在 `add` 里按先到者拒绝同名，若第三方插件先于内置插件装载就会拒掉内置工具本身（推：装载先后未核实），而它挡不住 `update` 顶替，换不来任何边界；**其它任何工具（MCP、第三方插件、`skill`、`subagent`、`codemode` 外层、`list_mcp_resources` 等）显式 `provideService(ExecutionScope, undefined)`** —— Code Mode 嵌套进来的 MCP 调用因此一定被清空，即使外层带着作用域。只包工具体，不包 `execute.before/after` 钩子。
- **跨 Promise 边界**：`adapter.ts` `executePromiseTool`（`:708`）在调用方 fiber 读出 `ExecutionScope`，非空时写进传给 Promise 工具的上下文 `[EXECUTION_ORIGIN_KEY]`；`promiseExecutor`（`:255-264`）从收到的上下文取出它，`isExecutionOrigin` 通过才以 `Effect.runPromiseWith(Context.add(runtime, ExecutionScope, handle))` 跑内置工具体，否则照旧 `runtime`（受围栏）。ext 的包装体都是 `{ ...context }` 透传（P-17），句柄自然随行；某个包装体新造上下文丢了它 ⇒ 受围栏，方向安全。
- **shell**：`shell.ts` `create` 一进来就读出作用域存成局部常量，然后在 `provideService(ExecutionScope, undefined)` 下触发 `create.before`（`:303`）、`codepuppy.prepared`、`capture`（`:334`）三个钩子；只在 `runFork` 的派生 fiber 里、包住 `environment.spawner.spawn`（`:362-370`）那一段重新提供它。后台 shell 同理，作用域在 `create` 那一刻定格。
- **Homebrew 委派**：`shell.ts` 在触发 `codepuppy.prepared` 之前先取围栏判定（§4.5 `decide`）；判为 `fenced: false` 时不触发它，`brew` 在无围栏 shell 里原生执行。`PreparedShellExecution`（`@opencode/plugin/codepuppy-package-manager`，Code Puppy 自有）加 `readonly fenced: true` 字面量字段，`ext/src/hub-bridge.ts` `delegatePackageManagerShell` 见到 `fenced !== true` 直接返回 `undefined`（纵深；构建期改写 `package-manager-shell-transform.ts` 的锚点随之更新）。
- **消费**：只有 Environment 本地分支（§4.9）与 FSUtil 适配器（§4.10）读 `ExecutionScope`。今天 Location 共享的派生（MCP 重连 `mcp/connection.ts:161-178`、池化 MCP、LSP、formatter）都不在白名单工具体里执行，读到的恒为 `undefined`。
- 不用 AsyncLocalStorage：Effect 调度器不保证透传（推），而 `Context.Reference` 沿 fiber 传递、跨 Promise 时由句柄显式恢复。

### 4.5 执行生命周期宿主与判定函数的注册（`packages/util/src/codepuppy-execution.ts`，与 §4.4 同文件）

`core` 不能依赖 `ui-mac` 或 `ext`，sidecar 又先于 ext 装载，所以宿主与判定函数都经 util 的进程级槽位接线，发布形状同 `publishConnectorLaunchHost`（`util/src/codepuppy-connector-launch.ts:96-111`）：

```ts
import type { Effect } from "effect"
import type { ChildProcessSpawner } from "effect/process/ChildProcessSpawner"
import type { FSUtil } from "./fs-util.js"   // 同包（util/src/fs-util.ts:33-48），只引类型

/** core Files（core/src/environment/files.ts:31-52）的结构化镜像。core 的 Files 结构上可赋给它；util 不 import core（P-23）。 */
export type ExecutionFileType = "file" | "directory" | "symlink" | "other"
export interface ExecutionFileInfo { readonly type: ExecutionFileType; readonly size: number; readonly mtimeMs: number }
export interface ExecutionDirEntry { readonly name: string; readonly type: ExecutionFileType }
export type ExecutionFileError =
  | { readonly _tag: "Environment.NotFound"; readonly path: string }
  | { readonly _tag: "Environment.WrongKind"; readonly path: string; readonly actual: ExecutionFileType }
  | { readonly _tag: "Environment.Failed"; readonly path: string; readonly cause: unknown }   // cause 保留 errno，§4.9
export interface ExecutionFiles {
  readonly read: (path: string, range?: { readonly offset: number; readonly length: number }) => Effect.Effect<{ readonly info: ExecutionFileInfo; readonly bytes: Uint8Array }, ExecutionFileError>
  readonly write: (path: string, bytes: Uint8Array) => Effect.Effect<void, ExecutionFileError>
  readonly stat: (path: string) => Effect.Effect<ExecutionFileInfo, ExecutionFileError>
  readonly list: (path: string) => Effect.Effect<ReadonlyArray<ExecutionDirEntry>, ExecutionFileError>
  readonly remove: (path: string) => Effect.Effect<void, ExecutionFileError>
  readonly move: (from: string, to: string) => Effect.Effect<void, ExecutionFileError>
  readonly mkdir: (path: string) => Effect.Effect<void, ExecutionFileError>
}

export interface ExecutionLifecycleHost {
  /** I-09 的唯一派生入口。返回的就是 effect ChildProcessSpawner 服务：Command 原样（Redacted 参数、流式 stdin、forceKillAfter、additionalFds）、错误仍为 PlatformError。 */
  readonly spawner: (origin: ExecutionOrigin | undefined) => ChildProcessSpawner["Service"]
  /** Environment 的 7 个文件方法。受围栏 = 文件工作进程；不受围栏 = 本进程 makeLocalDriver 的同一份实现（core 的 Files 原样，结构上即 ExecutionFiles）。 */
  readonly files: (origin: ExecutionOrigin | undefined) => ExecutionFiles
  /** §4.10 FSUtil 适配器的后端：完整的 FSUtil.Interface（含 realPath / readLink / chmod / copy / 跟随软链的 stat / up / globUp / scan / readDirectory …）。
   *  受围栏 = 由文件工作进程执行的实现；不受围栏 = 原 FSUtil 实现（本进程）。错误类型即 FSUtil.Error。 */
  readonly fsUtil: (origin: ExecutionOrigin | undefined) => FSUtil.Interface
  /** 判定（§4.3），含第 3 步向主进程确认；同一 callID 的确认在该调用结束前缓存。按 origin.directory 选判定函数。 */
  readonly decide: (origin: ExecutionOrigin | undefined) => Effect.Effect<FenceDecision>
}
export function publishExecutionHost(host: ExecutionLifecycleHost): void   // globalThis Symbol.for("codepuppy.execution.host")；每个 sidecar 进程恰好发布一次，重复发布抛错
export function executionHost(): ExecutionLifecycleHost | undefined         // 未发布（上游测试、非 Code Puppy 宿主）⇒ 消费者退回上游原行为

/** ext policy 提供 §4.3 第 1–2 步。只能把结果往 fenced 收：返回 { candidate: true } 之后，宿主仍要做第 3 步。 */
export type FenceDecider = (origin: Extract<ExecutionOrigin, { kind: "session-tool" }>) => Promise<{ candidate: true; rootSessionID: string } | { candidate: false; reason: "tier" }>
/** 按 Location 登记（R2-B2）：键 = Location 目录。同一目录再登记 = 替换（重载）；返回的注销函数只在该目录的当前登记仍是本次这一个时才删除。 */
export function registerFenceDecider(directory: string, decider: FenceDecider): () => void   // globalThis Symbol.for("codepuppy.execution.deciders") 上的 Map<string, FenceDecider>
```

- **ext 的登记方式**（P-24）：每个 Location 的 `setup` 都调 `registerFenceDecider(directory, decider)`，把返回的注销函数推进该 Location 的 `cleanups`（`plugin.ts:138`）。prewarm 的初始 Location、之后每个项目、每次重载各登记一次，互不抛错；`decider` 读会话用的是该 Location 自己的 `context.session.get`。子会话绑定表（§4.3）挂在 `processState()` 上，跨 Location、跨重载共用一份。
- **默认 fail-closed**：`origin.directory` 没有登记的判定函数（ext 未装载、装载失败、该 Location 尚未 `setup` 或已 `dispose`）⇒ `fenced: no-decider`。冒充或替换的判定函数最多把候选交给宿主，第 3 步仍由主进程确认（§4.8），所以登记者是谁不改变安全边界。
- **`spawner(origin)` 对 `fenced: false` 的额外动作**，签发点在最内层（m5）：先套 `projectPackageManagerCommand`（`ui-mac/engine/package-manager-spawner.ts:10-17`）→ 再把八个代理变量还原成 `originalProxies`（P-11：原来没设的删掉，原来设了的保留；仅 darwin 且本代启用了策略代理时做，非 darwin 不动）→ 最后写入派生凭证（§4.6）→ 直接交给基础 `CrossSpawnSpawner`。`originalProxies` 由主进程经 `StartCommand.fence.originalProxyEnvironment` 交给 sidecar（与 `server.ts:831-835` 同一份值）。
- **对 `fenced: true` 不做任何包装**：包装由地板统一做（§4.6），宿主不第二次实现；`spawner` 就是基础 `CrossSpawnSpawner`。
- **错误保真**：`spawner` 的错误是基础 spawner 的 `PlatformError` 原样；`files` 的错误见 §4.9。宿主自己的故障（文件工作进程起不来）映射为 `Failed{ path, cause: Error("file worker unavailable") }`，不新增错误类型。

### 4.6 派生地板（引擎进程，`import("virtual:opencode-server")` 之前装好；darwin）

**不变量：引擎进程派生的每一个子进程，要么持有一枚由宿主为它签发、尚未用过、与本次 `command`+`args` 绑定的派生凭证，要么在当前围栏 profile 下执行。没有第三种结果。**

- **profile 只走参数，不落盘（B1）**：每次包装都是 `/usr/bin/sandbox-exec -p <当前修订的 profile 文本> -- <目标> <参数…>`（先例 P-13）。profile 只存在引擎进程内存里，任何受围栏进程可写的目录（W3 `<userDataPath>` 及其下的 `engine-scratch-cwd`，P-18）里都没有它的文件。参数里带 profile 会让同用户进程经 `ps` 看到其中的路径，与先例一致，不另处理。参数加环境超过 `ARG_MAX` ⇒ `spawn` 以 `E2BIG` 失败，按派生失败上报，不降级为不包装。U-1 改用原生跳板时，profile 经匿名管道 fd 交给跳板，同样不落盘。
- **改写规则（B4，逐个导出函数在入口改写，再调原函数）**：

  | 原调用 | 改写为 |
  | --- | --- |
  | `spawn/spawnSync(file, args, opts)`，`opts.shell` 假值 | `(SANDBOX_EXEC, ["-p", profile, "--", file, ...args], opts)` |
  | `spawn/spawnSync(file, args, opts)`，`opts.shell` 为真或字符串 | `(SANDBOX_EXEC, ["-p", profile, "--", shellBin, "-c", [file, ...args].join(" ")], { ...opts, shell: false })`，`shellBin = typeof opts.shell === "string" ? opts.shell : "/bin/sh"`（与 Node 的拼法逐字相同） |
  | `exec(cmd, opts, cb)` / `execSync(cmd, opts)` | 原 `execFile` / `execFileSync`（`SANDBOX_EXEC, ["-p", profile, "--", shellBin, "-c", cmd], { ...opts, shell: false }, cb)` |
  | `execFile/execFileSync(file, args, opts)` | 同 `spawn` 两行（按 `opts.shell`） |
  | `fork(modulePath, args, opts)` | 原 `fork(modulePath, args, { ...opts, execPath: SANDBOX_EXEC, execArgv: ["-p", profile, "--", opts.execPath ?? node, ...(opts.execArgv ?? process.execArgv)] })` —— Node 自己建 IPC 通道、设 `NODE_CHANNEL_FD`，`sandbox-exec` 以 exec 替换自身，fd 与环境原样到目标。`node` 是随包 Node 启动器（`execution-spawn-floor.ts` 的 `nodeExecutable`，#1891），并从 `opts.env` 剥掉 `ELECTRON_RUN_AS_NODE`：C27 的 `runAsNode` 熔丝已关，打包态 Electron 二进制不再当 Node 跑；没有启动器（未打包）时 `node` 是本进程 `process.execPath`，`ELECTRON_RUN_AS_NODE` 随 `opts.env` 走 |

  每个被包装的调用都带 `--`；`opts.argv0` 在包装下不生效（目标的 `argv[0]` 是目标路径），记一行日志。`exec`/`execFile` 在 Node 内部调用的是模块私有的 `spawn`，所以每个导出函数都在入口改写，不靠只改 `spawn`。改写后 `syncBuiltinESMExports()`。`cross-spawn-spawner.ts:551` 传进来的 `shell` 由上表第二行处理。
- **PTY（B4；R2-M2 改为只包一处）**：包装只在地板的 CJS `Module._load` 钩子里做一次，不分调用方：请求是 `@lydell/node-pty`、匹配 `@lydell/node-pty-*`，或解析后等于 `process.env.OPENCODE_NODE_PTY_PATH` 所指路径时，钩子返回一个 `spawn` 已改为 `orig.spawn(SANDBOX_EXEC, ["-p", profile, "--", file, ...args], …)` 的模块对象；按原模块对象记在一张 `WeakMap` 里，同一原生模块被 `require` 多少次都拿到同一个包装对象，绝不二次包装。`core/src/pty/pty.node.ts:8` 的 `createRequire(import.meta.url)(…)` 经 `Module._load`，所以引擎终端也由它覆盖。**`ui-mac/engine/package-manager-pty.ts` 不改**（今天只做包管理器环境投影，`:9-11`），也不按 `pty.node.ts` 文件名判定调用方 —— 打包后两者在同一个 chunk 里，运行期没有这个文件名（P-26）。来源恒为 `location/terminal`，不签凭证。
- **派生凭证与生命周期（m5）**：环境变量 `CODEPUPPY_EXEC_GRANT`，256 位随机，只存在引擎进程内存的一张表里，绑定 `{ command, argsHash, rootSessionID, callID }`。宿主在 §4.5 的最内层写入；地板命中即删除并从子进程环境里剥掉；宿主那次 `spawn` Effect 以 `Effect.ensuring` 删除条目（同步抛错、失败、被打断都删）。**没有 TTL**：凭证只在「宿主签发 → 这一次派生调用返回」之间存在。不匹配、已用、已删一律按受围栏执行（不报错、不放行），并记一行不含凭证值的日志。
- **连接器回环端口（#2000 补记）**：同一张表的第二种条目 `{ command, argsHash, loopbackPorts }`。sidecar 的 ConnectorLaunchHost 在连接器准备结束时，只为「已安装、已启用、声明了 `loopbackPorts` 的本地连接器条目」（端口取自主进程的运行时快照；文法见 `@codepuppy/kernel` KERNEL_REVISION 6）的那一条启动命令签发，且引擎收到的配置启动必须就是该条目自己的：命令逐词等于条目的字面命令、环境变量等于条目的字面值（只多出应用自加的 `CLAUDE_PLUGIN_*` / `CLAUDE_SKILL_DIR` 与条目声明的转发变量）。同名的用户或项目配置替换了命令或环境，照旧围栏、不签发；命令或环境含绑定的条目同样不签发。命中时**仍套围栏**，只在当前 profile 末尾按端口各追加一条 `(allow network-outbound (remote ip "localhost:<port>"))`；它派生的子进程随之继承，其他派生（含同一引擎里的 shell 命令）照旧。一次性，随该次连接尝试的作用域收回。声明来源不限于目录条目（owner 2026-12-08）：助手从注册表等来源安装连接器（`codepuppy_hub_install`）或制作用户自己的插件（`codepuppy_hub_create`）时，可以为包里唯一的本地连接器声明 `loopbackPorts`（及 `setup`），由主进程写进该条目；同一张安装审批卡多一行「它会连接本机的 <应用或连接器>（端口 N）」，不加步骤或确认。更新或重做同一个包时沿用已装条目的声明；与定制中心条目运行身份相同、因而按该条目安装的候选，只得到该条目自己声明的端口，卡上写的也是它。签发规则不变。
- **启动自证搬到地板**：装好之后、import 引擎之前，经地板派生两个探针子进程（集合外写不进、集合内写得进），沿用 `process-fence-apply.ts` 的四种失败与原文；任何一步失败 = 本代引擎不起（与今天 AC4 同语义）。`applyProcessFence` 不再对引擎进程自己调用。
- 地板装不上（模块钩子注册失败、`sandbox-exec` 不在）= 本代引擎不起，不降级。

### 4.7 围栏 profile 修订（主进程 → 引擎进程）

```ts
// 既有：StartCommand.fence = { profile, addonPath }（sidecar.ts:104），profile 由 main 渲染并试编译（process-fence-plan.ts planProcessFence）。
// 新增字段：originalProxyEnvironment（§4.5）。运行期放行改为推送修订，不再给引擎进程签发 X1 扩展。
type FenceRevisionCommand = { type: "fence-revision"; revision: number; profile: string; granted: readonly string[] }   // revision 单调递增；granted = 本代全部已放行目录（真实路径）
type FenceRevisionAck = { type: "fence-revision-ack"; revision: number } | { type: "fence-revision-failed"; revision: number; detail: string }
```

- 修订 = 用同一个计划器把本代已放行目录作为 W1 之后的 `(subpath …)` 重新渲染、试编译（`trimUntilCompiles`）。**裁后存活校验（m2②）**：试编译成功后，主进程逐条确认 `granted` 的每个目录都还在裁后的 profile 里；任何一条被裁掉 ⇒ 该次放行判失败，走今天放行失败的那条路（卡片如实说没生效），上一份修订继续有效。
- **回执时序（m2①）**：sidecar 收到修订后，先用新 profile 拉起新的文件工作进程并等它就绪（握手一次），把新 profile 设为地板的当前修订，**然后**才回 `fence-revision-ack`；主进程收到 ack 才跑写入探针（`write-probe`，改在文件工作进程里跑）。进行中的文件操作在旧工作进程上做完，旧进程随后退出。
- 新派生用最新修订；**已在跑的子进程保持派生时的 profile**。这与旧实现不同（P-10：扩展作用于整棵共享沙盒实例的进程树）；按 owner 2026-11-30 选 (a)，`SPEC-child-process-write-fence` v10 AC-05 已改为新开终端、连接器新启动或重连后生效，原进程不静默终止。
- `server.ts:950-980` 的 X1 签发与 `sidecar.ts:183-191` 的 `grant-write` 消费在 darwin 上随之退役（同一变更内，§5 A1）。

### 4.8 解除围栏的授权（渲染进程 → 主进程 → 引擎进程；既有权威：`networkEgressActivity`）

> **v3 有效边界见 §4.15。** 以下是旧端消息和历史判据。仅登记过无沙盒、只增不减的集合、仅把调用标识用于日志均不能作为现行授权方案。保存原步骤的在途事实和向后续步骤继续授权是两件事。

主进程的档位真源只有一份：`network-egress-activity.ts` 的 `networkEgressActivity`（P-20）。演进：

```ts
// network-egress-activity.ts（同一个 connection 对象，按引擎代次清空）
tiers: Map<string, RuntimeTier>            // 既有：历史值。v3 依来源步骤绑定，见联网设计 §4.10
declaredUnsandboxed: Set<string>           // 新增：本代里登记过 unsandboxed 的会话（sessionRefKey）；只增不减，换代清空
setTier(session, tier)                     // 既有入口；tier === "unsandboxed" 时同时加入 declaredUnsandboxed
authorizeUnfence(session: SessionRef): Promise<{ granted: true; root: string } | { granted: false; reason: "automation" | "undeclared" | "unknown-session" }>
// 沿 inspect.session 父链（与 tier() 同一循环，:104-113）走到根：链上任一会话在 unattendedRuns ⇒ automation；
// 根不在 declaredUnsandboxed ⇒ undeclared；会话查不到 ⇒ unknown-session。

// sidecar ↔ main（同一条 codepuppy.network.* 通道）
type UnfenceRequest = { type: "codepuppy.execution.unfence"; id: string; session: SessionRef; messageID: string; callID: string; tool: SessionToolName }
// session = { generation, sessionID: origin.sessionID, directory: origin.directory }（network-egress-wire.ts:7 的既有 SessionRef）：
//   generation 取 sidecar 本代网络通道握手时的代次（`codepuppy.network.attached`，network-egress-wire.ts:62，与出网活动消息同一个值）；
//   directory 取 §4.3 origin.directory（R2-B2）；sessionID 是调用所在会话（可能是子会话），主进程沿父链走到根，与 tier() 同一循环。
type UnfenceReply = { type: "codepuppy.execution.unfence.reply"; id: string; granted: boolean; reason?: "automation" | "undeclared" | "unknown-session" }
```

- **三个提交点都已在发给引擎之前 await 登记**（`codepuppy-composer.tsx:1968`、`use-projects.ts:485`、`session-timeline.tsx:284`），本设计只让它们也能登记 `unsandboxed`，不新增提交点。登记失败今天只告警（`network-egress.ts:25-27`）；对解除围栏而言，失败 = 根会话不在 `declaredUnsandboxed` = 本次受围栏（fail-closed），命令若因此写不进，走既有「被围栏拦下」说明。
- **绑定到调用、不撤销（M2）**：请求带 `messageID` / `callID` 只为日志与宿主侧按调用缓存；在途的判断由 §4.3 第 2 步在引擎侧按「步骤开始时的 agent」与「子会话冻结的档位」做。用户在一轮运行中排队提交别的档位，不会把运行中的步骤或它驱动的子会话提权，也不会把在途的无沙盒步骤收回 —— 主进程这边因此不再有 `unfence-revoke`。
- **主进程这一道守的是什么**：方案 B 下引擎进程内代码（含 I-06 进程内插件）都能直接调宿主、也能伪称自己的步骤是 unsandboxed；主进程这一道把它们能拿到无围栏执行的范围限制在**用户在本代里亲手对这个会话选过无沙盒**的会话，且自动化会话恒拒。步骤级的精度靠引擎侧判定，不靠主进程。
- **出网审批判据（当前输入取每个活动步骤快照，见联网设计 §4.10。历史位置 `network-egress-approval.ts:110-111`）**：`tiers.some((tier) => tier !== "allow" && tier !== "unsandboxed")` 才不自动放行；记录的 `tier` 为实际值。无沙盒会话里受代理约束的只剩进程内 webfetch / websearch（R10），它们与 allow 档同样自动放行。`network-egress-passes.ts:16` 与 `network-egress-wire.ts:40` 接受 `"allow" | "unsandboxed"`；既有记录都是 `"allow"`，无迁移。

### 4.9 Environment 驱动分派与文件工作进程（新 L3：`packages/core/src/environment/environment.ts`）

```ts
// 接管后的唯一改动：本地分支（无 workspaceID）不再直接用 makeLocalDriver(spawner)，而是：
//   宿主已发布 ⇒ files / spawner 的每个方法在调用时读 ExecutionScope，交给 executionHost().files(origin) / .spawner(origin)；
//     files 的错误从 util 的结构化 ExecutionFileError 还原成本文件 import 的 files.ts 类（已是该类实例则原样，否则按 _tag 重建
//     new NotFound({ path }) / new WrongKind({ path, actual }) / new Failed({ path, cause })），Interface 的类型不变；
//   宿主未发布 ⇒ 原样 makeLocalDriver(spawner)（上游行为）。
// 远端工作区分支（location.workspaceID）一字不改。
```

- 分派表：作用域判为 `fenced: false` ⇒ 本进程 `makeLocalDriver` 的文件实现 + 带凭证的派生；其余 ⇒ 受围栏文件工作进程 + 不带凭证的派生（地板包装）。池化 MCP 不经 `Environment.Service`（P-07），它的派生由地板兜住（作用域恒为空，结果同为受围栏），不另接宿主。
- **文件工作进程**：经地板派生（受当前修订约束），在进程里执行与 `core/src/environment/local.ts` 同一份 `FilesImpl` 实现，外加 §4.10 适配器需要的 FSUtil 路径操作；标准输入输出上帧化传字节；每代引擎一个、按修订替换（§4.7）；崩溃时对当前操作重启一次，再失败返回 `Failed`。内置读 / 写 / 改 / 补丁 / 列目录在自动、请求审批、只读三档因此仍由内核判定，凭据存放点（C1）与受保护配置（CF）在这三档照旧拒读拒写。
- **错误回传（M5）**：

  ```ts
  type FileWorkerError =
    | { tag: "NotFound"; path: string }
    | { tag: "WrongKind"; path: string; actual: FileType }
    | { tag: "Failed"; path: string; cause: { code?: string; errno?: number; syscall?: string; path?: string; message: string } }
  // 文件工作进程的客户端（ui-mac，可 import core）还原为 files.ts 的同名错误类；Failed 的 cause = Object.assign(new Error(message), { code, errno, syscall, path })。
  // 映射与 local.ts:90,98 相同：ENOENT / ENOTDIR ⇒ NotFound，其余（含 EPERM / EACCES / EISDIR）⇒ Failed 且保留 code。
  ```

  `policy/display.ts:95-101` `writeWasRefused` 认的就是 `cause.code === "EPERM"`，所以写拒提示、BR-11 卡片照常工作。
- 为什么不在引擎代码里写路径判定：`process-fence-profile.ts:37-45` 记录了 U2 裁决 §5.2 的实测（subpath 按段匹配、解析软链、随卷大小写），字符串谓词在三处说谎；`SPEC-stored-credentials-fence` 要求硬链、firmlink、`/.vol`、克隆等变体都失败。让同一个内核做判定是唯一不写别人文法替身的做法。

### 4.10 引擎进程里的其它读写盘（B3）

方案 B 下引擎进程本身不受内核约束，所以凡是**路径可能由模型或仓库左右**的读写盘都必须经受围栏的读写端，否则一个指向 C1 的软链（仓库自带，或自动档里受围栏 shell 自己建的）就能让引擎进程把凭据读出来。不逐个改上游文件，而是收在一个结构点上：

1. **FSUtil 构建期替换（L1）**：在 `build-engine.ts:35-38` 的替换表加一行 `@opencode/util/fs-util` → `ui-mac/engine/fenced-fs-util.ts`。适配器保留原 `FSUtil.Service` 的接口与错误类型（`FSUtil.Interface` / `FSUtil.Error`，`util/src/fs-util.ts:22,33-48`），每个带路径参数的方法在调用时读 `ExecutionScope`，转给 `executionHost().fsUtil(origin)`（§4.5；R2-B1：Environment 的 7 个 `Files` 方法不够用，P-23）：
   - 作用域判为 `fenced: false` ⇒ 原实现（本进程）；
   - 否则 ⇒ 文件工作进程执行同一操作（读、写、`stat`（跟随软链）/`exists`/`isFile`/`isDir`、`readDirectory`、`realPath`/`readLink`、`chmod`、`resolve`、`up`/`findUp`/`globUp`/`scan`、`makeDirectory`/`remove`/`rename`/`copy`、`writeWithDirs`/`writeJson`）；errno 按 §4.9 原样回传，effect `PlatformError` 的 `reason` 按 errno 还原（与 effect node FileSystem 的 errno 映射同一张表，推）；
   - 返回长期句柄的方法（`open`、`stream`、`watch`）：`stream` 由适配器以工作进程的区间读实现；`open` / `watch` 对工作进程之外的实现不存在，调用方必须在下面第 3 条的清单里登记（工作进程不支持 ⇒ 受围栏调用返回 `Failed`，不退回本进程）。
   
   覆盖 P-05 点名的 `read.ts` 向上找 `AGENTS.md`、`instructions.ts` 读全文、`config/variable.ts` 的 `{file:…}`、`prompt.ts` 附件、`skill.ts` 的 `Skill.prepare`、`filesystem.ts` 的文件面板读写，以及今后上游新增的 FSUtil 调用（默认走工作进程）。在白名单工具体里（例如无沙盒档的 `read` 触发 `AGENTS.md` 发现）作用域非空，按该调用的判定走。引擎配置文件（CF）由工作进程照常读出（CF 只拒写），凭据由主进程经进程内表交付（`SPEC-stored-credentials-fence`），引擎不需要读 C1。
2. **ext 直读**：`plugin-package-language.ts:420,450` 改为 `executionHost().files({ kind: "extension", packageId, role: "language-server" })` 读，恒受围栏 —— LSP 只拿到受围栏读端读得到的内容。
3. **直接 `node:fs` 清单（守卫）**：仿 `scripts/process-fence-write-sites.tsv` + `ui-mac/src/main/process-fence-write-sites.test.ts`，新增一份引擎读写盘点清单：core（P-05 的 18 个直接 import `node:fs` 的文件）与 ext 里每个直接 `node:fs` / `Bun.file` 调用点逐条登记为「引擎自有固定位置」「已改走宿主 files」「不读写路径（如 `which` 只 `stat` PATH）」三类之一并写明理由；出现未登记的新调用点即红。审计点名的 `ext/src/secret-mutations.ts:23`、`document-render.ts:183`、`codepuppy-tools.ts:83-101` 在首次登记时逐条判定（路径若可由模型或仓库左右 ⇒ 改走宿主 files，用调用它的那次工具调用的来源）。清单与行为判据配对：对 `AGENTS.md`、`{file:}`、附件、技能、LSP 同步各放一个指向 C1 的软链，自动档下 C1 内容一律不出现在会话、日志与 LSP 消息里；去掉适配器的反向臂必须出现。

### 4.11 第三方扩展与 Location 共享进程的派生（I-09，关闭四条逃逸）

| 逃逸（scope-16 §3.2） | 改动 | 关闭依据 |
| --- | --- | --- |
| ① `plugin-package-process.ts` hook / `CLAUDE_ENV_FILE` / monitor | 改用 `executionHost().spawner({ kind: "extension", role: "hook" \| "monitor" \| "session-environment" })` 派生（同一个 effect `Command`，`Redacted` 参数原样） | 来源类型没有 unfenced 分支；即使漏改，地板也按受围栏执行；profile 不在可写盘上（B1） |
| ② `plugin-package-language.ts` 插件 LSP | 派生同上（`role: "language-server"`）；同步 / 刷新读文件改走宿主 files（§4.10 第 2 条） | 子进程与它拿到的文件内容都受围栏 |
| ③ `plugin-fanout.ts` 进程内 JS 插件 | 不在本设计内搬出进程。它们派生的子进程经地板受围栏；它们经 FSUtil 读写的路径经适配器受围栏；拿无围栏执行要过 §4.8；进程内直接 `node:fs` 与网络不受内核约束 —— 与 I-06 已批的「宿主代码 · 无沙盒」标示一致 | I-06 的 4 道护栏 + 地板 + FSUtil 适配器 + 主进程授权 |
| ④ Location 共享的本地 MCP / LSP / `always` monitor | 本地 MCP 经 Environment 派生、作用域恒为空（§4.4：MCP 工具调用显式清空，重连在 MCP 调用里）；池化 MCP 绕过 `Environment.Service`，由地板兜住；其余经宿主 `kind: "location"` | 无作用域 = `no-scope` 受围栏；同一实例被自动与无沙盒会话共用时恒受围栏，正是 O6 要的结果 |

用户在设置里自配的本地 MCP、随包的第一方连接器（Office、文档运行时）同样按 `location`/`extension` 受围栏 —— 无沙盒只作用于会话的交互式 shell 与文件操作。

### 4.12 其它消费点

- **Homebrew 通道（P-14）**：见 §4.4 末两条：无围栏 shell 不委派。
- **应用内终端面板（PTY）**：来源 `location/terminal`，四档都受围栏。终端不属于某个会话的回合，档位到不了它；规格需写明。
- **进程内联网工具（webfetch / websearch）**：仍在引擎进程里经全局代理（P-11），四档都受代理策略；无沙盒档打开的是「它跑的命令」的直连，不是这两个工具。规格需写明。
- **输出遮盖（O4）**：无围栏 shell 的输出仍经 `shell.ts` 的 capture 钩子（ADR-050 SC-01，钩子触发时作用域已清空，§4.4）；无围栏读文件的结果仍经 ext 的 `tool.execute.after` 遮盖（I-57）。两者都在引擎进程里，不受派生方式影响。
- **自动化（O5）**：调度器只用自动化 agent；主进程拒绝为自动化会话解除围栏（§4.8）；自动化配置若出现无沙盒档值，读取时按无效任务拒绝并说明（自动化真源由主进程读，`automation-types.ts`）。

### 4.13 平台

| 平台 | 受围栏 | 不受围栏 | 自动与无沙盒的差别 |
| --- | --- | --- | --- |
| macOS | 地板 `sandbox-exec -p`（或原生跳板），文件工作进程，FSUtil 适配器 | 本进程直接派生 / 直接读写；代理变量还原为用户原值 | 内核围栏 + 策略代理 + agent 规则 |
| 非 macOS（Windows / Linux） | 无 OS 围栏、无策略代理（今天即如此，P-16、P-11），本进程直接派生，文件工作进程与 FSUtil 适配器不启用 | 同左 | 只有 agent 规则不同（`external_directory`、`*.env` 读取询问）；代理变量两档都是用户自己的值，不改 |

非 macOS 上「自动」不得宣称有沙盒（规格文案事项）。将来有 Windows 进程沙盒时，它是地板的另一个平台实现（ADR-026 平台接缝），契约不变；本设计不预建。

### 4.14 能力映射（冻结前须全部为「已映射」或「已决定的上报」）

| 依赖的能力 | 符号 / 落点 | 状态 |
| --- | --- | --- |
| 工具调用时的会话、agent、步骤、调用 | `core/src/tool.ts:148-161` `executeTool`、`tool.ts:165-172` | 已映射（既有接管内扩展） |
| fiber 局部引用 | effect `Context.Reference` | 已映射 |
| 跨 Promise 恢复作用域 | `plugin/src/promise/adapter.ts:255-264,708-717` | 已映射（既有接管内扩展） |
| shell 派生 fiber 重新提供、钩子清空 | `core/src/shell.ts:150-151,303,334,362-370` | 已映射（既有接管内扩展） |
| Homebrew 委派开关 | `package-manager-shell-transform.ts:44-48`、`hub-bridge.ts:424-443`、`@opencode/plugin/codepuppy-package-manager` | 已映射（Code Puppy 自有） |
| Environment 分派 | `core/src/environment/environment.ts:11-34` | **上报：新 L3，待 owner** |
| 文件实现复用与错误映射 | `core/src/environment/local.ts` `makeLocalDriver`、`:90,98`；`files.ts:17-29` | 已映射 |
| FSUtil 替换 | `ui-mac/scripts/build-engine.ts:35-38` 替换表 | 已映射（L1，同机制） |
| 地板的模块钩子 | `sidecar.ts:3` `registerHooks`；`node:module` `syncBuiltinESMExports`、`Module._load` | 已映射；覆盖面待 U-3 |
| PTY 原生模块的唯一包装点 | 地板 `Module._load`；`core/src/pty/pty.node.ts:8` 的 `createRequire` 经它；打包态同 chunk（P-26） | 已映射；只包一次待 U-3 |
| PTY 包管理器环境投影（不变） | `ui-mac/engine/package-manager-pty.ts:9-11`（`build-engine.ts:67`） | 已映射（不改） |
| profile 渲染、试编译、只走参数 | `process-fence-profile.ts:399` `renderProcessFenceProfile`；`process-fence-plan.ts:498` `planProcessFence`、`trimUntilCompiles`；`plugin-command-source.ts:40` 先例 | 已映射 |
| 宿主与判定函数的发布 | `util/src/codepuppy-connector-launch.ts:96-111` 同形 | 已映射（同形新文件） |
| 执行来源、判定结果、文件端口的类型定义在 util 内、零上行依赖 | `util/package.json`（无 `@opencode/*`）、`util/tsconfig.build.json` `rootDir: "src"`、`core/package.json:113-114`；结构化镜像对象 `core/src/environment/files.ts:31-52` | 已映射（P-23） |
| FSUtil 全量端口 | `util/src/fs-util.ts:22,33-48` `FSUtil.Interface` / `FSUtil.Error` | 已映射（同包类型） |
| 调用所在 Location 的目录 | `core/src/location.ts:16` `Location.Service`；`tool.ts:477-480` Tool 是 Location 节点 | 已映射（既有接管内扩展） |
| 判定函数按 Location 登记与注销 | `ext/src/plugin.ts:77-99` `processState()`、`:138` `cleanups` | 已映射（P-24） |
| 后台 / 嵌套子代理与子会话终止事件 | `subagent.ts:19-24,135-138,200-243,264`；`schema/src/session-event.ts:29-31,248-259`；`plugin.ts:109,589` 订阅方式；`plugin/src/effect/tool.ts:34-50` `execute.after` 形状 | 已映射（P-25） |
| 白名单工具判据 | `tool/runtime.ts:290-293` `effectiveName`、`tool/mcp.ts:68` MCP 命名空间、`tool.ts:231-245` | 已映射（P-27） |
| 主进程档位真源与父链 | `network-egress-activity.ts:94-115` | 已映射（演进） |
| 三个提交点 | `codepuppy-composer.tsx:1968`、`use-projects.ts:485`、`session-timeline.tsx:284` | 已映射 |
| 自动化会话登记 | `automation-scheduler.ts:291` `unattendedRuns` | 已映射 |
| 子会话 → 根会话、驱动它的调用 | `schema/src/session.ts:34`、`ext/src/policy/index.ts:134,218`、`subagent.ts:201` + `execute.progress` | 已映射（原 U-4） |
| 步骤内 agent 不变 | `session-message.ts:224` `Assistant.agent` | 已映射；行为待 U-4 |
| 代理原值 | `server.ts:724` `originalProxies` | 已映射 |
| 无沙盒 agent 注入与四处白名单 | `codepuppy-config-injection.ts:362,410`；P-21 四处 | 已映射 |

### 4.15 档位快照与授权寿命

按 [ADR-051](../decisions/ADR-051-scheme-b-subprocess-sandbox.md) 与 [四档规格 v3](../specs/safety-4tier-scheme-b/spec.md) 执行。把**当前选择**、**步骤开始时的有效档**、**一次调用的许可**分别观察，不能把会话曾经无沙盒当作永久能力。

1. 在同一根会话内按有效提交顺序取值，界面草稿和迟到回显无权覆盖已提交值。新步骤（含先排队后启动）取当时最新档，绑定不可由工具自报的执行来源。改档不改写在途步骤及其驱动的子代理。独立命令子任务不属于此例外。
2. 仅 §4.8 的七个内置交互工具可按次解围。桌面逐次核对引擎代次、根会话、来源步骤有效档、工具、调用身份和非自动化身份。要能区分同根一旧一新两个并发步骤。缺证、拒绝或超时维持原围栏，不能借旧登记、全局布尔值或另一个调用的回包解围。结束时清理对应许可，不清掉其它活动调用。
3. 审批按请求身份一次结算。取消、撤销、账号变化和代次切换在所属范围内使待决许可失效，旧应答不得重新发布、重复执行或误清新请求。已撤销的独立授权不因步骤仍在途而复活。已经启动的进程沿用 BR-03。已持久化规则按原范围、期限、版本重核，恢复档位读取该会话已确认的用户提交。未知执行结果先对账。
4. 原生端按[共享设计](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/execution-permissions.md#41-权限生命周期)分工。复用现行协议，若现有消息无法区分两个步骤，先证明缺口，再由原协议属主成对更新生产者、消费者与契约反例。不得退化为给整台引擎或整场会话持续解围。

## 5. 数据与失败

不涉及持久数据迁移：档位不落盘（P-03），`"allow"` 的值不变；出网放行记录多出 `"unsandboxed"` 一个新值，旧记录原样有效；主进程登记只在内存，profile 修订只在内存（不写任何文件，B1）。现有用户升级后，旧消息的 agent 为空 ⇒ 恢复为「自动」，行为与今天的「全部批准」逐字节相同。

| # | 失败 / 窗口 | 处理 |
| --- | --- | --- |
| F1 | 地板装不上、`sandbox-exec` 不在、启动探针任一失败、FSUtil 适配器拿不到宿主 | 本代引擎不起，原因经既有 error IPC 报给 main（同今天 AC4） |
| F2 | profile 修订试编译失败，或裁后有已放行目录被裁掉 | 该次放行判失败，沿用今天放行失败的卡片路径；上一份修订继续有效 |
| F3 | 派生凭证不匹配 / 已用 / 已删 | 按受围栏执行，记日志（不含凭证值），不报错 |
| F4 | 主进程不回复 / 回复拒绝 | 按受围栏执行；拒绝原因记日志。命令若因此写不进，走既有「被围栏拦下」说明与 BR-11 卡片 |
| F5 | 一轮运行中用户在同一会话排队提交别的档位 | 已开始的步骤与它驱动的子会话保持原档位；之后开始的步骤用新档位。无撤销消息 |
| F6 | 文件工作进程崩溃 | 当前操作重启一次后重试，再失败返回 `Failed` |
| F7 | 修订替换与文件操作并发 | 新工作进程就绪后才回 ack；进行中的操作在旧工作进程完成，下一次用新的 |
| F8 | 自动化会话请求解除 | 主进程拒绝（`automation`）；记为缺陷日志 |
| F9 | 进程内第三方 JS 绕过地板或适配器（`process.binding`、原生模块、FFI、直接 `node:fs`），或经 `editor.add` / `editor.update` 顶替白名单工具名的工具体（P-27） | 不封堵：它本就是 I-06 标示的「宿主代码 · 无沙盒」；顶替者在作用域里拿到的无围栏执行仍要过 §4.8 主进程确认；残余如实登记 |
| F10 | 引擎进程退出时还有无围栏子进程 | 沿用今天的作用域终结与进程组清理（`shell.ts` `detached` + `forceKillAfter`） |
| F11 | ext 未装载 / 调用所在目录没有登记的判定函数（该 Location 未 `setup` 或已 `dispose`） | 一律 `fenced: no-decider`；无沙盒档的命令受围栏，按 F4 的说明路径呈现 |
| F12 | 参数 + 环境超过 `ARG_MAX` | `spawn` 以 `E2BIG` 失败，作为派生失败上报，不降级为不包装 |
| F13 | 子会话终止事件落在重载订阅空档 | 按 §4.15 对账。当前在途调用可保留原档，结束后的残留绑定不再生效。提交降档后新步骤不得解围，测试需同时保留真正未结束的子代理正例 |
| F14 | 子代理调用失败或前台完成 / 转入后台 / 被打断 | 失败或前台完成：`execute.after` 删；转入后台：保留到子会话终止事件；被打断（跳过 `execute.after`）：子会话的 `interrupted` 事件删（§4.3 表） |

**落地原子性（决定，不是顺序计划）：**

- A1 「引擎进程不再给自己套围栏」与「地板（含 `-p`、改写规则、PTY）+ 启动自证 + 受围栏文件工作进程 + FSUtil 适配器 + 直接 `node:fs` 清单 + 修订推送 + X1 退役」必须同一个变更落地；中间不允许存在「引擎进程不受围栏、子进程或引擎读盘没包」的提交（与 REQ-138/REQ-159「同一次变更拆装」同一条规矩，`process-fence-profile.ts:15-19`）。
- A2 无沙盒档在界面上可选，晚于或同于 A1、§4.4 作用域链路（含 adapter）与 §4.8 授权链路；界面不得先于执行链路暴露。
- A3 改名（全部批准 → 自动）是纯文案，可以独立先落，但须在规格批准之后。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| 档位枚举、无沙盒 agent 名 | `ui-mac/src/shared/permission-tier.ts`；默认与顺序 `renderer/codepuppy-ui/composer-state.ts` | — | 同文件 |
| 无沙盒 agent 注入 | `ui-mac/src/main/codepuppy-config-injection.ts` | permission-tier | `:362`、`:410` 的 ask/readonly 注入 |
| 四处白名单 | `ext/src/policy/index.ts`、`ui-mac/src/main/codepuppy-builtin-policy.ts`、`composer-state.ts`、`ext/src/context-injection.ts` | permission-tier | 各自既有清单 |
| 执行来源与判定类型、执行作用域、句柄、文件端口镜像、宿主与按 Location 的判定函数槽 | `util/src/codepuppy-execution.ts`（新，自有，ADR-043 `codepuppy-*` 命名） | 只依赖 effect 与同包 `fs-util.ts` 的类型；**不依赖 schema、不依赖 core**（P-23） | `codepuppy-connector-launch.ts` 的发布形状 |
| `executeTool` 造 / 清作用域；layer 取 `Location.Service` 的目录 | `core/src/tool.ts`（既有 L3，ADR-050） | util、`core/src/location.ts` | 同文件既有 `codepuppy(...)` 块 |
| Promise 边界恢复作用域 | `plugin/src/promise/adapter.ts`（既有 L3，#1776 S-01 / ADR-050 SC-02） | util | 同上 |
| shell 派生 fiber 重新提供、钩子清空、委派开关 | `core/src/shell.ts`（既有 L3）；`ui-mac/engine/package-manager-shell-transform.ts`；`plugin/src/codepuppy-package-manager` | util | 同上 |
| Environment 分派 | `core/src/environment/environment.ts`（**新 L3**） | util | `makeLocalDriver` |
| FSUtil 适配器 | `ui-mac/engine/fenced-fs-util.ts`（新） + `build-engine.ts` 替换表一行（L1） | util | `packageManagerAdapters` 同机制 |
| 围栏判定第 1–2 步（每个 Location 登记一次）、子会话绑定表（进程级） | `ext/src/policy/`；绑定表挂在 `ext/src/plugin.ts` 的 `processState()` | util | 工具策略同一所有者（gate 已持有 session/agent）；`processState()` 的进程级对象约定 |
| 宿主、地板（含 PTY 的唯一包装点 `Module._load`）、文件工作进程 | `ui-mac/src/main/` sidecar 侧新模块；`ui-mac/engine/package-manager-pty.ts` 不改 | profile、addon、core `files.ts` 错误类 | `process-fence-apply.ts` 的自证与失败原文；`renderProcessFenceProfile` |
| 修订推送、授权 | `ui-mac/src/main/server.ts`、`network-egress-activity.ts` 与 sidecar 消息 | 计划器 | `codepuppy-sidecar-messages.ts` 的消息形状；`networkEgressActivity` |
| 扩展派生改道、LSP 读改道 | `ext/src/plugin-package-{process,language}.ts` | 宿主 | — |
| 引擎读写盘清单与守卫 | `scripts/` 下新 tsv + `ui-mac` 守卫测试 | — | `process-fence-write-sites` 同形 |

- **上游接管（ADR-029 / ADR-048）**：`environment.ts` 是新的 L3 —— Environment 是唯一同时握着「文件实现」与「派生器」、又被所有内置文件工具使用的点（P-05），插件钩子到不了它；不接管它就只能在每个内置文件工具里加判定（多份接管，且必然写路径替身）。`tool.ts`、`shell.ts`、`adapter.ts` 是既有接管内扩展（`adapter.ts` 已在 `UPSTREAM_EXCLUDES`，`north-star-guard.sh:126`）。FSUtil 适配器是 L1 构建期替换（磁盘上的 `util/src/fs-util.ts` 一字不动），不进 `UPSTREAM_EXCLUDES`。同一变更里登记 `north-star-guard.sh` 的 `UPSTREAM_EXCLUDES`（仅 `environment.ts` 一行）与权威登记册（新条目 `execution-fence-scope`：机制 = 本设计 §4.4/§4.6/§4.9/§4.10，证明 = U-3 的原语覆盖测试 + 文件工作进程拒读 C1 + §4.10 软链用例 + 撤掉地板 / 适配器的反向臂）。接管授权与威胁边界已登记于 [ADR-051](../../docs/decisions/ADR-051-scheme-b-subprocess-sandbox.md)；守卫与权威册随实现提交。
- **威胁边界的移动（方案 B 的本质代价，如实写进 ADR）**：今天内核边界是「引擎进程」；方案 B 后内核边界是「由模型或仓库驱动的执行单元」—— 子进程、受围栏文件工作进程，以及经 FSUtil 适配器的引擎读写盘。引擎进程内直接调用 `node:fs` 与网络的代码（上游引擎里登记在清单上的固定位置访问、ext、进程内第三方 JS）不再受内核约束：凭据存放点与受保护配置对这部分代码只靠清单守卫与「它不去读写」，出网对进程内代码只靠全局代理约定。由模型驱动的路径（shell、文件工具、MCP、扩展子进程、按模型或仓库给出的路径读写盘）在自动 / 请求审批 / 只读三档仍由内核判定。这正是 U-50 选定的「引擎主进程本身不全局套 Seatbelt」。
- **安全面不变量**：①除 `session-tool` 外没有任何来源能被判为不受围栏（类型保证）；②作用域只在白名单内置工具体里存在，其它工具与内部钩子里恒为空（§4.4 显式清空）；③地板对没有有效凭证的派生恒包围栏，profile 只走参数、不在任何可写盘上（运行期保证，U-3 证明）；④不受围栏需要主进程按 §4.15 确认本次调用仍有有效的无沙盒步骤依据，自动化会话恒被拒；⑤受围栏三档的内置文件操作与引擎按路径的读写盘由内核判定；⑥输出遮盖与凭据保管不依赖派生方式。
- **Scope 14 Phase 2 的关系**：`ExecutionLifecycleHost` 就是 Phase 2 的同名 SPI 的第一个实现；Phase 2 合包时它的实现从 ui-mac sidecar 模块搬进 `@codepuppy/engine-host`，`util` 的槽位与契约不变。本设计不等 Phase 2。
- **架构约束**：不新增 `experimental.*` 依赖；前后端只走 SDK（档位登记是 renderer→main IPC，不是引擎接口）；平台差异只在 §4.13 的平台实现里（ADR-026）。
- **被否决的替代**：
  - *引擎围栏不动、把无沙盒操作抬到围栏外的执行进程*：P-02 决定了受围栏进程的子进程永远只能用同一份策略；且 owner 已在 U-50 选定沙盒下沉。
  - *方案 A（进出无沙盒重建引擎）*：U-50 已否。
  - *内置文件工具在引擎代码里做路径判定*：见 §4.9。
  - *只在 Environment 的派生器里加包装、不装地板*：P-08 列出的派生点大半不经 Environment，任何遗漏都是静默的无围栏执行。
  - *把作用域宽挂在 `executeTool` 入口、出问题的地方再逐个补丁*（R0 的做法）：Promise 边界丢失（B2）与 MCP / 钩子泄漏（M1）同根，逐点防漏防丢是打地鼠；改为只造给白名单工具、其余显式清空、跨边界靠句柄恢复。
  - *profile 写进主进程独写目录、引擎只读*：可行，但要新开一个受保护位置并让每次派生都读盘；`-p` 已有先例且不落盘，更简单。
  - *逐个接管 `instructions.ts` / `variable.ts` / `prompt.ts` / `skill.ts` / `filesystem.ts` 改走 Environment*：五处新 L3，且上游以后每新增一处 FSUtil 读盘都要再接管；FSUtil 构建期替换是 L1、一处、默认覆盖新增调用。
  - *用 AsyncLocalStorage 传档位*：Effect 调度器不保证透传，丢了就是静默失效。
  - *执行来源类型放 schema、文件类型从 core 引*（R1 稿）：util 在依赖图最底层（P-23），引 core 成环；镜像类型放 util，core 的 `Files` 结构上可赋给它。
  - *进程内只登记一个判定函数、重复登记抛错*（R1 稿）：每个 Location 都跑一次 `setup`（P-24），第二个项目即崩；按目录登记、可替换、随 `dispose` 注销。
  - *PTY 在 `package-manager-pty.ts` 里包、钩子按调用方文件名排除*（R1 稿）：打包后同在一个 chunk（P-26），文件名判据失配即二次包装；只在 `Module._load` 包一次。
  - **v3 修订**　以下否决仍适用于仅信任引擎自报的纪元。原先把核对粒度止于根会话的取舍由 §4.15 接替。桌面用已确认的提交与活动调用关联复核，引擎仍负责可信来源和产品策略，不声称能隔离进程内任意代码。
  - *主进程按「每次提交的纪元」核对调用属于哪一轮*：引擎进程内代码能伪称任何纪元，主进程核对纪元不比「会话是否登记过无沙盒」多挡任何东西；步骤精度放在引擎侧判定。

## 8. 拆分决定

不适用。全部产出在 alpha-code；规格在本仓 `docs/specs/`，意图在 alpha-work，均为既有所有权。

## 9. 回滚

不涉及数据迁移，档位不落盘，主进程登记只在内存。回退 = 撤回 §5 A1 那个变更（引擎进程恢复自套围栏，X1 签发恢复，FSUtil 替换行撤掉）；出网放行记录里已写入的 `"unsandboxed"` 行在回退后的版本里不被接受（该版本的校验只认 `"allow"`），按既有解析器的无效行处理，不迁移。无兼容期、无旧行为保留。

## 10. 裁决与审查结论

§4.15 取代 §4.3、§4.8、旧 F13、§6 和下方历史记录里允许只靠残留绑定或本代曾登记来解围的部分。按调用保留在途语义，结束后不沿用。单独自报步骤号仍不足以证明授权。

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| R1 按字面实现方案 B：引擎进程不再自套围栏，围栏下沉到每个子进程 | U-50 owner 原话「方案 B：沙盒下沉到子进程（会话级零重启切换）选择方案b」；P-02 |
| R2 「默认受围栏」靠引擎进程内的派生地板（逐导出函数改写 + PTY 唯一出口 + CJS 钩子），而不是逐个改派生点 | P-08、P-19；地板 + 一次性凭证让遗漏只会多套围栏，不会少套 |
| R3 受围栏三档的内置文件操作交给受围栏文件工作进程，不写路径判定 | P-05、`process-fence-profile.ts:37-45`、SPEC-stored-credentials-fence 的变体用例 |
| R4（R1 取代）档位载体：渲染端仍是每条消息的 agent；引擎端按「调用所在步骤开始时的 agent」与「子会话被子代理调用驱动时冻结的档位」判定，不读会话当前 agent；新增 `codepuppy-unsandboxed` | P-03（2.x 会话级 `switchAgent` + 忙时并入本轮）、P-22；R0 的「只看每条消息的 agent」与 2.x 不符 |
| R5（R1 修订）子会话继承驱动它的那次子代理调用的档位，在调用期间冻结；不经子代理工具建的子会话受围栏 | P-22；避免排队改档把在途子会话提权 |
| R6（v3 更新）解围按 §4.15 复核当前调用，原有根会话登记只是必要条件，自动化恒拒。复用主进程档位真源 | P-12、P-20，补 AC-10～12 |
| R7 运行期放行从「给引擎进程签扩展」改为「推送 profile 修订」，ack 在新工作进程就绪之后，裁后逐条校验存活 | P-10；已在跑的子进程不随之放宽，AC-05 末句按 owner 2026-11-30 选 (a)，见 v10 |
| R8 第三方扩展与 Location 共享进程在类型上只能受围栏 | I-09 原文「强制第三方扩展子进程在任意会话档位下始终运行在沙盒内」 |
| R9 无沙盒 agent 去掉 `external_directory` 与 `*.env` 询问，保留 `doom_loop`；四处既有白名单认它 | O2；P-21；doom_loop 归 I-70（pending） |
| R10（R1 修订）无沙盒只把它所跑命令的代理变量还原成用户原值（仅 macOS 启用策略代理时）；进程内 webfetch / websearch 与终端面板维持现状 | P-11；`server.ts:831-835` 同一做法 |
| R11（R1 订正）非 macOS（Windows / Linux）既无 OS 围栏也无策略代理，自动与无沙盒只差 agent 规则；不新增沙盒实现 | P-11、P-16；R0 称 Windows「区分代理变量」与事实不符 |
| R12 profile 只走 `sandbox-exec -p` 参数（或跳板的匿名管道），不落在任何受围栏进程可写的位置 | P-13、P-18 |
| R13 执行作用域只造给白名单内置交互工具，其它工具与内部钩子显式清空，跨 Promise 边界由不可伪造句柄恢复 | P-04、P-06、P-17 |
| R14 引擎按路径的读写盘经 FSUtil 构建期替换走受围栏读写端；直接 `node:fs` 调用点进清单守卫 | P-05、P-19 |
| R15 Auto 档内部值保留 `"allow"`，只改界面标签 | P-03：出网放行记录落盘；改值等于制造迁移 |
| R16（R2）执行来源、判定结果与文件端口的类型都定义在 `util/src/codepuppy-execution.ts`，零上行依赖；宿主另出 `fsUtil(origin)` 端口供 FSUtil 适配器用 | P-23 |
| R17（R2）判定函数按 Location 目录登记、可替换、随该 Location 的 `dispose` 注销；`session-tool` 来源带 `directory`；子会话绑定表是进程级的一份 | P-24 |
| R18（R2）子会话绑定随子代理生命周期维护：前台完成或失败时在 `execute.after` 删，转入后台保留到子会话终止事件，被打断由 `interrupted` 删；嵌套子代理的档位按绑定表递归取，不读 `context.agent` | P-25 |
| R19（R2）PTY 只在地板的 `Module._load` 里包一次（按原模块对象去重），`package-manager-pty.ts` 不改 | P-26 |
| R20（R2）白名单判据 = 工具名在 `SESSION_TOOL_NAMES` 且无命名空间；`tool.ts` 不新增同名拒绝，进程内插件顶替归 F9 | P-27 |

**owner 2026-11-30 裁决记录（原话「全部按照你的推荐。」）：**

1. **规格（已授权起草）**：owner 2026-11-30 批准为 I-71 立规格并同批改写 §1 列出的 6 份既有规格中的「全部批准」口径；已落盘 [SPEC-safety-4tier-scheme-b v0（draft）](../specs/safety-4tier-scheme-b/spec.md) 与上述六份规格修订，新增规格与 UX 仍待 owner 审批。
2. **新上游接管（已批准）**：owner 2026-11-30 批准新增 `packages/core/src/environment/environment.ts` L3 接管（[ADR-051](../../docs/decisions/ADR-051-scheme-b-subprocess-sandbox.md)）及扩展 `tool.ts`、`shell.ts`、`adapter.ts` 三处既有接管范围；[ADR-051](../../docs/decisions/ADR-051-scheme-b-subprocess-sandbox.md) 已落盘 accepted，仅登记接管授权；实施 PR 再改登记册与守卫。
3. **待验 U-1..U-4**：本次限定 S0 结果见 §2；U-1 仅最小 profile 已测，U-2/U-3/U-4 仍未验证。规格与 UX 未批前继续 `status: draft`，不提前冻结。
4. **AC-05 末句（已裁决选 (a)）**：owner 2026-11-30 采纳选项 (a) —— 改写 `SPEC-child-process-write-fence` AC-05 末句为「新开终端与新启动的连接器对新项目立刻生效，已经开着的终端或连接器需新开或重连」；本设计按 (a) 已修订 [child-process-write-fence v10](../specs/child-process-write-fence/spec.md) AC-05 与 BR-03；已有进程不静默终止。

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| 无沙盒会话能写 Code Puppy 的受保护配置（如工具策略目录），从而改变之后自动化的行为 | 跨档位的持久影响；owner 定义的无沙盒档只保留凭据保管与遮盖 | 拦它是新增限制，按原则 1 只能回到意图（建议作为 INT-safety 的 pending 项） | owner 对该 pending 项裁决 |
| 每个子进程带会话专属的出网代理凭证，解决 SPEC-tool-network-egress「分不清是谁发起」 | 方案 B 后可行（子进程各自派生） | 不在本次 AC | 出网归因再成为需求时 |
| 已放行目录按会话隔离（今天全局） | 方案 B 后可行 | 会改变 BR-08/BR-11 语义，须规格 | owner 要求会话级放行时 |
| Homebrew 围栏外通道并入地板（自动档仍需在围栏外跑 brew） | 意图提到「可淘汰 brew 围栏外特例通道」 | brew 自己套沙盒，受围栏进程里跑不了，地板解决不了这一点 | 有不经嵌套沙盒的 brew 执行办法时 |
| 退役 X1 后核对 `ui-mac/native/codepuppy-fence` addon 里只为 X1 服务的符号是否已无调用者 | 审计 OPTIONAL；可能留下死代码 | 属实现期清理，不改契约 | A1 变更的实现 |
| `plugin-package-process.ts:22`、`plugin-package-language.ts:149,321` 的 `Bun.file`/`Bun.which`/`Bun.sleep` 在 Electron Node 24 打包运行时是否可用 | 审计范围外观察，与本设计无关 | 不在本设计范围 | 另立排查 |

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 / `d9945eb250` / 全文 | agy · Gemini 4 Neon（xhigh），独立跨家族只读 | **B1** profile 落在 W3 可写区：采纳 | §4.6 改 `sandbox-exec -p`、不落盘；R12；P-13 测 `--`、P-18 | — |
| 同上 | 同上 | **B2** 作用域在 Promise 包装处丢失：采纳（与 M1 同根，按 ARCH-NOTE 合并处理） | §4.4 句柄 + `adapter.ts` 恢复；P-17；R13 | — |
| 同上 | 同上 | **B3** 引擎直读盘泄露 C1：采纳，改为结构点而非逐文件 | §4.10（FSUtil L1 替换 + ext LSP 改道 + 直接 `node:fs` 清单守卫 + 软链行为用例）；P-05 订正；R14 | 审计点名的三处 ext 调用在清单首次登记时逐条判定 |
| 同上 | 同上 | **B4** `shell:true`/`exec`/`fork`/`--` 与打包态 PTY：采纳 | §4.6 改写表与 PTY；P-19；U-3 扩大探针集 | `fork` 的 IPC 与 `ELECTRON_RUN_AS_NODE` 在 U-3 实测 |
| 同上 | 同上 | **M1** 作用域泄漏到 MCP / 钩子、Homebrew 未切换：采纳 | §4.4 白名单造作用域 + 其它显式清空 + shell 钩子清空 + 委派开关 | — |
| 同上 | 同上 | **M2** 排队改档提权 / 误撤销、未复用 `networkEgressActivity`：采纳 | §4.3 第 2 步、§4.8；R4 取代、R5/R6 修订；去掉 `unfence-revoke`；P-03 订正、P-20 | 主进程按纪元核对被否（§6） |
| 同上 | 同上 | **M3** 四处白名单遗漏：采纳 | §4.2 末四条；P-21；R9 | — |
| 同上 | 同上 | **M4** 无条件删代理变量、R11 失实：采纳 | §4.5 还原 `originalProxies`；§4.13；R10/R11 订正 | — |
| 同上 | 同上 | **M5** SPI 接线、类型与错误保真：采纳 | §4.5 util 槽位 + `registerFenceDecider` 默认 fail-closed；`spawner` 直接返回 effect spawner 服务（不另造 `SubprocessSpec`）；§4.9 errno 回传 | — |
| 同上 | 同上 | **m1** U-4 已有符号：采纳 | P-22；§4.14 标已映射；原 U-4 换成「步骤内 agent 不变」的行为待验 | — |
| 同上 | 同上 | **m2** 修订回执时序、裁后存活、AC-05：采纳；AC-05 不自行改写 | §4.7；§1 冻结前置 4；待决 4；P-10 订正（R0 推断与 E2 实测相反） | AC-05 末句交 owner |
| 同上 | 同上 | **m3** 规格版本与清单：部分采纳 | §1 改 `tool-network-egress` v3、补 `engine-config-fence` v3 等版本、补 `SPEC-plugin-helper-and-hub` | 不采纳把 `SPEC-tool-write-fence` / `SPEC-tool-permission-policy` / `SPEC-permission-risk-classification` 列入：`grep -n "档\|全部批准"` 三份均无权限档位指代（后者的「档」是风险等级） |
| 同上 | 同上 | **m4** 平台表漏 Linux、池化 MCP：采纳 | §4.13；§4.9、§4.11 ④；P-07、P-16 | — |
| 同上 | 同上 | **m5** 凭证失效边界与签发顺序：采纳 | §4.6 凭证生命周期（无 TTL，`Effect.ensuring` 注销）；§4.5 最内层签发 | — |
| R2 / `d8423525ec` / R1 改动段落 | agy · Gemini 4 Neon，独立跨家族只读 | 确认 R1 的架构决定与 AC-05 的处理方式成立 | — | — |
| 同上 | 同上 | **R2-B1** `util` 上行引用 schema / core，且 `Files` 不够 FSUtil 适配器用：采纳 | §4.3 类型移入 util、删 schema 新文件；§4.5 结构化 `ExecutionFiles` 镜像 + `fsUtil(origin)` 端口；§4.9 错误还原；§4.10 改走 `fsUtil`；P-23；R16 | — |
| 同上 | 同上 | **R2-B2** 判定函数一次性全局登记在第二个 Location 即抛错，且授权缺 `directory`：采纳 | §4.3 `session-tool` 加 `directory`；§4.4 `tool.ts` 取 `Location.Service`；§4.5 `registerFenceDecider(directory, …)` 返回注销函数；§4.8 `SessionRef` 来源；F11；P-24；R17 | — |
| 同上 | 同上 | **R2-M1** 后台、嵌套、被打断的子代理绑定：采纳 | §4.3 绑定表生命周期表与递归 `tierOf`；F13、F14；P-25；R18 | 订阅空档漏删的后果登记为 F13（不高于驱动调用的档位，仍过主进程确认） |
| 同上 | 同上 | **R2-M2** 打包态 PTY 二次包装：采纳 | §4.6 PTY 只在 `Module._load` 包一次、`WeakMap` 去重，`package-manager-pty.ts` 不改；U-3 加「`sandbox-exec` 恰好一次」；P-26；R19 | — |
| 同上 | 同上 | **R2-m1** `tool.ts` 内置判据不实：采纳（选「判据写实 + 顶替归 F9」，不在 `add` 里拒同名） | §4.4 判据；F9 扩写；P-27；R20 | `add` 拒同名不做：内置与第三方插件装载先后未核实，且挡不住 `update` 顶替 |

### 2026-12-25 权限增量审查

输入为 alpha-work 7e5b465 和 alpha-code d9022f96fe，沿用原规格冻结点。Claude Opus 指出有效映射但终点不可见时可能误拦、残留子会话绑定可能继续解围。AGY 超时且恢复未返回报告，同轮由独立 Codex 会话补审，发现联网活动可能被同根会话新档覆盖。三项在原稿均可复现。已明确适用条件与不可见边界，按步骤、工具与调用核对，并补齐三个矩阵反例。七项观察留在 INT-safety I-96～102。仅核对文档，真实结果归 #366。

上轮冻结审查 d8423525ec 的原记录保留如下。

> revise; R1 (agy gemini-4-neon xhigh) on d9945eb250 REVISE: 4 Blocker + 5 Major + 5 Minor, all dispositioned; R2 (agy gemini-4-neon) on d8423525ec confirmed R1 decisions and AC-05 framing, REVISE on 2 Blocker + 2 Major + 1 Minor introduced by R1, all adopted in §10; historical verdict retained; owner has authorized L3 and AC-05(a); draft spec and bounded S0 recorded 2026-11-30; freeze awaits spec + UX approval and remaining evidence
