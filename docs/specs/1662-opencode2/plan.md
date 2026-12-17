---
id: PLAN-1662-opencode2
title: OpenCode 2 换代 实施计划
summary: alpha-code#1662 各实施线的分段计划;含 L4(#1666)Unit B/C/E/F 与 R1 修正、整合 Unit 1(真策略进 ext、登记册握满、引擎开启回合的审阅 diff、接缝文档补记),以及并入的 Parity(v1 测过、2.x 未证明的九项行为与六个坏测试移植)与 Project config(项目配置四项缺陷)两段
supersedes: [PLAN-1662-opencode2-parity, PLAN-1662-opencode2-project-config]
kind: plan
status: active
spec: ""
design: docs/design/2026-11-08-1662-opencode2-generation-switch-baseline.md
owners: [alpha-code desktop maintainers]
last_reviewed: 2026-11-12
---

# PLAN-1662-opencode2｜OpenCode 2 换代 实施计划

由实施会话在计划阶段写,编排器核对后由同一会话实施。每个交付段一节;旧段留作证据。决定只链接、不重述;实施中偏离本段,在同一个提交里改本段。

## Unit B — named failure causes(L4 #1666:具名失败原因到桌面)

- 依据:无 spec。Issue [alpha-code#1666](https://github.com/impharaon/alpha-code/issues/1666) 正文(2026-11-10T10:35:55Z 版);裁决评论 [6737732975](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6737732975) 第 5 项、[6737930969](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6737930969)(`l1r-net-failure-settle` 归 L4)、[6756103246](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6756103246) 第 2 项(选 (b):前缀与解析函数只在契约模块定义一次)。登记册 [`codepuppy-authority-registry.json`](../../architecture/codepuppy-authority-registry.json) 的 `mcp-named-start-failures`、`mcp-net-failure-runtime`、`l1r-net-failure-settle`;[ADR-047](../../../.claude/rules/adrs/ADR-047-opencode2-engine-generation.md)「精确接管面」;[接缝冻结](../../design/2026-11-09-1662-lane-seams.md) §4「MCP 状态种类」与 I6(契约模块只许加法)。以上均取 `lane/1666-l4-takeover` @ `e71d98f171`。
- 核对:`33d68fd266` · 编排器 · 通过(实施轮裁决:invalid_url 按计划;成对接管 retry 测试;头部 / 分块超时按 v1 归 timeout;AC1 超时本段修)。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/schema/src/codepuppy-net-failure.ts` | 只加导出:MCP 非网络层的启动失败名(workspace_missing / dependency_missing / spawn_failed / handshake_timeout / auth / protocol / transport)与九个 `NetFailureLayer` 合成的登记码类型 `CodepuppyFailureCode`、`isCodepuppyFailureCode`;生产方 `withFailureCode(code, text)`,消费方 `parseFailureCode(text) → { code, text } \| undefined`(交给 L6)。前缀的字面形状只在本模块(拟定 `[codepuppy:<code>] `);解析只认登记码,普通文本、未登记的码、长得像的前缀一律 `undefined`(模块已有的 I4 纪律)。分类器只加一条规则(编排器实施轮第 3 项):`code: "Timeout"` 且不带 cause ⇒ timeout。 |
| `packages/core/src/mcp/codepuppy-startup.ts` | `StartFailure.code` 改用 `CodepuppyFailureCode` 类型:引擎侧产出一个没登记的码,typecheck 就红。 |
| `packages/core/src/mcp/client.ts` | `ConnectError.code` 改为 `Schema.declare(isCodepuppyFailureCode)`,让源头产出的码同样受登记约束(否则 connection.ts 把 `string` 交给 `StartFailure` 过不了 typecheck)。 |
| `packages/core/src/mcp/index.ts` | `failed` 与 `closed` 两个事件写 `Mcp.Status.Failed` 时,`error` 经 `withFailureCode(cause.code, …)` 加前缀(`codepuppy(#1563, #1564)` 标注块内)。`closed` 先算 cause 再写状态。`needs_auth` 不动;`Mcp.Status` 形状不变。 |
| `packages/core/src/mcp/connection.ts` | 去掉非法 URL 分支上的 `{ code: "invalid_url" }`(第 173 行),恢复成上游原样。行为不变:没有 cause 本来就不会重连,上游原文「Invalid MCP server URL: …」已经说明原因。v1 也没有给它具名(当时记作 `transport`)。这样上游 `mcp.test.ts:1891` 的逐字断言不用改,也不必接管那个 3500 行的上游测试。 |
| `packages/core/src/session/to-session-error.ts` | 新的最小接管,只动 Transport 分支(第 52–54 行):用 `classifyNetFailure(cause.reason, engineNetFailurePath(cause.reason.url, process.env))` 分类,认出了层,就给 `unreachable()` / `providerError()` 的 `message` 加该层的前缀;认不出就保持原文。`type` 与其余字段不变。 |
| `packages/core/test/codepuppy-net-failure-settle.test.ts`(新,Code Puppy 自有) | 替代 v1 的 `packages/opencode/test/session/codepuppy-net-failure-settle.test.ts`。错误来自真实的 `@opencode/ai` 路径,不是手搓:真 `RequestExecutor.fetchLayer` 请求一个已关闭的本机端口,得到 ECONNREFUSED;同一执行器的映射处理原生 DNS 失败,得到 ENOTFOUND,走 `unreachable` 子分支。另加 ai `http.ts:99` 头部计时器形状 ⇒ timeout(实施轮第 3 项),和一条无码的传输失败(不加前缀,原文不变)。 |
| `packages/core/test/codepuppy-mcp-runtime.test.ts` | AC2 加一条:在生产 `Mcp.Service.servers()` 上,缺命令 / 缺工作目录 / 被拒的远端三台的 failed 状态,经 `parseFailureCode(status.error)` 分别读出 dependency_missing / workspace_missing / tcp。AC1 断言跑完后杀掉 `hang` 进程(编排器实施轮第 4 项);`until` 的类型改为对 R 泛型,修掉本文件既有的 7 条 typecheck 错误。 |
| `packages/core/test/fixture/codepuppy-mcp-startup-stdio.ts` | 加 `CODEPUPPY_MCP_PID_FILE`:启动时写下自己的 pid,测试据此杀掉挂起的服务器,而不是等它的握手超时。 |
| `packages/core/test/session-runner-retry.test.ts`(上游测试,随源文件接管) | 第 122–129 行 `toSessionError` 那条断言写的是旧行为(ENOTFOUND / ECONNREFUSED 的逐字 message),这正是本段替换掉的行为。只改这两处期望:改为经 `parseFailureCode` 读出码 dns / tcp 和原文。 |
| `packages/schema/test/codepuppy-net-failure.test.ts` | 加用例:每个登记码都能往返;上游原文、未登记的码、像前缀却不合格式的文本都解析为 `undefined`。 |
| `scripts/north-star-guard.sh` | `UPSTREAM_EXCLUDES` 加两条:`packages/core/src/session/to-session-error.ts`、`packages/core/test/session-runner-retry.test.ts`(先例:oauth 的 page.ts 与它的测试成对登记)。 |
| `.claude/rules/adrs/ADR-047-opencode2-engine-generation.md` | 接管表加 to-session-error 一行(为什么挂不了钩子:`session.hook.retry` 的 `error` 只读;守卫;回滚;归属)。`mcp-named-start-failures`、`l1r-net-failure-settle` 从未握住表移到权威保持表,两处计数同步(32→34、15→13)。 |
| `docs/architecture/codepuppy-authority-registry.json` | `mcp-named-start-failures`:去掉 `blocked`,补机制文件与两条证明测试,lane 改为 L4。`mcp-net-failure-runtime`:补新状态用例,删掉指向接缝问题的 note。`l1r-net-failure-settle`:去掉 `blocked`,机制文件改为 `packages/core/src/session/to-session-error.ts`,补证明测试,`takeovers` 保留 v1 两条并加上 2.x 文件,lane 改为 L4。 |
| `scripts/gate-files.tsv` | `codepuppy-mcp-runtime.test.ts` 8→9;`packages/schema test/codepuppy-net-failure.test.ts` 17→新条数;v1 `packages/opencode test/session/codepuppy-net-failure-settle.test.ts`(4)按已有格式写退役注释,并新增 `packages/core test/codepuppy-net-failure-settle.test.ts` 一行。 |

### 顺序

1. **契约**:改 schema 模块与 schema 测试,同步 gate-files 的 schema 那行。跑 `packages/schema` 的 `bun test test/codepuppy-net-failure.test.ts` 和 `bun run typecheck`。
2. **MCP**:改 codepuppy-startup.ts、connection.ts、index.ts,加 runtime 测试新用例;改登记册两项、ADR 保持表一行和 gate-files 的 runtime 那行。跑 `packages/core` 的 `bun test test/codepuppy-mcp-runtime.test.ts test/mcp.test.ts`、`bun run typecheck`。反向臂:去掉 index.ts 的 `withFailureCode`,新用例必须变红,然后用 `git restore` 恢复。
3. **会话结算**:改 to-session-error.ts,加新 settle 测试,改上游 retry 测试那两处期望;同步守卫两条排除、ADR 接管行与保持表、登记册 `l1r-net-failure-settle`、gate-files 的退役与新增行。跑 `packages/core` 的 `bun test test/codepuppy-net-failure-settle.test.ts test/session-runner-retry.test.ts test/session-error.test.ts test/session-execution.test.ts test/session-runner.test.ts`、`bun run typecheck`;再跑 `packages/ext` 的 `bun test src/policy/authority-registry.test.ts`(生产那条在所有 blocked 项裁决前按设计是红的,判据是三项 id 不再出现在问题清单里),以及 `packages/ui-mac` 的 `bun test src/main/gate-file-registry.test.ts`。反向臂:去掉 Transport 分支的分类调用,新 settle 测试的前两条必须变红,然后恢复。

### 风险

- **上游测试里写死旧文本**:逐一核过。必须改的只有 `session-runner-retry.test.ts:122-129`,随接管登记。`mcp.test.ts:1891`(非法 URL 逐字)靠改 connection.ts 避开。其余断言不受影响:`mcp.test.ts:876,3445` 用的是 `stringContaining`;`session-runner.test.ts:634-641`、`session-execution.test.ts:46`、`session-error.test.ts:44,326,344` 里的传输失败不带可分类的码,或者只断言 `type`。第 3 步跑这几个文件确认。
- **前缀出现在桌面以外的地方**:模型调已失败服务器的工具时看到的文本(`index.ts:93` 的 `unavailable()`)、TUI、`codemode/tool.ts:152` 与 `step.ts:127` 的工具失败文本都会带上前缀。这是选 (b) 的固有结果;桌面由 L6 经解析函数剥掉前缀。本段不为此加代码。
- **分类器认不出 2.x 的头部 / 分块超时**:实测 `http.ts:99/124` 产出 `code: "Timeout"` 且不带 cause 的 TransportError,`classifyNetFailure` 返回 `undefined`,所以不加前缀;走 Effect 超时那条路(cause 是 `TimeoutError`)能认出 `timeout`。v1 把 AbortSignal 超时算作 `timeout`。本段按派发书只用现有分类器,不改它。若要与 v1 对齐,可以在同一模块加一条识别规则,改动一行,需编排器决定。
- **运行时形状**:测试跑在 Bun 上,生产引擎跑在 Electron utilityProcess(Node/undici)里。执行器在两种运行时下都从 cause 链取原生错误码,分类器也沿 cause 走。本段没有重测 Node 真栈(ui-mac 的真栈测试不在本段范围)。
- **基线红**:`codepuppy-mcp-runtime.test.ts` 的 AC1「ok is connected and listed while hang is still pending」在本机连跑两次都超过 Bun 默认的 5 s(3/3 个 expect 都过了,时间耗在断言之后;当时负载约 20)。新用例与它独立;实施时如果仍然红,按基线问题报告,不去修它。
- **池化连接**:`pool.ts:163/316` 交回的失败不带 cause,所以不会加前缀。Code Puppy 从不设置 `pool`(ui-mac/ext 的 src 里 0 处),因此只记作观察项。
- **文件数**:约 13 个,超出预估的 6–10,多出来的是接管、登记册、ADR、gate-files 这类机械同步。

### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| `mcp-named-start-failures` | `codepuppy-mcp-runtime.test.ts` AC2 新用例(生产 `Mcp.Service.servers()`,读出 dependency_missing / workspace_missing);既有用例「a missing working directory, a missing command, a refused remote」 | 去掉 index.ts 的前缀,`parseFailureCode(status.error)` 返回 `undefined`;去掉源头的具名分类,读出的码不对 |
| `mcp-net-failure-runtime` | 同一新用例里被拒的远端读出 `tcp`;既有用例「an auth answer stays failed」 | 不调分类器时码是 `transport`;不加前缀时读不出任何码 |
| `l1r-net-failure-settle` | `codepuppy-net-failure-settle.test.ts`:真 fetch 被拒,`type` 仍是 `provider.transport`,读出 `tcp` 和原文;原生 DNS 失败读出 `dns`,且保留 `unreachable` 文案;无码的失败原文不变、没有码 | 去掉 Transport 分支的分类调用或前缀,前两条读出 `undefined`;对认不出的失败乱加前缀,第三条变红 |
| 契约(三项共用) | `packages/schema/test/codepuppy-net-failure.test.ts` 新用例 | 解析不认登记码,往返失败;解析接受任意 `xxx:` 文本,负例变红 |

### 偏离记录

- 2026-11-12 · 分类器加一条 `code: "Timeout"` 无 cause ⇒ timeout 的规则,及对应 schema 用例 · 编排器实施轮第 3 项新授权(v1 对齐) · `a60804124d`(该提交未同步本段,在此补记)。
- 2026-11-12 · 多改 `client.ts`(`ConnectError.code` 的类型)· `StartFailure.code` 收窄为登记码后,源头的 `string` 过不了 typecheck · 本提交。
- 2026-11-12 · settle 测试加头部计时器 ⇒ timeout 一条(共 4 条)· 随实施轮第 3 项 · 本段会话结算提交。
- 2026-11-12 · 多改 stdio 夹具与 runtime 测试的 AC1 收尾、`until` 类型 · 编排器实施轮第 4 项:AC1 收尾在等 `hang` 的握手超时(收尾时长随 `timeout.startup` 走:8 s ⇒ 10.3 s,默认 30 s ⇒ 32 s);同文件既有的 7 条 typecheck 错误一并修掉 · 本提交。

## Unit C — MCP/builtin collision, subtask & attachment, command model priority, tool net-failure metadata(L4 #1666)

- 依据:无 spec。Issue [alpha-code#1666](https://github.com/impharaon/alpha-code/issues/1666) 正文(2026-11-10T10:35:55Z 版);裁决评论 [6756103246](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6756103246) 第 4 项(MCP 与内置撞名)、[6737930969](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6737930969)(`l1r-subtask-attachment-policy` E6/E7、`l1r-command-model-priority` 归 L4);编排器 Unit C 派发书(webfetch 网络失败标记要握住)。登记册 [`codepuppy-authority-registry.json`](../../architecture/codepuppy-authority-registry.json) 的 `adr041-collision-rejection`、`l1r-subtask-attachment-policy`、`l1r-command-model-priority`;[ADR-047](../../../.claude/rules/adrs/ADR-047-opencode2-engine-generation.md)「精确接管面」。以上均取 `lane/1666-l4-takeover` @ `e737b760ca`。基线:`register-policy.test.ts` 35 过;core `config/command`、`config/reload`、`schedule`、`mcp-attach`、`mcp-instructions` 共 101 过;`mcp.test.ts` 107 过。
- 核对:`6bc34b3ce5` · 编排器 · 通过(撞名按 2.x 实例测;`adr041-collision-rejection` 本轮保持 blocked、补机制与测试,整合时翻;「明确选定」取会话 `model`,依赖 L6 每次发送前把会话模型切到所选)。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/core/src/tool/mcp.ts`(新的最小接管) | **第 1 项**。注册转换里,一个发现到的 MCP 工具,如果它的有效名(沿用上游 `name(server, tool)` → `effectiveName`)已经被更早的转换注册,就拒掉它、不注册,并用层内的 fork 运行时记一条 `logError`(与 `mcp/index.ts` 的 `refuseCollisions` 同法)。标注块 `codepuppy(ADR-041)`。原因:上游 `editor.add` 是后写覆盖(`tool.ts:213,377`),转换按注册顺序执行(`state.ts:197`)。 |
| `packages/core/src/config/plugin/command.ts`(新的最小接管) | **第 3 项**。直接执行路径(第 99–103 行):命令带 agent 或 model 时读一次会话;会话已有 `model`(用户选定的)时不再 `switchModel`,其余照旧。子任务路径(第 80 行):子会话模型改为 `parent.model ?? model ?? selected.info?.model`,用户选定的模型排在命令和 agent 推荐之前。会话里有 model 时,运行器先用它、不用 agent 的模型(`runner/model.ts:79-98`),所以切换 agent 不会盖掉用户的选择。标注块 `codepuppy(#1560)`。 |
| `packages/ext/src/policy/display.ts`、`packages/ext/src/policy/index.ts` | **第 4 项**,不接管 core。在 `seal()` 已有的 `execute.after` 里(`index.ts:196`),对 error 状态调一次新的 `attachNetFailure(event)`:用 `classifyNetFailure(event.error.error ?? event.error, engineNetFailurePath(input.url, process.env))` 分类;认出了层,就在替换后的 `Tool.Error` 的 metadata 上加 `codepuppyNetFailure: { layer, code }`(v1 的键,渲染层 `tool-card-model.ts:1050` 读的就是它),原有 metadata 保留;认不出就不动。数据是结构化的,不用文本前缀。可行的依据:`ToolFailure` 继承 `Tool.Error`(`ai errors.ts:245`),所以 webfetch 保留了原因的失败(`webfetch.ts:196`)能走到 `execute.after`(`tool.ts` 的 `catchTag("Tool.Error")`);替换后的 error 的 metadata 由 `step.ts:127` 写进工具部件;display 现在就是这样写快照的(`display.ts:70-76`)。分类器从 schema 契约模块 import(相对路径,与 `display.ts:12` 引 tool-identity 同法)。 |
| `packages/ext/src/policy/policy-host.cases.ts` | 宿主图加 `SubagentJob.node`:真 `subagent` 插件需要它(`subagent.ts:73`)。 |
| `packages/ext/src/policy/register-policy.test.ts` | `setup` 加 `internal` 选项:让上游真插件和 builtins 一起、在扩展之前激活,包法同 `internal.ts:316`,插件 effect 用测试的上下文 provide,因为激活时只给 Scope(`plugin.ts:83-87`)。新增:**E6** 三条、**E7** 两条、**第 4 项**两条(见「证明」)。 |
| `packages/core/test/codepuppy-mcp-tool-collision.test.ts`(新,Code Puppy 自有) | **第 1 项**。生产 `Tool.node` + `McpTool.node`,`Mcp` 用替身(上游 `mcp.test.ts:619` 的接法)。 |
| `packages/core/test/codepuppy-command-model-priority.test.ts`(新,Code Puppy 自有) | **第 3 项**。沿用上游 `config/command.test.ts` 的宿主:真 Command、Session、Agent、SubagentJob 服务,`SessionExecution` 用 noop。 |
| `docs/architecture/codepuppy-authority-registry.json` | `l1r-subtask-attachment-policy`、`l1r-command-model-priority` 去掉 `blocked`,补机制与测试。新增 `tool-net-failure-metadata`(决定:「A tool call that fails at the network layer carries Code Puppy's classification (layer and code) in its metadata (#1572 AC4).」;takeovers 填 v1 的 `packages/opencode/src/session/processor.ts`)。`adr041-collision-rejection` 的 blocked 原因补上 MCP 与内置撞名的机制与测试,其余不动(见风险第 1 条)。 |
| `.claude/rules/adrs/ADR-047-opencode2-engine-generation.md` | 接管表加 `tool/mcp.ts`、`config/plugin/command.ts` 两行;保持表加三行、未握住表减两行,计数改为 37 / 11;`adr041-collision-rejection` 的原因同步。 |
| `scripts/north-star-guard.sh` | `UPSTREAM_EXCLUDES` 加 `packages/core/src/tool/mcp.ts`、`packages/core/src/config/plugin/command.ts`,并写明理由。 |
| `scripts/gate-files.tsv` | `register-policy.test.ts` 35 → 新条数;新增两个 core 测试的行;v1 的 `packages/opencode test/session/codepuppy-subtask-attachment-policy.test.ts`(4)写退役注释,指向 E6/E7;Unit B 写的 settle 退役注释里「webfetch 无对应用例」改为指向第 4 项的用例。 |

### 顺序

1. **第 1 项**:改 `tool/mcp.ts`、加新测试,同步守卫、ADR、登记册与 gate-files 各一处。跑 `packages/core` 的 `bun test test/codepuppy-mcp-tool-collision.test.ts test/mcp.test.ts test/mcp-attach.test.ts test/mcp-instructions.test.ts test/schedule.test.ts` 和 `bun run typecheck`。反向臂:去掉检查,「内置先注册」那条必须变红,然后恢复。
2. **第 3 项**:改 `command.ts`、加新测试,同步守卫、ADR、登记册与 gate-files。跑 `bun test test/codepuppy-command-model-priority.test.ts test/config/command.test.ts test/config/reload.test.ts` 和 typecheck。反向臂:撤掉接管,「已选定」两条与子任务那条必须变红,然后恢复。
3. **第 2 项**:改宿主(`SubagentJob.node` 与 `internal` 选项),加 E6/E7,同步登记册、ADR 与 gate-files(含 v1 退役)。跑 `packages/ext` 的 `bun test src/policy/register-policy.test.ts`,外加 `ask-deadline`、`risk`、`identity` 三个用同一宿主的测试文件,确认宿主改动没有带坏它们。
4. **第 4 项**:改 `display.ts` / `index.ts`,加两条用例,同步登记册、ADR、gate-files。跑 `register-policy.test.ts`。反向臂:去掉 `attachNetFailure` 调用,tcp 那条必须变红,然后恢复。
5. 收尾:跑 ext 的 `authority-registry.test.ts`(问题清单里只剩 blocked 项,且不含本段三项)、ui-mac 的 `gate-file-registry.test.ts`(只有原有的 3 红)、`north-star-guard.sh --print-takeover`。

### 风险

- **第 1 项的事实修正,以及登记状态**:裁决举的例子 `apply_patch` 是 v1 的名字,2.x 已改名为 `patch`(`v1-migration.bun.ts:996`)。2.x 上真正走得到的撞名是:带 `namespace: "opencode"` 注册的 17 个内置工具(`tool/plugin/{artifact,mcp-resource,opencode,schedule}.ts`)(如 `opencode_session_rename`、`opencode_worktree_create`)对上名为 `opencode` 的 MCP 服务器;`experimental_image_generate` 对上服务器 `experimental` 的工具 `image_generate`。测试用前一种。`adr041-collision-rejection` 按它现在的 blocked 原因,要等你整合时登记 L3 的 fan-out 才能翻成已握住,所以本段只更新原因、不翻状态。你想现在翻的话,说一声即可。
- **第 1 项的顺序**:内置工具的转换如果注册在 MCP 之后,上游本来就是内置赢;本段补的是「内置先注册、MCP 后注册」这一序。测试两种顺序都钉。上游 `mcp.test.ts` 里「插件在 MCP 之后覆盖 MCP 工具」那条是上游有意保留的(后写的覆盖 MCP),本段不碰,跑一遍确认。
- **第 1 项的日志**:转换是同步的,所以拒绝日志要 fork 出去写。每次重建都会再记一次,与 `index.ts` 的 `refuseCollisions` 相同。
- **第 3 项的前提**:「用户明确选定的模型」按裁决原话取会话的 `model`。2.x 上它只经 create / `switchModel` 写入(用户、命令、子任务都会写)。一个用户从没选过模型的会话,第一次跑带模型的命令后,这个模型此后也算「已选定」;这是取会话 `model` 的固有结果,也意味着桌面要在用户选模型时写入会话 model(L6 的契约,不在本段)。
- **宿主能不能跑真插件**:真 `subagent` 插件要能一路走到它自己的权限检查(`subagent.ts:145`),这需要 `general` agent 能解析、Config 可读;真 webfetch 要 HttpClient,宿主里有 `LayerNodePlatform.httpClient`。E6 用替身就证明不了「排在上游检查之前」,所以真插件激活不了时,我停下报告,不换替身。第 4 项允许退一步:换一个同样包法的内置工具(真 Effect HTTP 请求 + `new ToolFailure({ message, error })`),改动记入偏离。
- **E7 的入口**:用 `SessionPrompt.prepare`(`prompt.ts:34`,`session.ts:171` 的 `Session.prompt` 就调它),不走 `Session.prompt`,因为后者的准入外壳要 Instance,宿主里没有。物化附件就发生在 `prepare` 里。
- **第 4 项的范围**:按 v1 的做法,任何工具失败都分类,不只限 webfetch(v1 `processor.ts` 的 `failToolCall`);认不出就不加,遵守模块的 I4 纪律。被拒的调用到不了 `execute.after`,不受影响。
- **文件数**:约 11 个,在预估之内。

### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| `adr041-collision-rejection`(MCP 与内置) | `codepuppy-mcp-tool-collision.test.ts`:内置 `opencode_session_rename`、`experimental_image_generate` 先注册时,MCP 服务器 `opencode` / `experimental` 的同名工具被拒,注册表在这两个名字下放的是内置;内置后注册,结果相同;近似名 `opencode_session_renamed`(MCP)照常注册 | 去掉检查,内置先注册的那一序里 MCP 覆盖内置:名字下放的是 MCP 工具 |
| `l1r-subtask-attachment-policy` E6 | `register-policy.test.ts`,真 `subagent` 插件:① Code Puppy deny `builtin::subagent` 时,`callRaw` 得到具名拒绝,待批请求为零、子会话为零;② Code Puppy ask,且 agent 规则也对 `subagent` ask 时,第一条待批是 Code Puppy 的身份请求,拒绝后从未出现上游的 `subagent` 请求,子会话为零;③ 反向臂:不装策略时,待批的是上游 `subagent` 那一条 | 策略不在上游检查之前跑:①会建出子会话或出现上游请求;②第一条待批是上游的;③证明这个判据分得清两种请求 |
| `l1r-subtask-attachment-policy` E7 | `register-policy.test.ts`:`SessionPrompt.prepare` 带一个真文件附件,同时禁用 `builtin::read`、agent 规则 deny `read`;探针插件数到的 `execute.before` 与 `permission` evaluate 都是 0,附件字节完整;前提臂:一次真 `callRaw` 让计数加 1 | 有人把工具或权限调用接进附件物化:计数大于 0,或附件被拒;前提臂证明计数器不是瞎的 |
| `l1r-command-model-priority` | `codepuppy-command-model-priority.test.ts`:已选定 + `command.model` 时不调 `switchModel`、照常发 prompt;已选定 + agent 带模型时同样不调;未选定时用命令模型 `switchModel`(上游行为保留);子任务命令下子会话模型等于父会话选定的;父会话未选定时用命令模型 | 撤掉接管:前两条会调 `switchModel`,子任务那条拿到的是命令模型 |
| `tool-net-failure-metadata`(#1572 AC4) | `register-policy.test.ts`,真 webfetch 请求刚关掉的本机端口:调用失败,error 的 metadata 带 `codepuppyNetFailure = { layer: "tcp", code: "ECONNREFUSED" }`,且不含 URL;非网络失败(`ftp://` 被 `assertHttpUrl` 拒)不带这个键 | 去掉 `attachNetFailure`:第一条缺键;对认不出的失败乱加:第二条变红 |

### 偏离记录

- 2026-11-12 · 第 1 项的测试读「注册表在该名字下放的是哪一个」(描述区分),不执行工具、不数 MCP 调用 · Code Mode 工具(`codemode: true`,真内置与 MCP 工具都是)不能按名字直接执行(`snapshot.execute` 回「No tool named …」);Code Mode 执行的就是该名字下注册的那一个 · 第 1 项提交。
- 2026-11-12 · 第 2 项:`internal` 里同时激活上游 `AgentPlugin`(否则 `general` 子 agent 不存在,`subagent.ts` 在权限检查之前就以「Unknown agent」失败);宿主另导出 `AgentPlugin` / `SubagentTool` / `WebFetchTool` / `SessionPrompt`;E7 前提臂对 ask 回 once(拒绝会在晚注册的探针钩子之前结束调用链,数不到 `execute.before`)· 第 2 项提交。

## Unit E — hold the four gaps unit D exposed(L4 #1666)

- 依据:编排器 Unit E 派发书(四项都「握住」;owner 2026-11-09 原话见派发书);Unit D 交回 `5f147ef650`、`c04d96466d`、`658d6c1f4c`;登记册 `mcp-reconnect-backoff`、`mcp-declared-tools-before-connect` 的 note。基于 `658d6c1f4c`。
- 核对:编排器派发即核对(本段与实现同轮)。

### 改动与证明

| 项 | 文件 | 改什么 | 证明(反向臂) |
| --- | --- | --- | --- |
| 1 tools/list 401 不重试 | `core/src/mcp/client.ts`、`connection.ts` | `failure()` 把 SDK 原错误挂在 `cause` 上;导出带 SDK 提示的命名函数(原 `startFailure`,先解开 `cause`),`connection.ts:232` 的 tools/list 分支改调它 | `codepuppy-mcp-runtime.test.ts`:tools/list 回 401,15 分钟(TestClock)后仍只 1 次请求、状态带 `auth`;去掉提示 ⇒ 2 次 |
| #1645 日志不含密文 | 同上测试 | 远端配置带 `Authorization` 头,401 失败的日志不含令牌与头名 | 把令牌塞进报错原文的对照臂证明扫描有效 |
| 2 真实 Office 命令认得出随包声明 | `core/src/mcp/codepuppy-first-party-mcp.ts` | 模板里 `{workspace}` 那一位接受标记本身或绝对路径(main 自己的契约,`office-advisories.ts:188`),core 声明与 ext 授权共用这一个判断 | 随包 `tools.json` + main 写的命令形状:标记与替换后的目录都拿到声明;ext 的 `toolFacts` 给出 `codepuppy-bundled`;旧比较 ⇒ 替换后为空。之后补真 python 跑真 `server.py` 的身份对照 |
| 3 AC6 定义变了的调用响亮失败 | `core/src/tool/mcp.ts` | 调用前把提供时的定义与当前列出的同名工具比(`sameTool`,同 #1565),不同 ⇒ 具名失败、不执行 | 新测试:服务换代后同名工具 schema 变了 ⇒ 旧定义下的调用具名失败、运行时零调用;定义不变 ⇒ 执行;去掉比较 ⇒ 第一条红 |
| 4 子任务命令过工具闸 | `core/src/config/plugin/command.ts` | 建子会话前走 `subagent` 工具同一条权限路径(`ctx.permission.assert`,action 取 `SubagentTool.name`,resources 为子 agent,同 `subagent.ts:145`);Code Puppy 停用 `subagent` 时 ext 追加的 deny 规则(`catalog.ts:45`)让它被拒,core 不另写策略 | `register-policy.test.ts` 真宿主:停用 `builtin::subagent` ⇒ `/review`(subtask)具名失败、零子会话;放行 ⇒ 建出子会话;不装 ext ⇒ 建出子会话;去掉这次 assert ⇒ 第一条红 |

同步:登记册(`mcp-reconnect-backoff`、`mcp-declared-tools-before-connect` 的 note 收口;`l1r-subtask-attachment-policy`、AC6 所属条目补测试)、ADR-047 保持表、gate-files 条数与退役注释。

### 偏离记录

- 2026-11-12 · #1645「日志不含密文」未承接:按 v1 样本让拒绝方的正文带令牌,实测正文原样进了 `client.ts:280`、`:406/:412` 与 `index.ts:497` 三处日志和公开的 failed 状态文本,按派发规则不放宽断言、交回;第 1 项提交只保留 401 不重试那条 · `1cd971615e`。
- 2026-11-12 · 第 2 项另加 ext `identity.test.ts` 一条(随包 tools.json + 替换后的命令 ⇒ `codepuppy-bundled`),gate-files 该行 16 → 17 · `15b8f87095`。
- 2026-11-12 · 第 3 项另立登记册条目 `mcp-generation-changed-call`(原无 AC6 条目)· `9ddff98c34`。
- 2026-11-12 · 第 4 项同步改了自己的 `codepuppy-command-model-priority.test.ts` 子任务用例的宿主(权限 assert 放行);宿主另导出 `ConfigCommandPlugin` / `Command` / `Config` / `ShellSelect` / `ConfigSchema` · 第 4 项提交。

## Unit F — no remote text in logs or status; review diff for engine-started turns; project-wide file events(L4 #1666)

- 依据:编排器 Unit F 派发书及其补充(第 2、3 项多接管两个上游文件,owner 2026-11-12 原话经编排器转达:「同意，多接管两个上游文件，需要再唯一权威中记录多接管的内容。」);基于 `a6021d654c`。
- 核对:编排器派发即核对(本段与实现同轮)。

### 改动与证明

| 项 | 文件 | 改什么 | 证明(反向臂) |
| --- | --- | --- | --- |
| 1 远端正文不进日志与状态 | `core/src/mcp/client.ts`、`connection.ts` | 只给日志与 failed 状态用的「无正文描述」:HTTP 失败只留 `HTTP <状态>`,本地进程退出只留退出码(不带 stderr 尾巴);`client.ts:280`、`:406/412` 的日志与连接、tools/list 两处 failed 状态都用它;`index.ts:497` 记的就是这段状态 | `codepuppy-mcp-runtime.test.ts`:远端 401 正文带 `synthetic-secret-1645` ⇒ 每条日志与 failed 状态都没有它、状态仍带 `[codepuppy:auth]` 与 `HTTP 401`;本地服务器往 stderr 写令牌后退出 ⇒ 同样没有;换回当前代码 ⇒ 出现 |
| 2 引擎合成消息开启的回合也能取 diff | `core/src/session/diff.ts`(新接管) | `resolve` 接受 `synthetic` 为锚点;回合起点把 `synthetic` 与 `user` 一起算作开启回合的消息 | 新测试走真 Session 服务:`user, assistant, idle, synthetic, assistant(改 b.txt), idle` ⇒ 从 synthetic 取得 b.txt、从 user 仍得前一回合;之后再来一个 user 回合也不影响;上游原文件 ⇒ 400 |
| 3 整个项目的文件变化事件 | `core/src/filesystem/location-watcher.ts`(新接管)、新 `core/src/filesystem/codepuppy-project-watch.ts` | 主进程打开的 `OPENCODE_EXPERIMENTAL_FILEWATCHER`(0.1.26 的开关,`ui-mac/src/main/server.ts:445` 默认开、尊重用户显式关闭)为真时,再订一个 `location.directory` 的目录监视(忽略 0.1.26 的那张表 + 配置的 watcher.ignore + 家目录保护名),发 `filesystem.changed`;上游测试不设开关,行为不变 | 新测试用真临时目录:增、改、删一个文件和一个子目录里的文件 ⇒ 各有对应种类的事件;`.git/`、`node_modules/` 下 ⇒ 无;上游原文件 ⇒ 无;开关关 ⇒ 无。后端:Parcel(darwin 为 fs-events) |

同步:两条新接管进守卫清单与 ADR-047 接管表(理由「界面与当前正式版一致」,附 owner 原话与日期);登记册两条新条目(同样附原话);gate-files 新增行。

### 偏离记录

- 2026-11-12 · 第 2 项另改了 `boundaries` 的类型(加 `synthetic`),并另加「之后再来一个 user 回合」一臂;只改锚点不改回合起点时这条红 · `e27bec1704`。
- 2026-11-12 · 第 3 项的测试按「每个动作都收到对应种类的事件」断言,不断言「恰好一条」(fs-events 会把创建与写入合并或拆分,逐条计数不稳),忽略目录按「零事件」断言 · 第 3 项提交。

## Review R1 fixes(L4 #1666;Codex 审查 gpt-6-astra,编排器裁定 9 收 1 弃)

- 依据:`~/.claude/orchestration/alpha-code/1662/l4-review.r2.out`(10 项 Major)与编排器 R1 派发书;基于 `fc06971055`。每项一个提交,测试走生产代码、带实际跑过的反向臂;编排器核对后合并,不再复审。
- 核对:编排器派发即核对。

### 逐项

| # | 位置 | 修法 | 证明(反向臂) |
| --- | --- | --- | --- |
| 1 | `ext/src/policy/catalog.ts` | 工具集合变了就刷新追加的规则;执行前文档轴的 ask 必须已生效 | `register-policy.test.ts`:首个 prompt 之后才注册的 MCP 工具,文档轴 ask ⇒ 执行前有一条 Code Puppy 待批、拒绝后零执行;去掉刷新 ⇒ 直接执行 |
| 2 | `core/src/config/plugin/command.ts` | 子任务命令走完整的身份轴判定与审批(与 `subagent` 工具同一条),不只查 `subagent` 动作 | `register-policy.test.ts`:`builtin::subagent` 为 ask ⇒ `/review` 先弹 Code Puppy 的审批,拒绝后零子会话;旧检查 ⇒ 直接建子会话 |
| 3 | `core/src/tool/mcp.ts` | 定义比对挪到审批之后、真正发送之前(含恢复重试前) | `codepuppy-mcp-tool-generation.test.ts`:审批等待期间 schema 变了 ⇒ 具名失败、零发送;旧位置 ⇒ 发出旧参数 |
| 4 | `core/src/mcp/client.ts` | 重试日志与其余失败日志都用无正文描述 | `codepuppy-mcp-runtime.test.ts`:503 正文带令牌、触发重试 ⇒ 所有日志行无令牌;旧代码 ⇒ 两条重试日志带正文 |
| 5 | `connection.ts:32` / `pool.ts:163,316` | 弃:Code Puppy 从不设 `pool`(`packages/ui-mac/src`、`packages/ext/src` 中 `pool` 一词只出现在无关代码里,2026-11-12 实查) | 无 |
| 6 | `core/src/mcp/index.ts` | 重连计时器绑定失败代次,触发时复核当前状态与重试资格,旧代次的计时器作废 | `codepuppy-mcp-runtime.test.ts`:501 ⇒ 手动重连得 401 ⇒ 再过 30 s 无第三次请求;旧代码 ⇒ 第三次请求 |
| 7 | `docs/architecture/2026-11-09-1662-permission-reply-measurements.md` | 回执窗口改成实测顺序:收集到同一次回复的级联请求都到齐为止(L6 适配层等同一会话的待批集合,最长 2 s) | `permission-reply-premises.test.ts`:钉住真实事件顺序 `[target, cascade]`;按旧规则(在目标事件处截止)会漏掉级联那条 |
| 8 | `ext/src/policy/display.ts` | 终态一律以本次决策保存的快照覆盖工具自报的 `codepuppyDisplay` | `register-policy.test.ts`:插件自报伪造快照 ⇒ 终态是可信快照;旧逻辑 ⇒ 保留伪造 |
| 9 | `ext/src/policy/resolver.ts` | 写入与删除前先把旧名 selector 规范化为新名 | `resolver.test.ts`:已有 `builtin::bash`,写 `builtin::shell` ⇒ 只剩一条、不冲突;删新名 ⇒ 旧记录也没了;旧逻辑 ⇒ 两条 / 删不掉 |
| 10 | 本线新增的 core 测试 | 改用完整的 `tempGlobalLayer`,逐个检查同类写法 | 改后 `Global.make` 的 log/repos 都在临时目录(断言) |

### 偏离记录

- 2026-11-12 · #2 的判定放在扩展的 `permission.hook.evaluate`(`gate.ts` `gateWithoutToolCall`):没有工具调用来源、动作是某个工具权限名的请求,按该工具的身份轴判定(deny 具名拒绝;ask 带 Code Puppy 身份信封并 holdAsk);core 的 `command.ts` 只改注释。这样 core 不写第二份策略 · `155a095c76`。
- 2026-11-12 · #3 不改 `Mcp.callTool` 的入参(上游 `mcp.test.ts` 逐字断言它):审批后、发送前的比对在 `tool/mcp.ts`;恢复会话后的重发在 `mcp/index.ts` 以首次发送时的定义为基准比对;`codepuppy-mcp-tool-generation.test.ts` 改为真 MCP 服务 + 真 stdio 服务器 · `06ea8ab4db`。
- 2026-11-12 · #10 的反向臂把 Global 换成只设 data 的版本跑过一次,log / repos 落到真实数据目录;两个目录早已存在(2026-07-06 创建,修改时间未变),mkdir 是空操作 · `547a5d1963`。
- 2026-11-12 · #9 顺带改了 `register-policy.test.ts`「a saved deny under the v1 name…」的夹具:store 的写入现在一律存新名,v1 留在盘上的文档改为直接写盘再读 · #9 提交。

## Integration unit 1 — 四条线接成一个产品:真策略进 ext、登记册握满、引擎开启回合的审阅 diff、接缝文档补记(#1662 整合)

- 依据:编排器派发书 `~/.claude/orchestration/alpha-code/1662/INT-unit1.full.md`(四项验收);[接缝冻结](../../design/2026-11-09-1662-lane-seams.md) I3、I6、§4;登记册 [`codepuppy-authority-registry.json`](../../architecture/codepuppy-authority-registry.json) 11 条 blocked 的 `blocked.options`;[ADR-047](../../../.claude/rules/adrs/ADR-047-opencode2-engine-generation.md)「精确接管面」「权威保持表」、决策 5;裁决 [#1666 评论 6737732975](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6737732975) 第 6 条(`adr041-history-display-conversion` 选 (a))、[6737930969](https://github.com/impharaon/alpha-code/issues/1666#issuecomment-6737930969) 第 1、2 条(`l1r-naming-resume`、`l1r-telemetry-credential` 归 L5);引擎侧 synthetic 锚点 `e27bec1704`。以上均取 `engine/1662-opencode2` @ `df748c16e7`。基线(bun 1.4.4):ext 里装载 `plugin.ts` 的 9 个测试文件 135 过 / 0 败。
- 核对:`e12a3be979` · 编排器 · 通过(规模按约 3 小时一段接受,顺序 3 → 1 → 2 → 4、每项一个提交;setup-order 改宿主 + 子进程接受;`l1r-output-caps` 按 max output 的证明登记,并把该条决定文字收窄到所证明的:输出上限由 Code Puppy 施加、temperature 不动;旧 400 夹具与构建期改写的引用按计划)。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ext/src/plugin.ts` | 第 1 项:`registerPolicy` 改从 `./policy/index.ts` import;注释去掉「桩」说法 |
| `packages/ext/src/policy-stub.ts` | 第 1 项:删除 |
| `packages/ext/src/plugin-setup-order.test.ts` → 宿主 + 新 `plugin-setup-order.cases.ts` | 第 1 项:原断言原样搬进 `.cases.ts`,`mock.module` 目标改为 `./policy/index.ts`;`.test.ts` 起独立 `bun test` 子进程跑它并判 `N pass / 0 fail`(同 `sidecar-env-otel` 的宿主写法)。原因见风险 R2 |
| `packages/ext/src/plugin-host.harness.ts` | 第 1 项:`recordingContext` 的列表类调用回真宿主的形状(`tool.list` → `[]`、`plugin.list` → `{ data: [] }` 等),让 `registerPolicy` 的真代码在记账 Context 上跑得通;真宿主 `activate` 先装上游内置 agent 插件(`packages/core/src/plugin/agent.ts` 的 `AgentPlugin`,`policy/policy-host.cases.ts` 用的同一个),与生产「内置插件先于 ext」一致,策略的 `agent.get` 才找得到调用所属 agent |
| `packages/ext/src/plugin-host.test.ts` | 第 1 项:直接触发 `execute.before` 却从没注册过的工具名(`websearch`、`exa_web_search_exa`、`codepuppy_dispatch` 等),按生产的方式注册(内置 / MCP 命名空间),让策略认得出身份、放行给后面的钩子去判;新增真宿主用例「权威 · 工具策略(I3)」(见证明) |
| `packages/ext/src/cloud-websearch-kill.test.ts`、`cloud-vision.test.ts` | 第 1 项:同上,真宿主用例里点名的工具(`cloud_web_search`、`codepuppy_vision` …)按生产形状登记,断言不动 |
| `packages/ext/src/project-config.test.ts` | 第 1 项:`tool.execute.before` 的条数从 1 改为 3(策略头、ext 自己、策略尾),仍证明项目扇出一条没注册 |
| `packages/ext/src/context-injection.test.ts` | 第 1 项:策略注册了 `session.prompt`(分类为载上下文,`context-injection.ts:643`),补它的咽喉:真宿主跑策略的 prompt 钩子,送出的每个字符串等于输入;已知的坏(prompt 钩子多塞一段)被点名;`THROATED` 加入 `session.prompt` |
| `scripts/gate-files.tsv` | `context-injection.test.ts` 行条数随新增用例改(41 → 42);别的行条数变了同步 |
| `packages/ui-mac/src/engine-adapter/v1-shapes.ts` | 第 3 项:`turnAnchor` 遇到 idle 之后由引擎 synthetic 开启的回合,回 `{ from: <synthetic id>, attach: <同一 id> }`;函数注释改成现状 |
| `packages/ui-mac/src/engine-adapter/turn-diffs.test.ts` | 第 3 项:假上游的 diff 判据改为与引擎一致(`user` 或 `synthetic` 可作 from,`e27bec1704`);「通知在 idle 之后自己开回合」改断言为从通知取 diff、面板读得到;F2 legacy 那半改断言为从 synthetic 取 diff;夹具里旧引擎录下的 `fromSynthetic` / legacy 400 不再当作引擎现状断言 |
| `docs/architecture/codepuppy-authority-registry.json` | 第 2 项:下表 11 条补 `mechanism` 与 `tests`、去掉 `blocked`;`adr041-history-display-conversion` 的 `takeovers` 加 `packages/core/src/database/v1-migration.bun.ts`,阶梯写「构建期改写(等同接管)」 |
| `.claude/rules/adrs/ADR-047-opencode2-engine-generation.md` | 第 2 项:「精确接管面」加一行 `v1-migration.bun.ts` 构建期改写(为什么挂不了钩子 / 守卫 / 回滚 / 归属 L5 #1667,依据 R14 与上面第 6 条裁决);「权威保持表」摘要改为已握住 52 项、未握住 0 项 |
| `docs/design/2026-11-09-1662-lane-seams.md` | 第 4 项(只加不改):§4 环境变量行补 `CODEPUPPY_POLICY_ACCOUNT`、`CODEPUPPY_EXT_BUNDLED_MANIFEST`、`CODEPUPPY_OFFICE_MCP_MANIFEST`(写方 `ui-mac/src/main/server.ts:492,500,503`,读方 ext policy / core);I6 补 L4 加的导出 `withFailureCode`、`parseFailureCode`、`isCodepuppyFailureCode`、`McpStartFailureCode`、`CodepuppyFailureCode`;新增 I11' 一节(暂存附件部件,`packages/ext/src/staged-attachment-part.ts`;L6 发、L3 认;裁决 #1665 评论 6737733672);main 写的 2.x 配置顶层键清单(`codepuppy-config-injection.ts:133-144` 与显式文件层的 `skills`、`commands`) |
| `docs/specs/1662-opencode2/plan.md` | 本段;frontmatter `summary` 加上本段 |

第 2 项逐条(机制文件;证明测试,名字在实施时从文件逐字取):

| 登记 id | 机制文件 | 证明测试 |
| --- | --- | --- |
| `adr033-decision-receipt` | `packages/ui-mac/src/engine-adapter/permission-replies.ts` | `permission-reply.test.ts`:收据形状 + 反向臂(无合成收据)、陈旧快照 409 两条、幂等重放、reject 连带收据 + 反向臂(只列目标) |
| `adr041-collision-rejection` | `packages/ext/src/plugin-fanout.ts`(阶梯写明另三处:core MCP 接管两处、Browser 钉) | `plugin-host.test.ts` ADR-041 冲突、改 / 删两条;`codepuppy-mcp-runtime.test.ts`「a.b/x and a_b/x share an effective name…」;`codepuppy-mcp-tool-collision.test.ts`「builtins registered first…」;`codepuppy-browser-tool-names.test.ts` 两条 |
| `adr041-history-display-conversion` | `packages/ui-mac/engine/v1-migration-transform.ts` | `engine-v1-history-display.test.ts`:套改写 ⇒ 快照在 `state.metadata.codepuppyDisplay`、反向臂(上游原样 ⇒ 全丢)、上游原文变了 ⇒ 抛错 |
| `adr035-websearch` | `packages/ext/src/cloud-websearch-kill.ts` | `plugin-host.test.ts` 联网搜索准入(L5r)、不在 kill-switch 照常放行、云工具准入;`cloud-websearch-kill.test.ts`「#1507 AC1:搜网拒绝理由…」与「放行覆盖不了 kill-switch(2.x 真宿主)」两条 |
| `l1r-platform-credential-header` | `packages/ext/src/platform-credential-header.ts` | `plugin-host.test.ts`「P6 / S5:…」 |
| `l1r-output-caps` | `packages/ext/src/platform-output-cap.ts`(阶梯带上 `byok-output-cap.ts`) | `plugin-host.test.ts`「P5:…」两条 |
| `l1r-naming-resume` | `packages/ui-mac/src/main/naming-migration-db.ts` | `naming-before-v1-conversion.test.ts`「#1569 会话库改名先于 v1 → 2.x 转换…」(cases 含生产顺序与反向臂) |
| `l1r-telemetry-credential` | `packages/ui-mac/src/main/sidecar-env.ts` | `sidecar-env-otel.test.ts` 原样、反向臂两条 |
| `l1r-review-turn-supply` | `packages/ui-mac/src/engine-adapter/v1-shapes.ts`(阶梯写回合边界取 diff 的 `events.ts` / `routes.ts`) | `turn-diffs.test.ts`「事件流 → 冻结归约器 → turnDiffsOf…」、「反向臂:不在回合边界取…」、第 3 项改过的那条 |
| `hub-install-ask` | `packages/ext/src/hub-tools.ts` | `plugin-host.test.ts`「权威 · 定制中心安装(I10)…」;`hub-tools.test.ts`「hubInstallEvaluate:…」「规则被绕过…」 |
| `sidecar-stop-drains` | `packages/ui-mac/src/main/sidecar-stop.ts` | `sidecar-stop.test.ts`「线上只发 { type: "stop" }…」、「#1647 AC2 a hung engine close…」 |

### 顺序

1. **第 3 项**(独立、最小):`v1-shapes.ts` + `turn-diffs.test.ts` 一个提交。跑 `packages/ui-mac` 的 `bun test src/engine-adapter/turn-diffs.test.ts`、`bun run typecheck`;手动反向臂(见证明)。
2. **第 1 项**:接线与全部测试适配同一个提交(只换 import 会让 24 条变红,不能分开落)。跑 `packages/ext` 里 9 个装载 `plugin.ts` 的文件(逐个点名)+ 新 `.cases.ts`;`plugin-setup-order.test.ts` 与 `src/policy/register-policy.test.ts` 同一次调用(前者在先)跑一次,证明 mock 不外泄;`bun run typecheck`;`bun ./scripts/build.ts`(产物在已忽略的 `dist/`,证明策略能打进自包含 bundle);`bun scripts/context-injection-inventory.ts --check`;手动反向臂(见证明)。
3. **第 2 项**:登记册 + ADR-047 一个提交。先逐个跑上表点名的测试文件(ext / ui-mac / core 各自目录),全绿才登记;任何一条红或证明不了那项决定 ⇒ 该项保留 blocked 并交回。再跑 `packages/ext` 的 `bun test src/policy/authority-registry.test.ts`。
4. **第 4 项**:接缝文档一个提交。证据命令见证明;`python3 scripts/check-doc-links.py` 判改动的 Markdown。

每个提交把本段的偏离记录一起改。全部用 `~/.bun-versions/1.4.4/bin` 在 PATH 首位;ext 有 `bunfig.toml` 预载隔离 HOME / XDG,ui-mac 的引擎类测试自带沙箱,不碰 `~/.local/share/opencode`。

### 风险

- **R1 第 1 项比预期大(已实测)。** 计划阶段用一个临时预载(`/tmp` 下,`Bun.plugin` 在装载时把 `plugin.ts` 的 import 换成真策略,不改工作树)跑上面 9 个文件里的 8 个:**110 过 / 24 败,分布在 6 个文件**。原因五类,都是测试宿主缺生产事实或写着桩时代的计数,没有一条指向策略或 ext 生产代码的缺陷:① 记账 Context 的 `tool.list` 不是数组(context-injection ②/③a/③a″、project-config 共约 10 条);② 真宿主没有内置 agent ⇒ 策略 `agent.get` 报 `Agent not found: build`(P1、I10、codepuppy_access、待批回复等);③ 用例对没注册的工具名直接触发 `execute.before` ⇒ 策略按「未知身份默认拒」(已登记的决定 `tool-policy-unknown-identity`)先拒(websearch、cloud_web_search、codepuppy_vision);④ 计数断言(project-config);⑤ 策略新注册的 `session.prompt` 没有咽喉(context-injection ②,该测试注释原文即预言了这种红)。把 ① 修掉后复测 context-injection + project-config:57 条里剩 3 败,与上面分类吻合。整段预计约 3 小时,而派发预期 90 分钟;适配只改测试与 harness,一旦某一类要动策略(L4 冻结)或 ext 生产代码 ⇒ 停下交回。
- **R2 `mock.module` 外泄(已实测)。** bun 1.4.4 下,一个测试文件的 `mock.module` 会作用于同一次 `bun test` 里之后的所有文件,连已 import 的模块也被改绑(`/tmp` 三文件对照:a 里 mock,b 里读到的是 mock)。原样把 setup-order 的 mock 改指 `./policy/index.ts`,同一次运行里排在它后面的 ext 文件(含 `policy/*.test.ts` 与门里的 `bun test src`)就拿到空策略。所以搬进子进程。
- **R3 登记的每一条都要在整合树上真绿。** 名字存在只是判官的下限;第 2 项在第 1 项之后做,ext 的证明测试(P5、P6、I10、websearch、冲突)是在真策略下跑绿的。`l1r-output-caps` 的决定文字写着 temperature / max output:v1 只断言 temperature 不被改动(锚点 `e56ae0c036` 的 gate 行 7、16);登记按 max output 的证明,决定文字不改,作为观察交回。
- **R4 第 3 项的夹具是旧引擎录的。** `parity.json` / `continue.json` 里从 synthetic 取 diff 的 400 录于 `e27bec1704` 之前;引擎侧新行为由 `packages/core/test/codepuppy-session-diff-synthetic.test.ts` 在真 Session 服务上证明,适配器测试只证明适配器发出 `from=<synthetic>` 并把结果挂上。不重采样:采样器整份重写 `parity.json`,别的适配器测试也读它。
- **R5 慢测试。** `engine-v1-history-display.test.ts` 两条各带 300 s 超时(真引擎);只跑一次。
- **R6 构建期改写登记为等同接管,依据是 R14 与上面第 6 条裁决,不挂 owner 原话**(没有对应原话;Unit F 那两条的 owner 原话不适用于它)。

### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| 1 真策略进 ext | `plugin-host.test.ts` 新增「权威 · 工具策略(I3)」:真宿主装 ext 默认导出,一个由旁路插件注册、带调用计数的工具,经生产 `createToolPolicyStore` 写入 `disabled` ⇒ 调用具名拒绝(含 canonical 身份)、计数 0;同一记录下不装 ext ⇒ 执行、计数 1。手动反向臂:把 `plugin.ts` 的 import 指回一个空的 `registerPolicy`(被删桩的内容)跑这条 ⇒ 红,再 `git restore`。另:9 个装载 `plugin.ts` 的文件 + 新 cases 全绿 | 没接线 ⇒ 被停用的工具照样执行,计数为 1 |
| 1 setup 顺序 | `plugin-setup-order.test.ts` → cases 子进程 `1 pass / 0 fail`;与 `policy/register-policy.test.ts` 同次运行仍全绿 | 把 `seal()` 挪到扇出之前 ⇒ cases 红;mock 若外泄 ⇒ register-policy 的 B 组红 |
| 2 登记册握满 | `authority-registry.test.ts`「the production registry…」由红(列出 11 条 blocked)变绿;上表点名的测试文件逐个跑绿;判官对合成登记册的各条规则已有红臂 | 任何一条留 blocked、机制文件或测试名不在 ⇒ 生产那条红并点名 |
| 3 引擎开启的回合有审阅 diff | `turn-diffs.test.ts`「通知在 idle 之后自己开回合」:发出一次 `from=<synthetic id>`、`turnDiffsOf` 读到改动;F2 legacy 同理。手动反向臂:`turnAnchor` 改回遇 idle 回 `undefined` ⇒ 两条红(零请求、面板空),再 `git restore` | 不从 synthetic 取 ⇒ 不发请求,面板「没有改动」 |
| 4 接缝文档补记 | 命令输出:三个环境变量的写方与读方 `grep`;五个契约模块导出与恢复提交 `8b970a62f5` 的差集;`packages/ui-mac` 的 `config-injection-throat.test.ts` 绿(它在 `:190-193` 把 2.x 键映射到登记簿已声明的引用,所以 ext 登记簿不需要加键);`context-injection-inventory.ts --check` 无差异;`check-doc-links.py` 通过 | 文档类,不写断言措辞的测试 |

### 偏离记录

- 2026-11-12 · 第 3 项:`turnAnchor` 只改「idle 之后的 synthetic」那一支;synthetic 之前既无 user 也无 idle(会话以 synthetic 开头)仍回 `undefined`,不扩到 AC 之外 · `b32116b2bc`。
- 2026-11-12 · 第 1 项:`plugin.ts` 的 import 写成 `./policy/index`(与该文件其余 import 同样不带扩展名);`plugin-setup-order.cases.ts` 的 mock 目标随之是 `./policy/index` · 第 1 项提交。
- 2026-11-12 · 第 1 项另改两处计划没点名的断言,都是真策略多注册的钩子让「最后一个 / 只有一个」不再成立:`cloud-websearch-kill.test.ts` 跨 Location 那条自带的 Context 原先取「最后注册的」execute.before 与 mcp.transform(此刻是策略的尾),改为按宿主的链依次跑全部 execute.before、依次喂全部 mcp.transform,工具表给出被问的工具;`context-injection.test.ts` ② 的 `session.context` 上有策略的目录闸 + ext 的组装回调两条,断言改为两条、组装回调取最后一条,其余三条请求钩子仍须是同一个回调 · 第 1 项提交。
- 2026-11-12 · 第 1 项:I10 用例另需宿主里有 main 注入的 `codepuppy-automation-standard` agent(策略按调用所属 agent 读规则),用一个旁路插件按生产形状建出;云工具准入那条加断言拒绝来自主权闸(`is unavailable`),防止它因策略的「未知身份」而假绿;新增 I3 用例的探针工具在装 ext 之前注册(同内置插件),策略认作 `builtin::probe_tool` · 第 1 项提交。
- 2026-11-12 · 第 1 项:`gate-files.tsv` 的 `context-injection.test.ts` 行在基线就是 41 而文件实跑 36(已过期,属 unit 2 那一类),按本提交实测改为 37;`cloud-websearch-kill.test.ts` 行 47 对实跑 30 同样过期,本段没改它的条数,留给 unit 2 · 第 1 项提交。
- 2026-11-12 · 第 2 项:`l1r-output-caps` 的决定文字按编排器核对收窄,但不写「temperature 不动」—— 实查 OpenCode 2 上没有任何测试断言 temperature(`grep temperature` 在 ext 的 P5 与两个 cap 测试里零命中),写上就比证明宽;改为只说输出上限,`note` 记下原因 · 第 2 项提交。
- 2026-11-12 · 第 2 项:同步更正 4 条的 `lane`(`adr041-history-display-conversion`、`l1r-naming-resume`、`l1r-telemetry-credential` 归 L5,`l1r-review-turn-supply` 归 L6),按的是 #1666 两条裁决与实际交付方;`sidecar-stop-drains` 的证明名取不含转义引号的子串(判官按子串比对) · 第 2 项提交。
- 2026-11-12 · 第 4 项:三个环境变量与 main 写的 2.x 顶层键各记成 §4 表的新一行(不改原有行);I11' 记成 §3 末尾的新一节;I6 补记里失败码的读方实查只有 L6 适配层(`engine-adapter/v1-shapes.ts`),main 不读,按实写;frontmatter 不动 · 第 4 项提交。
- 2026-11-12 · 跟进(编排器派发「定制中心安装是否问两次」,先量后修):真宿主 + ext 生产默认导出 + 真策略 + 真权限服务 + 随包清单核验(同打包版),一次 `codepuppy_hub_install`:全权档 `build` 1 次(安装那一问);逐次询问档 `codepuppy-ask` **2 次**(先是策略在调用时按插件类默认问一次、不带安装详情,再是 I10 那一问);自动化 `codepuppy-automation-standard` **先问 1 次**、再被 I10 拒。修法只在 `policy/index.ts`:经清单核验的 ext 自有 `codepuppy_hub_install` 不在调用时 `confirm`(仍先 `decide`、仍 `pin`),由它自己的 I10 assert 在求值钩子里按该工具身份轴判定(`gateWithoutToolCall`)并带安装详情;身份不符的同名工具照常在调用时问。修后:1 / 1 / 0(自动化具名拒绝),回「始终允许」后下一次照样问。证明进「权威 · 定制中心安装(I10)」(改为真权限服务宿主)并新增身份不符那一臂;反向臂实跑:恢复调用时 confirm ⇒ 用例红。顺带:`30b9a679f8` 删了 `packages/ext/test/isolated-env.ts`,`plugin-setup-order.test.ts` 改指 `scripts/test-isolation/env`(同 `plugin-process-singleton.test.ts`) · 跟进提交。

## Parity — v1 测过、2.x 还没有证明的行为(原 PLAN-1662-opencode2-parity)

由实施会话在计划阶段写,编排器核对后由同一会话实施。每项一节;决定只链接、不重述;实施中偏离某节,在同一个提交里改那一节。

- 依据:Issue [alpha-code#1662](https://github.com/impharaon/alpha-code/issues/1662)(正文 updatedAt 2026-11-12T06:42:12Z);派发书 `par-parity`(九项 + 六个坏测试);owner 2026-11-09 原话(编排器转述):「不可以因为 opencode 更新把经 codepuppy 拿回的唯一权威再封掉」。v1 的位置一律取 `origin/alpha` @ `9ca7514ca7`;退役注释在 `scripts/gate-files.tsv`(第 192–213、358–378 行一带)与 [upstream-upgrade-readiness 计划的 I-09 段](../upstream-upgrade-readiness/plan.md)。基点 `lane/1662-parity-proofs` @ `ab31da3d24`。
- 核对:`a1dcc2f276` · 编排器 · 通过(续派发书「IMPLEMENT plan a1dcc2f276」:先实测再定,实测不成立的项不提交证明;第 3 项 E4、第 8 项按裁决修;第 1–2、5 项先报告;第 4 项只写接缝前提探针;按组交回)。

### 共用约定

**判法**。每项二选一:(a) 2.x 上机制存在 ⇒ 写一条走生产代码的证明测试,带「已知的坏」臂,登记(Code Puppy 的决定进 `docs/architecture/codepuppy-authority-registry.json`;测试文件进 `scripts/gate-files.tsv`,条数用 `bash scripts/bun-test-floor.sh =N` 实测)。(b) 不成立 ⇒ 停在这一项,报告 2.x 实际做了什么(真跑出来的输出)、用户能看到的后果、最小的接法(插件钩子 / main / 适配层 / 具名接管)。**不实现新接管,不提交断言坏行为的测试,不弱化、不伪造证明。** (b) 的实测探针写在工作树里跑,跑完删除,不进提交;回执给出命令与输出。

**下面每节的「2.x 现状」是读码结论,不是实测**。实施时先实测;实测推翻读码,按实测走,并在该节「偏离记录」写明。

**三种证明宿主**(都已在仓里,不新造框架):

| 代号 | 宿主 | 用在 |
| --- | --- | --- |
| H1 | `packages/ext/src/policy/policy-host.cases.ts`:进程内真 OpenCode 2(Plugin、Tool、Permission、Agent、Session、SessionPrompt、命令插件),ext 的 `registerPolicy` | 第 3 项 |
| H2 | ui-mac 引擎沙箱:`test-component/engine-sandbox.ts` + `engine-server-options.ts` + `engine/engine-embed.ts`(打包 sidecar 嵌的同一个入口),`.cases.ts` 由同名 `.test.ts` 起独立 `bun test` 子进程;模型桩沿用 `engine-session-turn.cases.ts` 的本机 OpenAI 兼容桩;配置来自生产 `injectCodePuppyConfig`(同 `codepuppy-config-injection-engine.cases.ts`) | 第 5–9 项、B4–B6 |
| H3 | `packages/core/test` 里上游 websearch 测试(`tool-websearch.test.ts`、`plugin/websearch.test.ts`)的同款装配:真 `WebSearchTool` + 真 `WebSearchExa` + 真 `WebSearch` 服务,只把 HttpClient 换成回放仓内实抓件(`docs/verification/2026-09-24-1445-exa-mcp-response-shapes/results/`) | 第 1、2 项 |

H3 不用 H2 的理由:Exa 端点是编译期常量(`packages/core/src/plugin/websearch/exa.ts:9`),沙箱引擎没有把它改指本机的接缝;被判的是「响应体 → 模型面文字」,这一段在 H3 里全是生产代码。

**每个提交后**跑:本项新改的测试、`packages/ui-mac` 的 `bun test src/main/gate-file-registry.test.ts src/main/old-name-scan.test.ts`(`gate-files.tsv` 在旧名扫描面里)、动了登记册就跑 `packages/ext` 的 `bun test src/policy/authority-registry.test.ts`。一项一个提交;变异实测结果写进提交信息,用 `git restore` 还原。

---

### 第 1 项 — `#1449` AC1:Exa 返回 `isError: true` 不当成搜索结果

- **v1 在哪里握住**:`git show origin/alpha:packages/core/src/tool/websearch.ts` 的 `parseResponse`(认 `isError` ⇒ `WebSearchFailure(provider_error)`)与 legacy `packages/opencode/src/tool/mcp-websearch.ts`;测试 `packages/core/test/codepuppy-websearch-failure.test.ts`(26)、`packages/opencode/test/tool/codepuppy-websearch-failure.test.ts`(45),判据是「HTTP 200 SSE + isError:true ⇒ 具名 error(不是结果、不是 NO_RESULTS、不是通用文案)」。
- **2.x 现状(读码)**:上游 `exa.ts:16-24` 的 `McpOutput` 没有 `isError` 字段,Effect Schema 的 Struct 默认忽略多余键,所以照样解码;`exa.ts:44-45` 取第一段文本交给 `parseResults`(`:51-69`),它只认带 `URL:` 行的块。三条实抓的 in-band 错误文本(`arms.json` 的 `inband-*`,例如 `web_search_exa error (401): Invalid API key…`)都没有 `URL:` 行 ⇒ 结果为空 ⇒ `packages/core/src/tool/plugin/websearch.ts:151-161` 给模型 `NO_RESULTS`(「No search results found. Please try a different query.」)。字面上「原文不会被当成结果」成立,但模型看到的是「搜了、没搜到」,正是 v1 判据明令排除的那一句(`not.toBe(NO_RESULTS)`)。
- **可达性(未实测的前提)**:Code Puppy 默认走 keyless Exa(`packages/ext/src/plugin.ts:73-74`、`:304-306`),sidecar 剥掉 `EXA_API_KEY`(`packages/ui-mac/src/main/sidecar-env.ts:9`),所以「无效 key」这一臂经环境变量到不了;另两条实抓是协议错误,我们固定的调用发不出来。keyless 下 Exa 的上游故障是否也走 in-band `isError` 没有实抓件。回执里写明这一点,不替它下结论。
- **预判:(b)**。
- **实测**:H3 探针,回放三条 `inband-*` 实抓件,记下模型面文字与工具结果类型;同一探针加一条真结果实抓(`success-arm-sample.log`)当对照,证明这条链是活的。
- **最小接法(报告用,不实现)**:① 接管上游 `exa.ts`:`McpOutput` 加可选 `isError`,为真时以 `RequestError` 失败(约 5 行,进 north-star 例外与 ADR-047 接管表)——推荐;② ext 的 `websearch.transform` 用 `editor.remove("exa")` 换上 Code Puppy 自己的 exa 供应商 —— 等于在本仓新增一份可执行的 web search 副本,第 9 项的普查要多登记一份,代码也更多;③ ext 的 `execute.after` 只看得到解析后的空结果,看不到 `isError`,不可行。
- **登记**:无(不成立的项不写登记册;登记册判官不允许 blocked 条目)。回执里另列:登记册 `adr035-websearch` 的 decision 写着「Web search fails honestly (E7)」,在本项实测为 (b) 时它与事实不符,交编排器处置。
- **规模**:探针约 60 行,30 分钟;无提交。

### 第 2 项 — `#1445` AC1:「没搜」与「搜了、没搜到」对模型可区分

- **v1 在哪里握住**:同上两份传输;测试 `packages/core/test/codepuppy-websearch-nokey-outcomes.test.ts`(22)、`packages/opencode/test/tool/codepuppy-websearch-nokey-outcomes.test.ts`(23)。无 key 路径的三种结局 —— C(429 限流)、D(200 + 非 `isError` 的 246 字额度提示,`ticket-payload.json`)、Z / Z2(真零命中)—— 在模型面两两不同;D 是把 vendor 原文逐字交给模型。
- **2.x 现状(读码)**:C ⇒ `filterStatusOk` 失败 ⇒ `RequestError` ⇒ 「Web search rate limited (HTTP 429)」,与零命中不同;kill-switch ⇒ ext 的 `execute.before` 拒,文字是 Code Puppy 的拒绝理由(已有 `plugin-host.test.ts`「权威 · 联网搜索准入(L5r)」),与零命中不同;Z、Z2 ⇒ `NO_RESULTS`;**D ⇒ 没有 `URL:` 行 ⇒ `NO_RESULTS`,与 Z 同一句**;第 1 项的 in-band 错误也落到同一句。
- **预判:(b)**(D 与第 1 项的 B 臂);C 与 kill-switch 成立。
- **实测**:同一个 H3 探针加 C、D、Z、Z2 四份实抓件,输出一张「结局 → 模型面文字」表;kill-switch 那一格引用已有的 `plugin-host.test.ts` 用例,不重写。
- **为什么不提交「成立的一半」**:只钉 C / kill-switch / Z 两两不同,会让这道闸看起来绿,而缺的恰好是 D 那一格。按派发书,这一项整体报告。
- **最小接法(报告用)**:改动点同第 1 项的 `exa.ts`。2.x 的结果结构(`WebSearch.Result`:url / title / content)没有放原文的位置,D 该以什么形状到模型面是一个设计选择(v1 AC3 已排除按关键字认文案),需要裁决,本线不选。
- **规模**:并在第 1 项的探针里;无提交。

### 第 3 项 — 三档权限端到端映射到 2.x Permission(R1–R12),两条委派入口与直接路径同判

- **v1 在哪里握住**:`packages/opencode/test/permission/codepuppy-tier-tool-matrix.test.ts`(28,方案 `docs/design/req236-permissions-and-provenance.md` §2.2 R1–R12 逐格)、`codepuppy-composer-tiers.test.ts`(4,真 `injectCodePuppyConfig` → 真 Agent → 真 `Permission.ask`)、`codepuppy-tier-delegation.test.ts`(20,E1–E4 四条入口);v1 机制是注入的 `codepuppy-ask` / `codepuppy-readonly` agent 加 v1 `session/prompt.ts` 里 E2/E4 的 `askDelegation`。
- **2.x 现状(读码)**:三档的载体仍是注入的 agent,动作名已是 2.x 的(`packages/ui-mac/src/main/codepuppy-config-injection.ts:374-433`:`shell`、`subagent`、`mcp:*` / `plugin:*` ask)。已有的 2.x 证明只到规则层的片段(`register-policy.test.ts` 的 I9、document / ruleset 轴、`/review` 三态),没有「真注入 → 2.x 引擎」逐格。两条委派入口:
  - **E2 带 agent 附件的 prompt**:2.x 把 `agents` 附件存进用户消息(`packages/core/src/session/prompt.ts:48`、`:84`),读码没找到任何跳过检查的分支;模型据此发出的 subagent 调用走 `tool/plugin/subagent.ts:144` 的权限断言 ⇒ 预判 (a)。
  - **E4 自带其它助手的非子任务命令**:`packages/core/src/config/plugin/command.ts:115-118` 直接 `switchAgent` 到命令的助手,没有任何权限检查(只有子任务分支 `:77-88` 的 codepuppy 块断言了 subagent 权限)。「只读」档里一条声明 `agent: build` 的命令会把会话切到 build,按 build 的规则跑 ⇒ 预判 (b)。
- **证明**:新文件 `packages/ext/src/policy/tier-matrix.test.ts`,宿主 H1。agent 段取自真 `injectCodePuppyConfig(临时目录).config.agents`,经 2.x 生产的配置 → agent 路径(`packages/core/src/config/plugin/agent.ts`,`@opencode/schema/config` 解码)装进宿主,不手抄规则。逐格判三种结局:放行(调用真执行,计数 1)、询问(出现一条待批请求;拒绝后计数 0)、拒绝(具名拒绝,计数 0,无待批请求)。覆盖 R1、R2(规则层那一半:`external_directory`)、R3、R4、R5、R6a(subagent 工具)、R6b(E2)、R6c(E4)、R6d(子任务命令)、R8、R9–R11(只读档:每次询问且没有「始终」)、R12(文档轴停用)。R7 与 R2 的围栏一半不是规则层,同 v1 不在本文件判。
- **已知的坏**:① 「全部批准」列本身是对照:「请求审批」「只读」与它不同的每一格,换成 build 就变放行,证明探针分得出三种结局;② 变异实测:把注入里 `codepuppy-ask` 的 `shell: "ask"` 改成 `"allow"` ⇒ R5 询问格红;删掉 `codepuppy-readonly` 的 `subagent` 规则 ⇒ R6a 只读格红;E2 格:同一 prompt 在 build 档建出子会话。
- **E4 若实测为 (b)**:矩阵照常提交但不含 R6c 的两格(不写断言坏行为的用例),回执报告实测、后果(只读 / 请求审批档被一条命令升成全权)与最小接法:在 `command.ts` 现有的 `codepuppy` 标注块里,`switchAgent` 之前补一条与子任务分支相同的 `ctx.permission.assert({ action: SubagentTool.name, resources: [agent], … })`。该文件已是接管文件(`#1129` / `#1560` 块),但这是生产改动,等裁决。
- **登记**:登记册新增一项 `composer-tier-matrix`(decision:三档按 REQ-236 §2.2 映射到 OpenCode 2 Permission,委派入口取本档的判决;机制 `packages/ui-mac/src/main/codepuppy-config-injection.ts`,阶梯 main(注入的 agent);tests 列新文件的用例);ADR-047「权威保持表」加一行、「已握住 52 项」改 53。`gate-files.tsv` 新增一行。
- **规模**:约 300 行,90 分钟。

### 第 4 项 — ADR-045 长期记忆的注入接缝在 2.x 上

- **前提更正(要报告)**:v1 **从未把长期记忆注入对话**。`origin/alpha` 上 ext 与 ui-mac main 没有任何 memory-context 路径(`git grep` 零命中,`git log -S memory-context` 只有 ADR 本身与改名映射表);接线票 #425 没有落地。v1 留下的只有 ADR-045 §1 的接缝前提探针 `packages/opencode/test/session/codepuppy-427-memory-seam-probe.test.ts`(3:插件推进 `cfg.instructions[]` 的文件每步重读、删即失效)。「字节上限」在 `packages/ext/src/context-injection.ts` 里登记的是 ui-mac 写的身份 / 行为说明文件,不是记忆;记忆没有渲染器,也就没有登记过的上限。
- **2.x 现状(读码)**:配置里的 `instructions` 由 `packages/core/src/config/plugin/instruction.ts` 装,每个文件都被监听(`:60`、`:139`),变化后重扫并 `discovery.reload()`(`:216`、`:221`);`instruction-discovery.ts` 渲染 `Instructions from: <path>`,并对删除 / 修改产出增量文字(`:127-147`);`session/context.ts:155` 把它并进模型上下文。ADR-045 依赖的「放一个文件进配置 ⇒ 进上下文,删掉 ⇒ 不再生效」在 2.x 上换了机制,预判仍成立 ⇒ (a)。
- **证明**:新文件 `packages/core/test/codepuppy-memory-seam.test.ts`(Code Puppy 自有,文件名声明归属),沿用上游 `instruction-discovery.test.ts` / `session-instructions.test.ts` 的装配:① 配置里列一个文件 ⇒ 选出的上下文恰好有一段 `Instructions from: <path>`;② 删掉文件 ⇒ 下一次选出的上下文不再带它(同时记下 2.x 产出的删除增量原文,写进测试名与回执);③ 写回 ⇒ 又出现。
- **已知的坏**:对照臂:同一文件不列进配置 ⇒ 0 段。
- **登记**:不是 Code Puppy 握着的机制(记忆没接线),不进登记册;`gate-files.tsv` 一行(前提探针)。ADR-045 §5 的 proposed 形态不由本线改写,回执里点出「2.x 的接缝是配置 instructions + 文件监听」供 #425 用。
- **规模**:约 90 行,40 分钟。

### 第 5 项 — 云连接器在请求边界读凭据

- **v1 在哪里握住**:v1 `connectRemote` 对治理条目给 MCP SDK transport 一个 fetch 包装器 `governedCredentialFetch`(`packages/plugin/src/alpha-cloud-authority.ts:79`),每个请求从 `CODEPUPPY_CLOUD_MCP_DEF` 里的 `{file:}` 引用现读;测试 `packages/opencode/test/mcp/codepuppy-cloud-credential-hot.test.ts`(3:换文件后 POST / GET-SSE 重连 / 404 会话恢复都带新凭据,删文件 ⇒ 认证错误零出网)。
- **2.x 现状(读码)**:ext 的 `installCloudMcp` 在 `mcp.transform` 里把 `{file:}` **解析一次**,把字面令牌写进 server 配置(`packages/ext/src/cloud-websearch-kill.ts:405-450`,`:430`);`governedCredentialFetch` 在 2.x 上没有任何调用方。ui-mac 的热应用说明(`packages/ui-mac/src/main/codepuppy-secret-files.ts:153-155`)仍写着「云 MCP … 在请求边界现读」,在 2.x 上已不是事实。换账户与登出会改变热凭据的在场集合 ⇒ `needs-structural` ⇒ 重启引擎 ⇒ 重新 transform ⇒ 重新读(`:173-176`),所以**跨账户不会串**;同一身份续期走热写、不重启 ⇒ 预判 (b):云连接器继续发旧令牌,直到下一次重载。后果(推论,待实测):旧令牌过期后,云工具以认证错误失败,直到引擎重启。
- **实测**:H2:沙箱引擎 + 真 ext + 本机 streamable-HTTP MCP 桩记录每个请求的 Authorization;ARM / DEF 由生产注入给出;令牌 A ⇒ 调一次;生产 `applyPlatformCredentialsHot` 写入令牌 B ⇒ 再调(POST),看记录;删文件 ⇒ 再调,看是否出网。另跑一次换身份(在场集合变化)确认 `needs-structural`。
- **若实测为 (a)**:提交为 `packages/ui-mac/src/main/cloud-credential-hot.engine.{test,cases}.ts`,反向臂:同一桩、不装 ext ⇒ 中和条目、零请求。
- **最小接法(报告用)**:① 在 2.x 远端 MCP transport(`packages/core/src/mcp/client.ts`,L4 已接管)对治理条目接上现成的 `governedCredentialFetch` —— 与 v1 等价、改动小,推荐;② main 在热写 `applied` 后发一次现有的重载请求(作用域 mcp),让 ext 重跑 `mcp.transform` —— 不动引擎,但每次续期都重连,写入与重载之间有窗口;③ 把 MCP 令牌续期判成 `needs-structural` —— 代码最少,但每次续期重启引擎,等于撤回 #1562。
- **规模**:探针约 120 行(与 B4 共用宿主),40 分钟;(b) 无提交。

### 第 6 项 — 平台凭据错误不按退避重试(401 / 403 一次失败、具名)

- **v1 在哪里握住**:v1 `SessionRetry.retryable` 对非 APIError 做关键词匹配,ext 的措辞刻意避开;测试 `packages/opencode/test/session/codepuppy-platform-credential-error.test.ts`(2,含「换成含 unavailable 的措辞 ⇒ 判可重试」对照)。
- **2.x 现状(读码)**:ext 在 `session.hook("model.request")` 里读不到凭据就抛 `LoadAPIKeyError`(`packages/ext/src/plugin.ts:224-228`);session 域钩子没有失败通道(`packages/core/src/plugin/hooks.ts:23-26`),抛出会以缺陷形式出来,不是 `AIError`;`ModelRetry.retry` 只对 `AIError` 且 `isRetryable` 的失败重试(`packages/core/src/model-retry.ts:92-102`)。401 / 403 ⇒ `AIError` 的 Authentication ⇒ `provider.auth`,是否可重试待实测。预判 (a);缺陷那条路径上用户看到的名字没量过,可能是一句通用错误 —— 由证明决定。
- **证明**:与 B4 共用 H2 宿主(真 ext + 本机假网关 + 生产 `buildCodePuppyModelConfig` / `syncSecretFiles`),新文件 `packages/ui-mac/src/main/platform-credential-error.engine.{test,cases}.ts`:① 凭据文件缺席 ⇒ 这一轮失败一次;假网关 0 个请求;引擎记下的失败文字含 ext 那句「Code Puppy platform credential could not be read」;耗时小于 2 秒(退避的第一个间隔是 2 秒,`model-retry.ts:22-28`);② 网关回 401 ⇒ 恰好 1 个请求,类型 `provider.auth`;403 同判。
- **已知的坏**:同一宿主让网关回 503 ⇒ 请求数 ≥ 2,证明计数看得见退避重试(这一臂多花约 2–3 秒)。
- **若 ① 的失败没有名字**:按 (b) 报告实测文字与最小接法,不改 ext 措辞凑绿。
- **登记**:`l1r-platform-credential-header` 的 tests 追加;`gate-files.tsv` 一行。
- **规模**:约 120 行,45 分钟(宿主在 B4 里搭好)。

### 第 7 项 — 0.1.24 改名迁移后的三条续写路径

- **v1 在哪里握住**:`packages/opencode/test/session/codepuppy-naming-resume.test.ts`(5):继续生成、压缩后续写、溢出重放后续写,外加不迁移 / 迁移 SQL 漏改最近一条用户消息(R18)两条对照。
- **2.x 现状(读码)**:改名在引擎一次性的 v1 → 2.x 转换之前跑在 v1 表上,转换后 2.x 会话的 agent / model 与工具卡快照都是新名(`naming-before-v1-conversion.cases.ts`,登记册 `l1r-naming-resume`)。2.x 上的三条路:继续 = 往该会话发 prompt,运行器按 `session.agent` 选(`packages/core/src/session/runner/model.ts:75-80`);压缩 = `session/compaction.ts`;溢出 = 供应商判上下文过长 ⇒ `compact({ reason: "overflow" })` 后在同一轮重试(`runner/llm.ts:238-371`)。2.x 没有 v1 R18 那种「重放复制最近一条用户消息」。预判 (a)。
- **证明**:新文件 `packages/ui-mac/src/main/naming-resume.engine.{test,cases}.ts`,沿用 `naming-before-v1-conversion.cases.ts` 的种库与生产顺序(真 `runNamingMigrationDbStep` → 沙箱引擎转换);配置里只有新名的 `codepuppy` 供应商(指向模型桩)与 `codepuppy-readonly`。① 继续 ⇒ 这一轮以桩的文字完成;② 0.1.24 留下的压缩触发消息经转换后 ⇒ 压缩并续写完成(实测转换把它变成什么,写进用例名;若转换丢掉它,这一臂改为 2.x 的压缩入口,并在偏离记录写明);③ 桩第一次回上下文过长(用 `compaction.ts:8` 的 `isContextOverflowFailure` 认得的形状)⇒ 压缩 ⇒ 完成。
- **已知的坏**:反向顺序(先转换、后改名)⇒ ① 以找不到 agent / 供应商具名失败。
- **登记**:`l1r-naming-resume` 的 tests 追加;`gate-files.tsv` 一行。
- **规模**:约 200 行,75 分钟。

### 第 8 项 — `#1647` AC1:停止引擎释放等待审批的回合

- **v1 在哪里握住**:`packages/opencode/test/server/codepuppy-sidecar-stop.test.ts`(1):停止时工具部件结束为 error 且有结束时间;助手消息 `MessageAbortedError` 且有完成时间;待批列表为空;真实 MCP `tools/call` 为 0。
- **2.x 现状(读码)**:停止 = 关掉 `start()` 的作用域(`packages/ui-mac/src/main/sidecar-stop.ts`,`engine/engine-embed.ts:42`)。Code Puppy 刻意不传 `lifecycle`(`engine-embed.ts:17`,裁决 N1),所以下次启动不会续跑未释放的执行认领;而 2.x 的优雅关闭**有意保留**认领(`packages/core/src/session/execution/restart.ts:39`、`:50`)。中断时运行器有没有给工具部件与助手消息写终态,读码判断不了。预判:不确定,倾向 (b)(部件停在 running、认领永不释放)。
- **实测 / 证明**:H2:沙箱引擎 + 真 ext + 模型桩发一次对 stdio MCP 桩工具的调用(桩把每次 `tools/call` 记进文件,同 `packages/core/test/fixture/codepuppy-mcp-startup-stdio.ts` 的做法);助手用 `codepuppy-ask` 档让它询问;等到待批请求出现 ⇒ 走生产停止路径关引擎 ⇒ 同一库重启 ⇒ 读消息:工具部件状态与结束时间、助手错误与完成时间、待批列表、调用记录,另看该会话能否接下一条 prompt。
- **已知的坏**:停止前先回复 once ⇒ 调用记录有 1 次。
- **若成立**:提交为 `packages/ui-mac/src/main/sidecar-stop-pending-approval.engine.{test,cases}.ts`,登记册 `sidecar-stop-drains` 的 tests 追加,`gate-files.tsv` 一行。
- **若不成立**:报告实测状态、用户能看到的后果(例如工具卡一直转圈、会话收不了新消息)与最小接法:① 停止前由 main → sidecar 经引擎现有的会话中止接口中止运行中的回合,再关作用域(不接管);② 启动时把孤儿认领经现有接口终结(先量有没有这样的接口);③ 具名接管 execution 层。
- **规模**:约 180 行,75 分钟。

### 第 9 项 — web search 副本普查;「真 fork env → 模型工具表」合成判据

- **v1 在哪里握住**:`git show origin/alpha:packages/ui-mac/src/main/websearch-copies.test.ts` 的普查网(注册为 websearch 的工具恰好两份;引用 Exa / Parallel 端点的文件恰好是两条带闸传输加登记过的纯说明)与 `server.test.ts` 的 `#1411` 一组(真 `forkSidecar()` env → v1 `RuntimeFlags` / `webSearchEnabled` / `Permission.disabled` → 模型工具表)。两者在 I-09 退役(`gate-files.tsv` 第 89 行、`server.test.ts:342-348` 的注释)。
- **2.x 现状(读码)**:一个 `websearch` 工具(`packages/core/src/tool/plugin/websearch.ts`)经 `WebSearch.Service` 前置五个上游供应商(`packages/core/src/plugin/websearch/{exa,firecrawl,parallel,tavily,tinyfish}.ts`);主权闸是 ext 按工具名在 `execute.before` 拒(加 MCP 工具名判别);注入仍按 agent 写 websearch 的 permission deny(`codepuppy-config-injection.ts:249-264`)。普查与合成两张网在 2.x 上都没有 ⇒ 机制在,缺判据 ⇒ (a)。
- **证明 ① 普查**(改写 `packages/ui-mac/src/main/websearch-copies.test.ts`):网 A —— 生产 TypeScript(`git ls-files`,排除测试)里注册 websearch 供应商(`WebSearchProvider.register`、`websearch.transform` 里的 `editor.add`)或调用 `WebSearch.Service` 查询的文件,恰好是列出的集合(五个供应商、websearch 工具、`config/plugin/websearch.ts`、ext `plugin.ts` 的默认选择);网 B —— 含供应商端点字面量(`mcp.exa.ai` 等)的文件恰好是列出的集合。任何新增都点名,停下来分类。**已知的坏**:两张网各在一份临时副本里塞一个新文件跑一次,必须点名它。
- **证明 ② 合成**(新文件 `packages/ui-mac/src/main/websearch-account-tool-table.engine.{test,cases}.ts`):真 `forkSidecar()` 给出三种账户态的 env(登录代付 / 登出 / kill-switch)→ 真 `injectCodePuppyConfig` → H2 沙箱引擎 + 真 ext + 本机云 MCP 桩(工具表取 `packages/ui-mac/src/main/fixtures/cloud-mcp-tools`)→ 模型桩记下第一次模型请求的 `tools` → 判 `websearch` 与 `cloud_web_search` 的在场性:代付 ⇒ 两个都在;登出 ⇒ 只有 websearch;kill-switch ⇒ 都不在(期望取自 ADR-046 D1 与 `#1411` 的退出条件,不从被测代码派生)。**已知的坏**:kill-switch 下去掉注入的 `applyWebSearchDenies` ⇒ `websearch` 回到表里。若实测 2.x 不按 permission deny 把工具摘出模型工具表(只在执行时拒),kill-switch 一格改判「在表里但执行被拒」,并按 (b) 报告「模型会被提供一个注定被拒的工具」这一后果,不改断言凑绿。
- **登记**:两条都追加到 `adr035-websearch` 的 tests;`gate-files.tsv`:`websearch-copies.test.ts` 条数随改写实测写回(受托列按新内容更新),合成文件新增一行;`source-text-anchors.ts` 里 `websearch-copies.test.ts` 的行数机械同步(I-09 段 2 的先例)。
- **规模**:普查约 80 行,30 分钟;合成约 220 行,75 分钟。

---

### 坏测试移植(B1–B6)

每个都保留原断言的意图,改到 2.x 宿主;做不到的说明行为为什么已不存在,不删断言凑绿。

| # | 文件 | 现状 | 移植 | 规模 |
| --- | --- | --- | --- | --- |
| B1 | `packages/ui-mac/src/main/server.test.ts` 的 `#1443` 组(4 红) | 辅助函数 `injectUnderSidecarEnv` 读 v1 的 `{ ok: true }` 与 `OPENCODE_CONFIG_CONTENT`;2.x 的 `injectCodePuppyConfig` 返回 `{ config, explicit }` | 改读 `config`(先证明注入真跑成:`plugins` / `agents` 非空),形状换成 2.x 的 `permissions` 数组与 `mcp.servers`;归属仍由真 `computeMcpOwnership`,判决仍是 ext 钩子首行那个函数。4 条断言意图不变 | 30 分钟 |
| B2 | `packages/ui-mac/src/main/naming-migration-wiring.test.ts`(整文件起不来) | 它导入的 `packages/ui-mac/scripts/export-codepuppy-names.ts:18` 导入已删的 `opencode/src/mcp/catalog`(派发书写的 `scripts/export-codepuppy-names.ts` 指的就是这份) | 换成 2.x 引擎自己的 MCP 工具名函数 `name()`(`packages/core/src/tool/mcp.ts:24-25`);若导入它会把整张引擎图拖进脚本,改用它组合的 `effectiveName` / `normalizedName`(`packages/core/src/tool/runtime.ts`)。2.x 的名字与 v1 有差的,导出产物与 `codepuppy-names-export.test.ts` 的快照机械同步,回执列 diff。之后整文件跑一遍,新暴露的红按规则处置 | 30 分钟 |
| B3 | `packages/ui-mac/src/main/stream-read-hygiene.test.ts`(实测 3 pass / 5 fail) | workspace 根清单变了(`packages/console/` 等)、提到禁用名的文件集合变了、两条「这处提及是禁令不是调用」指向已删的 v1 `read.ts` / `mcp-websearch.ts` | 根清单与提及集合按 2.x 的树实测更新;两条 v1 文件的臂退役,退役注释写明 2.x 上有没有对应的提及(实测);全仓禁令本身不动 | 20 分钟 |
| B4 | `packages/ui-mac/src/main/token-hot-apply.engine.test.ts` | 起已删的 `packages/opencode/src/index.ts serve` | 改到 H2(进程内 2.x 引擎 + 真 ext + 本机假网关 + 生产 `buildCodePuppyModelConfig` / `syncSecretFiles` / `applyPlatformCredentialsHot`):令牌 A ⇒ 每个请求带 A;热写 B ⇒ 下一条全是 B;删文件 ⇒ 失败且网关零请求;反向臂(不装 ext ⇒ 网关收到占位值被拒);哨兵臂(令牌不出现在引擎输出与响应体)。第 5、6 项复用这个宿主 | 60 分钟 |
| B5 | `packages/ui-mac/src/main/image-input-capability.test.ts` | 起已删引擎跑 `models --verbose` | 改用 H2 引擎的 `GET /api/provider`(同 `codepuppy-config-injection-engine.cases.ts` 的 C7),逐模型读 `capabilities.input`;反向臂 ①(删掉 `modalities` ⇒ 直连 kimi 回到 false)照旧;反向臂 ②(id 叫 `openai` 的自定义节点从 models.dev 继承 image:true)先实测 2.x 还回不回落,不回落就说明这一臂的对象在 2.x 上不存在,只留 ① | 45 分钟 |
| B6 | `packages/ui-mac/src/renderer/extensions/use-extensions-recovery.cases.ts:57` | 起已删引擎 | 引擎改由 H2 起(回环监听),4 条用例的意图不变(sidecar 重启后恢复、被拒请求计数、迟到错误臂);先核对 hook 打的 `statusPath` 在 2.x 上存在,若它打的是 v1 才有的路由,报告行为已经移到哪里 | 45 分钟 |

B1、B3 属 web search 一组;B4 属凭据一组;B2、B5、B6 单独一组。每个一个提交,`gate-files.tsv` 对应行的条数实测写回。

---

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/composer-tier-matrix.engine.{test,cases}.ts`(新;原计划 `packages/ext/src/policy/tier-matrix.test.ts`,见偏离记录) | 第 3 项:三档 × R1–R12 与 E2 / E4,在 H2 的嵌入式引擎上判 |
| `packages/core/src/config/plugin/command.ts` | 第 3 项 E4(编排器裁决授权):现有 `codepuppy` 标注块里,换助手之前走 subagent 的权限路径 |
| `packages/ui-mac/src/main/codepuppy-config-injection.ts`(+ `config-injection-throat.test.ts`、`codepuppy-config-injection.test.ts`) | 第 3 项 R2(编排器裁决授权):build 与 codepuppy-ask 追加 v1 的 `external_directory` 规则 |
| `packages/ext/src/policy/gate.ts` | 第 3 项 R11(编排器裁决授权):没有绑定摘要时不写 `metadata.policy.bindingDigest` |
| `packages/ui-mac/src/main/memory-seam.engine.{test,cases}.ts`(新;原计划 core 测试,见偏离记录) | 第 4 项:2.x 配置 instructions 接缝的前提探针 |
| `packages/ui-mac/src/main/platform-credential-error.engine.{test,cases}.ts`(新) | 第 6 项 |
| `packages/ui-mac/src/main/naming-resume.engine.{test,cases}.ts`(新) | 第 7 项 |
| `packages/ui-mac/src/main/sidecar-stop-pending-approval.engine.{test,cases}.ts`(新,仅当第 8 项成立) | 第 8 项 |
| `packages/ui-mac/src/main/cloud-credential-hot.engine.{test,cases}.ts`(新,仅当第 5 项成立) | 第 5 项 |
| `packages/ui-mac/src/main/websearch-copies.test.ts` | 第 9 项普查 |
| `packages/ui-mac/src/main/websearch-account-tool-table.engine.{test,cases}.ts`(新) | 第 9 项合成 |
| B1–B6 列出的六个文件,以及 `packages/ui-mac/scripts/export-codepuppy-names.ts` | 移植 |
| `docs/architecture/codepuppy-authority-registry.json`、`.claude/rules/adrs/ADR-047-opencode2-engine-generation.md` | 新增 `composer-tier-matrix`;`adr035-websearch`、`l1r-platform-credential-header`、`l1r-naming-resume`、`sidecar-stop-drains`(成立时)追加测试;ADR-047 保持表同步 |
| `scripts/gate-files.tsv`、`packages/ui-mac/src/main/source-text-anchors.ts`、`scripts/old-name-exceptions.tsv` | 新测试行与条数;受托列;机械同步 |

生产代码:无计划内改动。证明暴露的缺陷先报告。

### 顺序

1. **web search**:B3 → B1 → 第 9 项普查 → 第 9 项合成 → 第 1、2 项实测(无提交,进回执)。约 2.5 小时。
2. **权限**:第 3 项(E4 先实测;(b) 则矩阵不含 R6c 两格)。约 1.5 小时。
3. **凭据**:B4(搭 H2 假网关宿主)→ 第 6 项 → 第 5 项实测。约 2.5 小时。
4. **生命周期**:第 4 项 → 第 7 项 → 第 8 项。约 3 小时。
5. **其余移植**:B2 → B5 → B6。约 2 小时。

每一步结束记时;某一组超过预计一倍就停下回 PARTIAL,已完成的提交保留。

### 风险

- **H2 子进程的耗时**:每台引擎启动 1–3 秒;一个 cases 文件尽量复用一台引擎,只在必须换库 / 换配置时重起。
- **隔离**:H2 一律在 `beforeAll` 里调 `assertEngineSandboxed`,不在沙箱就整份不跑;绝不碰 `~/.local/share/opencode`。
- **(b) 项被写成「绿」**:不提交断言坏行为的测试,也不提交只钉成立一半、看起来完整的测试(第 2 项已写明)。
- **登记表耦合**:`gate-files.tsv` 在旧名扫描面里,每次改它都重跑旧名判官;`websearch-copies.test.ts` 的行数变化同步到 `source-text-anchors.ts`。
- **模型桩的形状**:工具调用、上下文过长两种回应要用 2.x 认得的形状;先用一个最小用例证明桩触发了预期分支(例如 overflow 真的走了压缩),再写判据。
- **已知假红**:bootstrap 过的工作树缺 Electron 二进制时 `process-fence-apply.test.ts`、`network-egress-fence.test.ts` 定点红,不在本线文件内,遇到不诊断。

### 证明

| 项 | 测试 / 证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| 1 | H3 探针输出(命令 + 三条 in-band 实抓件的模型面文字),无提交 | —(报告项) |
| 2 | 同一探针的「结局 → 模型面文字」表 | —(报告项) |
| 3 | `composer-tier-matrix.engine.test.ts`(21 条);四处变异实测 | 注入的档位规则被放宽,对应询问 / 拒绝格当场变放行;build 列证明三种结局分得开 |
| 4 | `memory-seam.engine.test.ts`(2 条) | 接缝不在,配置里的文件不进上下文或删了仍在,①②红;对照臂证明判官看得见「没接」 |
| 5 | H2 实测(或成立时的 `cloud-credential-hot.engine`) | 热写后仍发旧令牌 ⇒ 记录里出现 A |
| 6 | `platform-credential-error.engine` | 被退避重试 ⇒ 请求数 > 1 或耗时 ≥ 2 秒;503 臂证明计数看得见重试 |
| 7 | `naming-resume.engine` | 反向顺序留下旧名 ⇒ 续写具名失败 |
| 8 | H2 实测(或成立时的 `sidecar-stop-pending-approval.engine`) | 停止不释放 ⇒ 部件无终态或认领不放;once 臂证明调用计数是活的 |
| 9 | `websearch-copies.test.ts` 普查两网;`websearch-account-tool-table.engine` | 新副本不登记 ⇒ 网点名;注入的 deny 去掉 ⇒ kill-switch 下 `websearch` 回到表里 |
| B1–B6 | 各文件 0 fail,条数实测写回 | 各自原断言的意图 |

### 偏离记录

- 2026-11-12 · 第 3 项的宿主由 H1 改为 H2,文件改为 `packages/ui-mac/src/main/composer-tier-matrix.engine.{test,cases}.ts` · 实测嵌入式引擎里 agent 的有效规则(`GET /api/agent`)前面有 H1 不装的底座 `*: allow` 与 `.env` 询问,H1 判的会是一份生产不用的规则集(「夹具顶替供数方」);编排器也要求 E4 在嵌入式引擎上实测。能力轴改走探针插件上下文的 `permission.assert`(工具体内同一个服务),入口走引擎 HTTP 路由,身份轴走模型桩发出的真工具调用经 ext 执行闸;真 ext 以本地目录插件装进引擎(入口 `server.js` 转出 `packages/ext/src/plugin.ts`)。
- 2026-11-12 · 第 3 项 E4 实测不成立(只读档会话跑 `agent: build` 的非子任务命令 ⇒ 204、会话 agent 变成 build、零询问),按编排器裁决在 `command.ts` 的 `codepuppy(#1560)` 块里加 `codepuppy(#1573 E4)`:换助手之前以会话自己的 agent 走 subagent 权限断言。去掉它 ⇒ R6c 两条红(实测)。
- 2026-11-12 · 第 3 项两处格子在 2.x 上实测未握住,不进矩阵、交编排器:① R2「全部批准 / 请求审批 ⇒ 询问」—— 两档对 `external_directory`(`<目录>/*`)都直接放行,来源是引擎底座的 `*: allow`(只读档拒绝照常);② R11 请求审批档与只读档的询问格 —— 引擎确实建了待批请求,但 `GET /api/session/:id/permission` 编码失败(`Expected JSON value at ["data"][0]["metadata"]["policy"]`),因为 `packages/ext/src/policy/gate.ts:146` / `:199` 对没有绑定摘要的工具(插件、内置)写了 `bindingDigest: undefined`,引擎只剥掉 metadata 顶层的 undefined;桌面的审批面经 `v2.session.permission.list` 读这条列表(`packages/codepuppy-app/src/context/permission-v1-adapter.ts:163`)。R9 / R10 的身份轴与 R11 同一道执行闸,本文件不另起云 MCP / 第三方 MCP。
- 2026-11-12 · 编排器裁决(第二轮)后补齐上面两处:① R2 照现行正式版 —— v1(`origin/alpha` 的矩阵测试 R2 = ASK / ASK / DENY;v1 引擎默认 agent 的 `external_directory: { "*": "ask", <截断输出、临时、技能、引用目录>: "allow" }`)⇒ 注入给 build 与 codepuppy-ask 追加同一条规则(`externalDirectoryAsk`:引擎的 `tool-output`、解析过符号链接的 `os.tmpdir()/opencode`、注入时的出厂与已启用技能目录;注入没有配引用目录,不列);`config-injection-throat.test.ts` 与 `codepuppy-config-injection.test.ts` 机械同步 build 这一项(build 只带 permissions)。已知局限:技能翻代后新一代的目录要到下一次注入(fork)才放行,在那之前读它会问,不会静默放行。② R11 —— `gate.ts` 两处在没有摘要时不写 `bindingDigest`,补两个询问格;另加「审批请求的整条路径」一组(5 条)。坏的状态下实测事件流照常送达 `permission.asked`(事件编码时 undefined 键被丢掉),只有列表路由 500;桌面的通道源在列表失败时抛错(`permission-v1-adapter.ts:163-166`),卡片能否只凭事件出现没有实测。R10 加一格(用户在 codepuppy.jsonc 里加的本地 stdio MCP,MCP 工具默认进 Code Mode,模型经 `execute` 调);R9 不起受治理的远端 MCP,理由写在登记册 note。矩阵 15 → 21 条。
- 2026-11-12 · 第 4 项宿主由 H3 风格的 core 测试改为 H2:`packages/ui-mac/src/main/memory-seam.engine.{test,cases}.ts`(嵌入式引擎 + 模型桩,判模型请求本身;编排器要求在嵌入式引擎上量)。实测:配置里的文件进上下文;原地改写、改名替换都生效;删掉 ⇒ 新会话里没有,在跑的会话旧正文留在基线里、下一次请求带 `<system-update>` 的「不再适用」(与 v1 每步重读不同);**删掉后再写回同一路径不会被重新装载**(10 秒内的新会话都没有),不断言,交编排器(#425 的渲染器清空时应写空文件)。
- 2026-11-12 · 第 8 项实测成立,不需要改 `sidecar-stop.ts`:关掉 `start()` 的作用域时引擎的 Permission 服务把待批请求一律拒掉,运行器给这一轮写下终态;重启后(不传 `lifecycle`,不续跑)工具部件 error(aborted,「Interaction cancelled because the location shut down」)且有结束时间、助手消息 aborted(「Step interrupted」)、待批为空、`/api/session/active` 里没有它、工具零执行、会话接得住下一句。另量了编排器给的做法(先经回复路由拒绝再等收尾)与 `POST /api/session/:id/interrupt`,结局相同(后者另写 idle 与 outcome interrupted),没有采用。经 Code Mode 的 MCP 工具:真 tools/call 为 0、不挂,但 `execute` 部件以 completed 收尾(内容 Tool.Error)、助手消息不带 aborted —— 不断言,交编排器。文件:`sidecar-stop-pending-approval.engine.{test,cases}.ts`;三份引擎用例共用的宿主抽到 `packages/ui-mac/test-component/codepuppy-engine.ts`(第 3 项的矩阵同一提交改用它,21 条照旧全绿)。
- 2026-11-12 · 第 7 项成立,文件按计划(`naming-resume.engine.{test,cases}.ts`),宿主改用共用的 `test-component/codepuppy-engine.ts`(加了 `databasePath`、`platformModels` 两个选项;模型桩认得引擎的压缩请求、按模板标题回摘要,`CP-OVERFLOW-ONCE` 让第一次请求回 400 `context_length_exceeded`)。实测与计划的差别:① 0.1.24 留下的压缩只有「触发 + 已完成摘要」那种被转换(成 2.x 的压缩消息),未完成的触发被丢掉,续写时不补跑,所以 ② 改判「转换出的压缩之后续写」加「手动压缩并续写」;③ 溢出触发的压缩引擎记作 `auto`,另判这一轮真的发了压缩请求。
- 2026-11-12 · B4(编排器第四轮裁决授权 ext 修复):移植后先跑出红 —— 凭据文件在场、ext 已装,网关收到的 Authorization 恰好是注入的占位 apiKey(路由层 `packages/ai/src/route/auth.ts` 在 `model.request` 之后按 apiKey `Headers.setAll`)。凭据头移到 ext 的 `session.hook["http.request"]`(新判据 `platformRequestCredentialHeader`:请求地址在 `CODEPUPPY_BASE_URL` 之下,按路径段认)。实测顺序:http.request 拿到的是鉴权之后的请求(改后网关收到令牌,不是占位值);在那里读不到就抛 ⇒ 请求不发出、这一轮以 ext 的具名错误失败(网关零请求)。`plugin-host.test.ts` 的 P6/S5 改为触发 http.request;`platform-credential-header.test.ts` 加一条,登记条数写回实测 5(基点登记的 6 本就与实测 4 不符)。共用宿主加 `ext: false` 选项。
- 2026-11-12 · 第 6 项按计划成立(`platform-credential-error.engine.{test,cases}.ts`,5 条):读不到 ⇒ 零请求、具名、2 秒内;401 / 403 ⇒ 一次 provider.auth;503 已知的坏 ⇒ 不止一次(等到第二次请求后经 `POST /api/session/:id/interrupt` 收住,不等完整退避)。
- 2026-11-12 · 第 5 项(编排器第四轮裁决选项 1):先写 `cloud-credential-hot.engine.{test,cases}.ts`,改之前 ② 红(热应用 B 后重新连接带的仍是 A)、③ 红(删掉文件照样连上);在已接管的 `packages/core/src/mcp/client.ts` 里加 `codepuppy(#1562)` 块,远端连接的 fetch 对治理条目经 plugin 包里现成的 `governedCredentialFetch`(与 v1 `mcp/index.ts:566-567` 等价),之后 3 条全绿。`codepuppy-secret-files.ts:153-155` 的说明改成 2.x 的两处机制;登记册新增 `cloud-connector-credential-per-request`,ADR-047 保持表加一行(54 项)。core 的 MCP 相关测试(codepuppy-mcp-runtime、mcp、mcp-import-boundary、mcp-oauth)156 / 0。
- 2026-11-12 · R2 规则顺序(编排器第四轮裁决):注入追加的那条撤掉(`codepuppy-config-injection.ts` 与两份注入测试回到 R2 之前的样子,注入里留一句指向 ext 的说明),改由 ext 的 agent 变换(`packages/ext/src/external-directory-rule.ts`,在 `plugin.ts` 里于第一次 prompt 时注册)把 `external_directory` 先问 + 白名单插在引擎底座之后、所有配置规则之前,只给 build 与 codepuppy-ask。第一次 prompt 才注册,是因为 OpenCode 的配置 agent 插件在激活之后才建出 codepuppy-ask(激活时注册的变换看不到它,实测 codepuppy-ask 那一格变成放行);时机与策略目录的尾规则相同。白名单在变换里现算(技能目录读 `CODEPUPPY_FACTORY_SKILL_DIRS` 与 `CODEPUPPY_GLOBAL_DIR` 下已启用的那一代),上一轮记的「技能翻代要等下次注入」随之消失。矩阵加 5 格(四处用户放行各一台引擎 ⇒ allow / allow / deny,外加技能翻代不必重新注入),每台引擎先跑一轮 prompt(生产里第一句 prompt 总在工具调用之前)。已知的坏:规则改成追加在末尾 ⇒ 四处用户放行 4 条红。矩阵 21 → 26 条。
- 2026-11-12 · 第 1、2 项(编排器第五轮裁决选项 2,不接管上游):ext 新增 `packages/ext/src/exa-websearch.ts`(Code Puppy 自己的 exa 供应商,传输照上游:JSON-RPC `web_search_exa`、JSON / SSE、256 KiB、25 秒、integration 里的 key),在 `plugin.ts` 现有的 `websearch.transform` 里以同一个 id `add` 进去 —— 注册表按 id 存,后加的覆盖上游那份,不需要改上游文件。`isError` / JSON-RPC error ⇒ 0.1.26 的「Web search failed: the provider reported an error. Cause: …」;非 2xx ⇒ 0.1.26 的按状态归类(429 ⇒「unexpected HTTP status (HTTP 429)」);200、解析不出结果但有文本(D)⇒ 原文作为失败消息逐字交给模型(结果结构没有放原文的位置,当成一条结果就是伪装成搜索结果);没有文本 ⇒ 零条结果。2.x 的 websearch 工具把供应商失败包成「Unable to search the web for …」,ext 的 `execute.after` 在失败分支里认出这个类型并换回原话(判决里没有文案匹配)。选哪个供应商、kill-switch 的判决都没动。证明 `websearch-honest.engine.{test,cases}.ts` 7 条(起引擎前换掉进程 fetch,不出网);已知的坏在用例里(不装 ext ⇒ 塌成「没搜到」),另实测去掉改写 ⇒ 4 条红。端点与上游逐字相同由 `packages/ext/src/exa-websearch.test.ts` 钉住。登记册 `adr035-websearch` 改成现在握住的样子(L0 插件钩子)。已知局限:用户把选择设成 random 时,上游按 HttpClientError 429 做的冷却不再对 exa 生效(Code Puppy 默认选 exa,不走 random)。
- 2026-11-12 · 编排器 r5 补充(审批超时卡):先在嵌入式引擎上实测复现 —— 期限 500 ms 的一次审批到期后,经桌面适配器 `normalizeSessionMessages` 得到的工具部件,卡片模型 `toolCardHeadOf` 的 `askTimedOut` 缺席(2.x 内核块写的是英文)。按裁决只改 `packages/core/src/permission.ts` 的 codepuppy(ADR-038) 块的消息文字:照写 0.1.26 的四行(首行「审批请求等待 N 秒无人应答,已按 fail-closed 结束:本次操作**没有**被放行。」、请求的动作与资源、常见原因、回到该会话页重试的指引),卡片与它的正则不动。新证明 `permission-ask-timeout.engine.{test,cases}.ts`(改前红,改后绿;另判模型读到的 message 逐字是那四行,2.x 把工具失败包成 `{"error":{"type":"tool.execution","message":…}}` 是上游的统一形状)。卡片契约测试 `tool-card-provenance-gates.test.ts` 的 `#1214` 两条原本 import 已删的 v1 引擎(`opencode/src/permission/index`),改为 import 2.x 内核块的 `unansweredError`(53 条全绿,登记条数不变);`packages/ext/src/policy/ask-deadline.test.ts` 两处断言写的是英文措辞,机械同步成中文首行。
- 2026-11-12 · 第 9 项普查(`websearch-copies.test.ts` 6 → 9 条):网 A 实测比计划多三类文件 —— `packages/core/src/plugin/provider/opencode.ts`(OpenCode Console 托管搜网,连了 Console 账户且远端开了才注册)、`packages/core/src/plugin/internal.ts`(内置插件清单)、`packages/core/src/config/plugin/policy.ts`(托管策略重载),都逐条分类写进表里。
- 2026-11-12 · 第 9 项合成(`websearch-account-tool-table.engine.{test,cases}.ts`,4 条)成立,两处与计划不同:① 2.x 的 main 没有 `forkSidecar()`,fork 入口是 `spawnLocalServer`(注入的 `fork` 记下交给 sidecar 的 env,同 server.test.ts 的 mock 集;`applyWebSearchSovereignty` 与 `syncSecretFiles` 在里面跑),那份 env 的 `CODEPUPPY_*` 原样放进本进程再走生产注入;② 云端 web search 是 MCP 工具,2.x 默认进 Code Mode,不在直连 `tools` 里 —— 云端那条看同一次模型请求里交给模型的 Code Mode 目录(以云 server 的命名空间点名 `web_search`),本地腿仍看直连 `tools` 的 `websearch`。kill-switch 格另判云 server 其它工具仍在(证明「不在」不是没连上);已知的坏:kill-switch 下去掉注入写的 web search deny ⇒ 本地与云端两条都回来。登记:`adr035-websearch` tests +1、gate-files 新增一行(1 条)、`server.test.ts` 的 `#1411` 退役注释改为指向本文件。
- 2026-11-12 · B1 按计划:`server.test.ts` 的 `#1443` 组辅助函数改读 2.x 注入的 `{ config: { content } }`(先证明 agents 非空),归属快照取 ext 在 mcp.transform 里同形的 `{ mcp: <servers> }`;四条照判(kill-switch 那条就是已知的坏),整文件 25 / 0。
- 2026-11-12 · B3 按计划:workspace 根换成 2.x 的四个通配(`packages/*`、`packages/plugins/*`、`services/*`、`packages/stats/*`),嵌套根锚点换成仍在的文件;2.x 生产源码零处提到 `runForEachWhile`(实测),两条 v1 事故现场的用例退役、登记清单为空;8 → 6 条全绿。
- 2026-11-12 · B2 按计划:`packages/ui-mac/scripts/export-codepuppy-names.ts` 不再 import 已删的 `opencode/src/mcp/catalog`,改用 2.x `packages/core/src/tool/runtime.ts` 的 `effectiveName` / `normalizedName`(即 `tool/mcp.ts` 的 `name()` 同式,输出与 v1 `McpCatalog.toolName` 一致,导出快照没变);`naming-migration-wiring.test.ts` 9 / 0、`codepuppy-names-export.test.ts` 4 / 0,登记条数不变。
- 2026-11-12 · B5:2.x 上模型能力从 `GET /api/model` 读(不是计划写的 `/api/provider`,那里没有模型表),`capabilities.input` 是模态数组;主判据照旧(五个能看图、平台全不能、同名 openai 没声明就不能),手段自证删掉内联文档与 models 底表两处的输入能力 ⇒ 全部不能。v1 第二个反向臂(同名节点从 models.dev 继承)在 2.x 上没有对象:引擎离线,models 底表是 Code Puppy 自己的投影,不合并外来的 models.dev 行。共用宿主加 `platformModels: null`(用注入从已应用目录算出的平台模型)并暴露 `content`。另记:`GET /api/provider` / `/api/model` 的应答带着各节点 `settings.apiKey`(这里是合成值),走的是本机回环加口令的引擎接口。
- 2026-11-12 · B6:`use-extensions-recovery.cases.ts` 的引擎改为沙箱里本进程起的嵌入式 OpenCode 2(真监听端口),hook 的 v1 请求经代理进生产的引擎适配器(`createEngineFetch`)再到引擎;OpenCode 2 的 Location 在第一次带目录的请求时才起,抓形状之前先等项目的 MCP 列出来;happy-dom 注册后放回运行时自己的 fetch 层全局(否则适配器构造的请求挂住)。4 条全绿,登记条数不变。
- 2026-11-12 · r6 Codex R1 Major 1(平台凭据头的地址比较):先在线上复现 —— `CODEPUPPY_BASE_URL` 写成 `https://GW.example/v1` 与 `https://gw.example:443/v1` 时,引擎发出的请求地址是规范化过的,逐字比较不认,网关收到的是占位值;末尾斜杠与主机末尾一个点两种写法本来就认。`platform-credential-header.ts` 改为两边解析后比(协议、主机不分大小写且末尾一个点不算、默认端口不算,路径按段)。线上判据加在 `token-hot-apply.engine.cases.ts` ⑤(内层 2 → 3):进程 `fetch` 换成桩,四种写法都带令牌;像而不是的三条节点经生产的自定义节点真源写入(手加到配置里的节点引擎认作「模型不可用」,发不出请求),请求都到了桩、一次令牌都没有。单元判据 `platform-credential-header.test.ts` 5 → 6。
- 2026-11-12 · r6 Codex R1 Major 2(R2 规则的注册时机):先复现 —— 新 Location 的第一句是不带附件的 `/goal`,引擎经 `session.synthetic` 起第一轮、不触发 prompt 钩子,开场那一轮读工作区外的文件在全部批准与请求审批两档直接放行。改为 ext 激活时注册 agent 变换:引擎每次重建 agent 表按注册顺序重跑全部变换,配置 agent 插件排在外部插件之后(`packages/core/src/plugin/internal.ts` 的 post),所以变换里用 `editor.update` 按 `Agent.Info.default` 先建出 codepuppy-ask(配置插件建它时的同一个起点),配置插件随后照常加顶层规则与它的字段,顺序仍是「底座 → R2 → 配置」;codepuppy-ask 由注入无条件写进配置,ext 只随它装载。`GET /api/agent` 里 codepuppy-ask 的位置提前(它是 hidden,自动补全与默认选择都跳过 hidden)。判据:矩阵加「第一句是 /goal」一条(每档各起一台引擎,26 → 27);R2 一组的引擎不再先跑普通 prompt。旧注册下 R2 一组 7 条红 5 条。
- 2026-11-12 · r6 Codex R1 Major 3(random 下的 429 回落):先复现 —— 生产的 WebSearch 服务只认 effect `HttpClientError` 的 429,ext 的 exa 供应商抛的具名错误不算,`websearch.provider: "random"` 下 Exa 429 ⇒ 同伴零次、这次搜索直接失败、没有冷却。改为 429 时抛 `HttpClientError`(`StatusCodeError`,状态与 `Retry-After` 取自这次应答,请求地址只写端点、不带 `exaApiKey`),具名结局放在它的 cause 里;`plugin.ts` 的 `execute.after` 沿 cause 链找它,模型面的话不变(websearch-honest.engine 的 429 一条照旧)。判据在 `plugin-host.test.ts`(22 → 23,生产 WebSearch 服务 + 真 ext + 同伴供应商;random 的第一次挑选把 Math.random 钉成 0,按注册次序先 Exa)。另记(不在本项修):`websearch.select` 写进 KV 的选择被 ext 的默认值(编辑器里没有选择时设 exa)盖过 —— 服务先看编辑器里的选择,KV 只在编辑器里没有时才读;用户经配置的选择不受影响。
- 2026-11-12 · r6 Codex R1 Minor(第 5 项的判据):原判据每次换凭据都断开重连、端点 GET 回 405,「建连时读一次」的实现也能过。改写为整份不重连:端点按会话时代应答(initialize 回 2025-06-18 并发 `Mcp-Session-Id`),经独立 SSE 流推 `notifications/tools/list_changed` 触发同一会话上的 POST tools/list;五条:A 连上、热应用 B ⇒ 同会话 POST 带 B、端点断 GET 流 ⇒ SDK 同会话重连 GET 带 B、热应用 C 并让会话过期 ⇒ 404 ⇒ 引擎重新 initialize 带 C、删文件 ⇒ 下一个请求不出网(引擎日志记 HTTP 401)且不重新 initialize(3 → 5)。2.x 的三条路径都在:同会话 POST、GET / SSE 重连(SDK 默认重连两次,服务端可经 `retry:` 定间隔)、404 会话恢复(只在会话时代,`packages/core/src/mcp/client.ts` 的 failure ⇒ `connection.ts` recover;现代时代不带会话 id,没有这条)。已知的坏(把 codepuppy(#1562) 块的读文件改成每条连接只读一次)⇒ ②③④⑤ 红。生产无缺口,块未改。
- 2026-11-12 · 变异实测从两处改为三处:去掉 E4 断言(R6c 两条红)、`codepuppy-ask` 的 `shell` 改 allow 并删掉只读档的 `subagent` 规则(6 条红)。

## Project config — 项目配置在 OpenCode 2 上照 0.1.26 生效(原 PLAN-1662-opencode2-project-config)

由实施会话在计划阶段写,编排器核对后由同一会话实施。决定只链接、不重述;实施中偏离本段,在同一个提交里改本段。

### 依据与范围

- 依据:编排器派发书「project configuration defects found by a design review — hold them in #1662」(四项);缺陷出处是设计稿
  `docs/specs/upgrade-extension-manifest/design.md`(alpha-code-design-upgrade-i06-extension-manifest 工作树)§2 的 F-02、F-03、F-09、F-14 与 §10 审查记录 M2、M5、m1 和留档第 2 行。
  **只恢复 0.1.26 的行为**,不实现那份设计的新架构(登记器、启动文档交接 `ConfigNormalize`)。代码基线 `lane/1662-project-config` @ `778f44a41c`。
- 不碰:`plugin-fanout.ts`、`policy/identity.ts`(项目插件命名空间缺陷在另一条线)。
- 核对:`39e6d55ca2` · 编排器 · 通过(抄上游三个小函数 + 比对测试登记为闸门文件;规则先后保持 2.x —— 用户自己的全局规则压过项目的,记偏离与登记册 note、不修;同意后项目 agent 可放宽,照 0.1.26 只记录;真 `edit` 工具先试接进宿主,退回须写明不证明什么;最后一个提交给接缝文档加第 8 个共享模块那一行)。

#### 为什么照抄上游的三个小函数,而不是 import

第 1、3、4 项要用上游 v1 配置迁移里的三样:权限动作改名 `normalizeAction`、MCP 条目翻译 `migrateMcp`、旧 provider id 改名 `providerID`,都在
`packages/core/src/v1/config/migrate.ts`(`:27-32`、`:81-107`、`:175-180`)。这个模块在顶层 import 了引擎服务模块 `../../provider.js`、`../../model.js`
(`migrate.ts:11-12`;`provider.ts:3-19` 再 import Bus、Integration、Location、`@opencode/util/runtime-import`、`@opencode/ai/effect` …)。ext 打成自包含 bundle
(ADR-006,`packages/ext/scripts/build.ts` 不设 external),import 它就会把引擎的服务模块整套复制进插件;设计稿 F-09 记的是同一个事实。所以这三样**按上游逐字抄成纯函数**,
放在 `packages/ext/src/engine-transforms.ts`,每个注明出处行号;新测试 `engine-transforms.test.ts` 用**装着的上游**(`ConfigNormalize.normalize`,即引擎读用户文件的那条路,
`core/src/config.ts:138-148`)对同一份 v1 文档逐字段对比,上游一改即红。改名表另有一条从上游函数源码取出全部改名项、与抄本比集合的漂移锁。

### 第 1 项 —— 同意后,项目 agent 的权限规则生效

- **0.1.26**:`mergeProjectConfig` 在项目已同意时把 agent 条目原样(含 `permission`)并进 cfg,没同意时剥掉 `permission/model/disable/mode`
  (`git show origin/alpha:packages/ext/src/project-config.ts` `:151-155`、`:184-199`;调用处 `origin/alpha:packages/ext/src/plugin.ts:224`);
  v1 引擎再把 `permission` 合并到该 agent 上,agent 级覆盖全局(`origin/alpha:packages/opencode/src/agent/agent.ts:293`)。
  出厂技能 `agent-creator` 正是这样指导模型登记「只读助手」的(`origin/alpha:packages/ui-mac/resources/factory-skills/agent-creator/SKILL.md:31,40`)。
- **2.x 今天**:同意判定与剥离还在(`packages/ext/src/project-config.ts:151-159`),但翻译 `applyAgents` 只写 system / description / mode / model,
  `permission` 一律不写(`packages/ext/src/engine-transforms.ts:76-98`)⇒ 同意过的项目里,`agent-creator` 写出的 `edit: deny`、`bash: deny` 不生效,这个助手照样能改文件。
- **修法**:`applyAgents` 在条目带 `permission` 时把它翻成 2.x 规则推进该 agent 的 `permissions`:字符串 ⇒ `{action, resource:"*", effect}`;对象 ⇒ 每个 `[pattern, effect]` 一条;
  键按书写顺序(上游同样按 `Object.entries` 保序,`core/src/v1/config/permission.ts:9-19`),动作名经抄来的 `normalizeAction`(`bash`→`shell`、`task`→`subagent`、
  `write/patch/apply_patch`→`edit`)。没同意时 `permission` 早已被 `mergeProjectConfig` 剥掉,`applyAgents` 不需要另判。
- **改动**:`packages/ext/src/engine-transforms.ts`(`applyAgents`、抄来的 `normalizeAction`、注释里删掉「`permission` 一律不写」);测试见下。
- **证明**:
  - `plugin-host.test.ts` 新用例(真宿主、真权限服务、ext 生产默认导出;项目文档用 `agent-creator` 第 40 行那份样本):已同意 ⇒ `reader` 用上游真实的 `edit` 工具
    (`core/src/tool/plugin/edit.ts`,它在 `file-write.ts:74` 断言 `edit` 权限)改项目里的文件 ⇒ 被拒、文件不变;**反向臂**:同一份文档、未同意 ⇒ 同一次编辑生效。
    已知的坏(实跑后 `git restore`):`applyAgents` 不写规则 ⇒ 已同意那一臂也改成了文件,用例红。
  - `engine-transforms.test.ts`:同一样本经 `applyAgents` 得到的规则,逐条等于 `ConfigNormalize.normalize({ agent: { reader: … } })` 的 `agents.reader.permissions`
    (含 `bash`→`shell` 与 `read` 的两条模式规则);去掉改名 ⇒ 红。

### 第 2 项 —— JSONC 读法不改坏字符串,两处共用一个读法

- **0.1.26**:同一个缺陷早已存在 —— 自写剥离器对整段文本跑尾逗号正则(`git show origin/alpha:packages/ext/src/project-config.ts` `:251`)。这一项是修缺陷,不是回到 0.1.26。
- **2.x 今天**:ext `stripJsonc`(`packages/ext/src/project-config.ts:220-256`,正则在 `:255`)被 `mergeProjectConfig`(`:137`)与 `register.ts:39` 用;
  main 抄了一份(`packages/ui-mac/src/main/codepuppy-ext-trust.ts:56-90`,正则在 `:90`,`listProjectExecutables` 用,`:43`)。
  `{"command":{"c":{"template":"x,}"}}}` 读出 `x}`(设计稿 F-14 实跑);`register` 读进来再整份写回,把改坏的字符串落盘。
- **修法**:新建一个读法 `packages/ui-mac/src/shared/project-jsonc.ts`(零业务依赖,只依赖 `jsonc-parser`,ui-mac 已依赖 3.3.1,引擎同版本):
  `parse(text, errors, { allowTrailingComma: true })`,有错 ⇒ 视为坏文件(与引擎读配置同一调用与判法,`core/src/config.ts:137-146`)。
  ext 的 `mergeProjectConfig`、`register.ts` 与 main 的 `listProjectExecutables` 都改用它;两份 `stripJsonc` 删除。放在 `ui-mac/src/shared/` 是因为方向只能是 ext → ui-mac
  (先例 `shared/attachment-path`、`shared/project-hidden-dir`);`jsonc-parser` 从该文件所在包解析,ext 不新增依赖声明。
- **改动**:新 `packages/ui-mac/src/shared/project-jsonc.ts`;`packages/ext/src/project-config.ts`、`packages/ext/src/register.ts`、`packages/ui-mac/src/main/codepuppy-ext-trust.ts`。
- **证明**:
  - `register.test.ts`:现有文件含 `"template":"x,}"`、注释与尾逗号 ⇒ 经 `applyRegister` 登记一条新 agent 后写回的文本里仍是 `x,}`,新条目在;坏 JSONC 仍拒写。
  - ext 读路径:`mergeProjectConfig` 读同一份文档,合进来的命令模板是 `x,}`(加在现有的项目配置测试里)。
  - main:`codepuppy-ext-trust.test.ts` 用名字里带 `,}` 的 MCP 键(`"srv,}"`),`listProjectExecutables` 列出的正是 `srv,}`。
  - 已知的坏(实跑后 `git restore`):把共用读法换回正则剥离 ⇒ 三条都红(`x}`、`srv}`)。

### 第 3 项 —— 项目 MCP 的 `cwd`、`timeout`、`codemode`、OAuth 按 2.x 读的形状传

- **0.1.26**:项目 MCP 条目原样并进 cfg(`git show origin/alpha:packages/ext/src/project-config.ts` `:145`),v1 引擎直接读这些字段:
  `cwd`(`origin/alpha:packages/opencode/src/mcp/index.ts:661`)、`timeout`(`:583`、`:686`)、OAuth 的 `clientId`(`:550`);字段定义见 `origin/alpha:packages/core/src/v1/config/mcp.ts:11,20,27,34`。
- **2.x 今天**:`toServerConfig`(`packages/ext/src/engine-transforms.ts:34-49`)丢掉 `cwd`、`timeout`、`codemode`;OAuth 原样传驼峰,而 2.x 运行时只读下划线字段
  (`packages/core/src/mcp/oauth.ts:159,372,418`)。同一条目经上游读用户文件那条路得到的是带 `cwd` 与三段 `timeout` 的定义(设计稿 F-02 实跑)。
- **修法**:`toServerConfig` 按抄来的 `migrateMcp`(`core/src/v1/config/migrate.ts:81-107`)补齐:`cwd`;`timeout` 数字 ⇒ `{startup, catalog, execution}`;`codemode`;
  OAuth `clientId/clientSecret/scope/callbackPort/redirectUri` ⇒ `client_id/client_secret/scope/callback_port/redirect_uri`,`oauth:false` 保留。只补缺(全局优先)的规则不变。
- **改动**:`packages/ext/src/engine-transforms.ts`(`toServerConfig`);新 `packages/ext/src/engine-transforms.test.ts`;`plugin-host.test.ts` 一条断言。
- **证明**:
  - `engine-transforms.test.ts`:本地条目 `{type, command, cwd, environment, enabled:false, codemode:false, timeout:9000}` 与远程条目
    `{type, url, headers, oauth:{clientId, clientSecret, scope, callbackPort, redirectUri}, timeout}`、`oauth:false` 三份,`toServerConfig` 的结果逐字段等于
    `ConfigNormalize.normalize({ mcp: { s: entry } })` 的 `mcp.servers.s`;已知的坏:今天的 `toServerConfig` ⇒ 缺 `cwd` / `timeout`、OAuth 是驼峰,红。
  - `plugin-host.test.ts`「权威 · 项目可执行扩展的同意」那条:已同意后宿主 MCP 编辑器收到的项目条目带 `cwd` 与三段 `timeout`(只扩夹具与断言,不改用例名)。

### 第 4 项 —— 项目 agent 的旧 provider id 按引擎的规则改名

- **0.1.26**:项目 agent 的 `model: "azure-cognitive-services/…"` 原样并进 cfg,v1 引擎认得这两个 provider id
  (`origin/alpha:packages/opencode/src/provider/provider.ts:322`、`:595`),agent 能用。
- **2.x 今天**:这两个 id 在 2.x 已经没有;上游读用户文件时把它们改名(`packages/core/src/v1/config/migrate.ts:66-72` 的 `modelSelection` 调 `providerID`,表在 `:175-180`),
  ext 的 `modelRef`(`packages/ext/src/engine-transforms.ts:69-74`)不改名 ⇒ 项目 agent 指向一个不存在的 provider。
  项目命令的 `model` 在 2.x 上本来就不生效(插件的命令接口没有模型,`engine-transforms.ts:21-23`),所以只改 agent。
- **修法**:`modelRef` 的 provider 段经抄来的 `providerID`(`azure-cognitive-services`→`azure`、`google-vertex-anthropic`→`google-vertex`)。
- **改动**:`packages/ext/src/engine-transforms.ts`(`modelRef`、抄来的 `providerID`);`engine-transforms.test.ts` 加用例。
- **证明**:
  - `engine-transforms.test.ts`:`azure-cognitive-services/gpt-x`、`google-vertex-anthropic/claude-y`、`openai/gpt-z` 三个 agent,`applyAgents` 写出的 provider 逐个等于
    `ConfigNormalize.normalize({ agent: … })` 的 `model.providerID`;漂移锁:从上游 `ConfigMigrateV1.providerID` 的函数源码取出全部字符串字面量、筛出它会改名的那几个,集合必须等于抄本的键。
    已知的坏:去掉改名 ⇒ 前两个红;往抄本里多写或少写一项 ⇒ 漂移锁红。

### 顺序

1. **第 2 项**(共用读法)一个提交:跑 `packages/ext` 的 `register.test.ts`、`project-config.test.ts`、`plugin-host.test.ts`(读路径),`packages/ui-mac` 的 `codepuppy-ext-trust.test.ts`;两包 typecheck;ext 打包。
2. **第 3 项**一个提交:新 `engine-transforms.test.ts` + `plugin-host.test.ts`;ext typecheck。
3. **第 4 项**一个提交:`engine-transforms.test.ts`。
4. **第 1 项**一个提交:`plugin-host.test.ts` 新用例 + `engine-transforms.test.ts`;同时跑 `src/policy/register-policy.test.ts`(策略按 agent 读已配置规则,`catalog.ts` 的 `configured`)。

每个提交带本文件对应节的偏离记录与 `scripts/gate-files.tsv` 的条数同步(`plugin-host.test.ts` 是闸门文件;新 `engine-transforms.test.ts` 断言的是上游行为,登记为闸门文件)。
全部只跑相关测试,`~/.bun-versions/1.4.4/bin` 在 PATH 首位,共享预载隔离 HOME / XDG。

### 风险

- **R1 项目 agent 规则与用户全局规则的先后和 0.1.26 相反。** v1 是「全局在前、agent 覆盖」(`origin/alpha:packages/opencode/src/agent/agent.ts:293`);2.x 里 ext 的
  `agent.transform` 先于上游的配置 agent 插件,后者再把用户文件里的顶层 `permission` 推到每个 agent 末尾(`core/src/config/plugin/agent.ts:71`)⇒ 用户若写了顶层规则,它压过项目 agent 的同名规则。
  受影响面:本机用户文件没有 `permission`(设计稿 F-10),除本机外零租户。本段不修;要修需要像策略目录尾规则那样在激活后登记(`catalog.ts` 的 `ensureTail`),作为观察交回。
- **R2 同意后项目 agent 也能放宽权限**(如 `edit: allow`),与 0.1.26 相同;同意框只列 MCP 与插件(设计稿留档第 1 行)。本段照 0.1.26,不改同意语义,作为观察交回。
- **R3 抄来的三个函数会和上游漂移。** 由 `engine-transforms.test.ts` 用装着的上游逐字段对比、改名表用源码漂移锁兜住;每日同步跑到它就红。
- **R4 上游的 `edit` 工具要的服务(`FileWrite`、`FileMutation`、`Formatter`)不在 ext 的插件测试层里。** 先照 `packages/core/test/tool-edit.test.ts` 的托管方式把它们接进宿主;
  接不上就退回「真权限服务对该 agent 断言 `edit`」(即 `file-write.ts:74` 那一次),并在偏离记录写明。
- **R5 `jsonc-parser` 与旧剥离器的差别**:单引号字符串、注释、尾逗号的接受面以引擎为准;旧剥离器接受、`JSON.parse` 再拒的输入,新读法同样拒(坏文件照旧不注入、`register` 照旧拒写)。
- **R6 ext 多了一个 import 的 ui-mac 模块**(`shared/project-jsonc.ts`),接缝冻结 §4 列的是 7 个;本段不改那份文档,作为观察交回。

### 证明一览

| 项 | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| 1 | `plugin-host.test.ts` 新用例:已同意 ⇒ 真 `edit` 被拒、文件不变;未同意 ⇒ 编辑生效;`engine-transforms.test.ts` 规则 = 上游归一化 | 不写规则 ⇒ 已同意也改成文件;不改名 ⇒ `bash` 规则对不上 `shell` |
| 2 | `register.test.ts` 往返、项目配置读路径、`codepuppy-ext-trust.test.ts` 的 `srv,}` | 正则剥离 ⇒ `x}`、`srv}` |
| 3 | `engine-transforms.test.ts` 三份 MCP 条目 = 上游归一化;`plugin-host.test.ts` 同意用例里的字段 | 今天的翻译缺 `cwd`、`timeout`,OAuth 是驼峰 |
| 4 | `engine-transforms.test.ts` provider = 上游归一化 + 改名表漂移锁 | 不改名 ⇒ `azure-cognitive-services` 原样;抄本与上游不齐 ⇒ 漂移锁红 |

### 偏离记录

- 2026-11-12 · 第 3 项:翻译没有改 `toServerConfig` 本身,而是新加 `projectServerConfig`(在它之上补齐),只给项目 MCP 用。原因:云 MCP 的安装也调 `toServerConfig`
  (`cloud-websearch-kill.ts:440`,传入 main 按 2.x 形状写好的定义并加 `enabled: true`),装进去的条目要与定义逐字相等才铸 `codepuppy-cloud`
  (`packages/plugin/src/alpha-cloud-authority.ts` `governedMcpEvidence`);改共用函数会让它多出 `disabled: false`、OAuth 换名,云工具的权威就铸不出来(实测:三条云测试红)。
  同一原因,只有项目条目照上游把 `enabled: true` 写成 `disabled: false` · 第 3 项提交。
- 2026-11-12 · 第 1 项:上游真实的 `edit` 工具接进了宿主,没有走退路 —— FileWrite / FileMutation / Formatter 取各自节点的实现层(`mapLayer` 交出的那一层),
  其余依赖用宿主里同一份,所以 `edit` 的权限断言落在宿主的真权限服务上;已同意那一臂被拒的是 `Permission.BlockedError`(动作 `edit`、资源 `a.txt`)。
  证明拆成两个用例(已同意 / 未同意反向臂),各用一个新宿主,避免同一宿主里装两次 ext · 第 1 项提交。
- 2026-11-12 · 第 1 项:按编排器核对,规则先后保持 2.x(用户自己的顶层 `permission` 压过项目 agent 的规则,与 0.1.26 相反;R1),同意后项目 agent 可放宽照 0.1.26(R2),
  都不修;两点写进登记册新条目 `project-agent-permissions` 的 note(该条目登记本项恢复的决定,机制 `engine-transforms.ts`,证明即上面两个宿主用例与规则对比)。
  ADR-047 的权威保持表是登记册的摘要,本段没有同步它的条数 · 第 1 项提交。
- 2026-11-12 · 第 1 项提交里另加接缝文档 §4 一行(第 8 个 ext import 的 ui-mac 模块 `shared/project-jsonc`),按编排器核对 · 第 1 项提交。
