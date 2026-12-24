---
id: VERIFY-2026-12-22-t06-t07-opencode-267-probe
title: "T06 / T07 探针：OpenCode v2.6.7 受管嵌入与 Rust AI SDK 挂点"
kind: verification
scope: native
status: active
summary: "隔离验证当前受管引擎嵌入构建运行、定位 OpenCode 2.6.7 试合并 43 处冲突与 managed 缺口，并验证 opencode-ai 传输与中间件探针及 ADR-037 切换前置。"
owners: [owner]
last_reviewed: 2026-12-22
---

# T06 / T07 探针：OpenCode v2.6.7 受管嵌入与 Rust AI SDK 挂点

日期 2026-12-22。只做隔离探针：不切换生产引擎代次（ADR-037），不改上游树，不建 `packages/codepuppy-engine-native/`。机器可读汇总见 [probe-manifest.json](probe-manifest.json)。

| 输入 | 值 |
| --- | --- |
| CodePuppy HEAD | `792a9ed80aadc7d68ee7e54f91c7ed9f7a17028b` |
| 当前上游基线（HEAD 与 2.6.7 的 merge-base） | `33f94fce96`，引擎 2.2.5 |
| 固定上游 | OpenCode v2.6.7 `adc701182843aa571988547015c31c3117d3b82f`，基线到它 9093 个提交、17142 个文件变化 |
| 运行时 | Electron 42.3.3（`ELECTRON_RUN_AS_NODE=1`，Node 24.15.0）、Bun 1.4.4、rustc 1.99.1（`packages/ai-rs/rust-toolchain.toml` 固定） |

## 结论

| AC | 结论 | 依据 |
| --- | --- | --- |
| T06 · AC-01 | **部分通过。** 当前受管引擎（2.2.5 + CodePuppy 接管）按生产构建链真实构建，在 Node 24.15 里经 `startEngine` 起监听：Basic 口令 401/200、`codepuppy.ext` 进入 `active`、注入的 `codepuppy-*` agent 可见、`/api/event` 收到 `session.created`、`close()` 后 16–25 ms 退出且端口拒连。**2.6.7 树本身未起跑**：嵌入入口依赖的接管有 37 个路径在试合并里冲突，另有 managed 缺口，需 C3 先移植。 | §T06.4、§T06.5 |
| T06 · AC-12 | **定位完成，未修复。** managed 缺口、自动化默认开启、`LLMClient` 改名、`environment.ts` 删除、模型快照模块化等 8 项增量逐项给出 `commit:path:line`。 | §T06.2、§T06.3 |
| T06 · HC-03 | **已核。** 2.6.7 的 `start()` 签名向后兼容当前调用；不传 `lifecycle` 仍不续跑未释放的会话（N1 成立）。 | §T06.1 |
| T07 · AC-03 | **挂点可行，官方接口不足以直接接入。** `opencode-ai` 的 `Transport` / `HttpMiddleware` 经 9 组编译探针证实：每次调用恰好一次发送、SDK 不自行重试、中间件可改写或直接应答（零发送）、丢弃流即释放响应。但 2.6.7 没有 TS→Rust 桥，CodePuppy 用的监听路径也不收层替换。 | §T07.1–§T07.3 |
| T07 · AC-17 | **已核消费点。** 上游仓内除 `packages/ai-rs` 自身外没有任何 Cargo 清单依赖 `opencode-ai`；桌面与 cli-rs 不链接它。 | §T07.1 |

## T06：正式 2.6.7 嵌入入口

### T06.1 嵌入入口对比

| | 2.6.7 | 当前 CodePuppy |
| --- | --- | --- |
| 入口 | [`start(options, lifecycle?, transform?, remoteURLs?)`](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L118) | [`startEngine`](https://github.com/impharaon/alpha-code/blob/792a9ed80aadc7d68ee7e54f91c7ed9f7a17028b/packages/ui-mac/engine/engine-embed.ts#L102) 调 `start(options, undefined, transform)`（第 102 行） |
| 续跑未释放会话 | 只在传 `lifecycle` 时装（[process.ts:201](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L201)） | 不传，N1 不变 |
| 口令 | Basic，用户名 `opencode`（[process.ts:291](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L291)） | `withEngineAuthorization` 仍适用 |
| 无监听嵌入 | [`ServerFetch.makeWithContext(options, { overrides })`](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/fetch.ts#L23)，但 `serve` 无条件续跑会话（[fetch.ts:65](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/fetch.ts#L65)） | 不用 |
| CLI 宿主参照 | [server-process.ts:102](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/cli/src/server-process.ts#L102) | 构建链复用 `packages/cli/vite.node.config.ts` 的 `mainConfig` |

### T06.2 managed 缺口

2.6.7 删除了 `packages/core/src/config/managed.ts`（`ConfigManaged.Document`，标签 `Config.ManagedDocument`）。CodePuppy 从未改过它，所以合并会静默删掉它；但下面两个 CodePuppy 持有的文件仍引用它：

- 接管文件 [`packages/core/src/config.ts`](../../../packages/core/src/config.ts) 第 22、293、304 行（试合并 14 处冲突）。
- 自有文件 [`packages/core/src/config/codepuppy-project-gate.ts`](../../../packages/core/src/config/codepuppy-project-gate.ts) 第 47、522、586 行。它不冲突，合并后会直接编译失败。

2.6.7 把托管文档改成普通 `Document`（[config.ts:368](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/config.ts#L368)、[388](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/config.ts#L388)），没有子类。所以这不是改名：项目闸门的“紧跟托管策略”不能再用 `instanceof` 判断，只能从托管来源集合或在 `config.ts` 接管里按位置得出。

### T06.3 影响嵌入的其他增量

| 增量 | 证据（2.6.7） | 对 C3 的含义 |
| --- | --- | --- |
| 自动化默认开启 | `start()` 无条件 fork `Automation.Service.run`（[process.ts:205](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L205)）；旧实验开关 `schedules` 删除，配置 `automations` 缺省为 true（[automation.ts:412](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/automation.ts#L412)） | 与 ADR-022 的唯一调度权威冲突。需 owner 决定，或注入 `automations:false` 并登记 ADR-048#sovereignty 权威项 |
| 一次性搜索索引构建 | [process.ts:207](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L207) | 复核围栏与数据根 |
| 选项拆分 | `AppOptions` + 监听字段，新增 `instructions.claude`（[options.ts:39](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/options.ts#L39)） | `buildEngineServerOptions` 需传 `instructions.claude=false`，或保留 #1994 的等价接管 |
| 新的免口令升级 | 浏览器隧道、机器链路（开启时）、MCP 客户端票据（[process.ts:303](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/process.ts#L303)） | 对照进程内 fetch 包装与出网围栏复核 |
| `LLMClient` → `AI.Service` | [app-node-platform.ts:76](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/effect/app-node-platform.ts#L76)；`@opencode/ai/route` 导出已删 | 接管文件 `compaction.ts` 第 9、17、25、259 行需重写 |
| `environment/environment.ts` 删除 | 拆为 `host.ts`、`path.ts`、`workspace-connector.ts` | ADR-051 的执行宿主接缝需重新落点 |
| 模型快照改为模块 | `rawTextPlugin` 把 `modelsSnapshot` 当作 `models-dev/bundled.ts` 的源码（[vite.node.config.ts:20](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/cli/vite.node.config.ts#L20)），该模块须导出 `bundled` | [build-engine.ts](https://github.com/impharaon/alpha-code/blob/792a9ed80aadc7d68ee7e54f91c7ed9f7a17028b/packages/ui-mac/scripts/build-engine.ts#L60) 第 60 行传原文 `"{}"`。推断（未在 2.6.7 上构建）：I-46 的空目录做法需改成模块形态 |
| `env_secrets` 实验开关 | [flag.ts:61](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/schema/src/config/flag.ts#L61) | 与 ADR-050 重叠，保持关闭 |

### T06.4 接管清单存活与试合并

`scripts/north-star-guard.sh --print-takeover` 今天输出 **64** 条（派单写的 49 条已过时）。对每条做基线 / HEAD / 2.6.7 三方 `git merge-file`：

| 三方结果 | 条数 |
| --- | --- |
| 文本冲突 | 34 |
| 上游删除、CodePuppy 修改（`environment/environment.ts`、`core/test/mcp.test.ts`、`core/test/mcp-oauth.test.ts`） | 3 |
| 两边都改、自动合并干净 | 20 |
| 只有 CodePuppy 改 | 7 |

冲突最多的是 `mcp/index.ts`（35 处）、`mcp/client.ts`（20）、`config.ts`（14）、`mcp/oauth.ts`（12）、`shell.ts` 与 `permission.ts`（各 10）。逐条见 manifest `t06.takeoverSurvival.paths`。

在只读的临时克隆里用 `git merge-tree --write-tree HEAD adc7011828` 做全树试合并：**43 个冲突路径**（39 个内容冲突、4 个修改/删除）。其中 37 个是接管路径，另外 6 个是 `bun.lock`、`patches/@modelcontextprotocol%2Fclient@2.3.1.patch`、`AGENTS.md`、`CHANGELOG.md`、`.gitignore`、`.github/pull_request_template.md`。与设计 §2 引用的“43 个三方试合并冲突路径”一致。

### T06.5 运行时探针（当前受管引擎）

做法：

1. 引擎包用 `build-engine.ts` 的副本构建，与原脚本只差绝对导入路径和输出目录：vite 7.36 s，`engine.mjs` 15,827,186 字节，38 个原生资源。
2. `@codepuppy/ext` 用 `packages/ext/scripts/build.ts` 的副本构建，同样只改输出目录：`server.js` 3,657,206 字节，另有 `bundled-tools.json`。
3. 驱动照抄 `test-fixtures/process-fence/engine-embed-driver.ts` 的顺序：装生产执行宿主 → 发布启动文档 → `injectCodePuppyConfig` → 预载 ext → 从构建产物 `engine.mjs` 导入 `startEngine`。
4. 在 Electron 的 Node 模式下运行，HOME、XDG_*、TMPDIR 全指向临时沙箱，cwd 设在沙箱里的 `userData/engine-scratch-cwd`。

观察结果：

| 项 | 结果 |
| --- | --- |
| 版本 / 宿主 | `engine=2.2.5 node=24.15.0 electron=42.3.3`，`onDispatch` 在 `start()` 内同步调用 |
| `/api/info` | 无口令 401，有口令 200 |
| 插件 | 58 个全部 `active`，含 `codepuppy.ext` |
| 配置注入 | `injection ok=true`，`/api/agent` 列出 `codepuppy-ask`、`codepuppy-readonly`、`codepuppy-unsandboxed` |
| SSE | `/api/event` 200 `text/event-stream`，事件 `server.connected`、`session.created`（含新会话 id） |
| 关闭 | SIGTERM → `engine.close()` 用时 16–25 ms，退出码 0，之后端口拒连 |

探针中途发现的三件事都属于探针夹具，已修正后重跑：

- 生产 spawn floor 拒绝不含 `(deny file-write*)` 的配置。
- spawn floor 会在 cwd 试写。
- ext 要求全局根是规范路径（macOS 上 `/tmp` 是指向 `/private/tmp` 的链接）。

另有一处探针缺陷在记录前被发现：Bun 报告的 importer 是 `/private/tmp/...`，外部化钩子起初没匹配上，引擎被从源码打进了驱动。修正后驱动只 `import ... from ".../iso/engine.mjs"`，版本输出由 `local` 变为 `2.2.5`，可证明用的是构建产物。

未覆盖：模型回合、工具执行、MCP 连接、v1 旧会话转换、Windows，以及 2.6.7 树本身。

## T07：模型请求挂点

### T07.1 2.6.7 的模型调用点

- 官方回合在 [step.ts:146](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/session/runner/step.ts#L146) 调 `llm.stream(prepared.request, prepared.options)`，`llm` 是 `AI.Service`（TS 的 `@opencode/ai`）。`AI.Service` 是全局层节点 `LayerNodePlatform.aiClient`（[app-node-platform.ts:76](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/effect/app-node-platform.ts#L76)）。它除 `stream`、`generate`、`compact` 外还带图像、视频、语音、转写、决策、嵌入（[ai-service.ts:12](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/ai/src/ai-service.ts#L12)）。
- 公开钩子 `session.hook["model.request" | "http.request" | "http.response"]`。形状从基线到 2.6.7 未变（[session.ts:85–110](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/plugin/src/effect/session.ts#L85)）。`model-request.ts` 把 `http.request` / `http.response` 包成 `StreamOptions.http` 中间件交给 `llm.stream`；`before.response` 存在时不出网（[model-request.ts:664–669](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/core/src/session/model-request.ts#L664)）。CodePuppy ext 现在在这两个钩子上挂平台凭据与线路改写、供应商白名单（[plugin.ts](../../../packages/ext/src/plugin.ts) 第 460、468 行）。
- **2.6.7 没有 TS→Rust 桥**：`packages/ai`、`core`、`server`、`cli` 都没有 Node-API / FFI 引用。两者唯一的联系是 `packages/ai/script/catalog.ts` 往 `ai-rs` 同步字节相同的目录。除 `packages/ai-rs` 外没有任何 Cargo 清单依赖 `opencode-ai`。

### T07.2 `opencode-ai` 清点

位置：`packages/ai-rs/crates/opencode-ai`，版本 0.1.1，edition 2024，`rust-version` 1.88，`unsafe_code=deny`。

- 默认特性：`rustls-ring`、`openai`、`anthropic`、`google`、`openai-compatible`、`catalog`。
- 公开传输接缝：
  - [`Transport::send(HttpRequest) -> BoxFuture<Result<HttpResponse, TransportError>>`](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/ai-rs/crates/opencode-ai/src/transport/mod.rs#L198)
  - 中间件 `HttpMiddleware::handle(request, next)`（第 207 行）
  - 客户端级 `ClientBuilder::transport` / `middleware`，以及每次调用的 `RunOptions`（含 WebSocket）
- 流事件：`StreamEvent`（文本、推理、工具输入、工具调用、步骤结束、`Finish{usage}`、`Raw` 等）。
- 环境密钥兜底：`AuthSource::Env` 在没给显式密钥时读环境变量（[provider.rs:236](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/ai-rs/crates/opencode-ai/src/provider.rs#L236)）。各供应商的 `from_env()` 构造器使用它；`OpenAiCompatible::new()` 是 `AuthSource::None`。
- 流式文本调用没有显式取消令牌（只有媒体任务有 `cancel_fn`），取消靠丢弃。

### T07.3 隔离编译探针

探针 crate 放在仓库外的临时目录，以路径依赖固定版本的 `opencode-ai`（`default-features=false`，特性 `openai`、`openai-compatible`、`anthropic`、`google`，不编 reqwest / rustls）。依赖锁沿用上游 `packages/ai-rs/Cargo.lock`（tokio 1.54.1、schemars 1.2.3、serde_json 1.0.157），一次性从 crates.io 下载。所有探针用计数 `Transport`，不出网。

命令与结果：

```text
cargo test --offline --test transport_seam --test ambient_key -- --test-threads=1 --nocapture
transport_seam: 8 passed; ambient_key: 1 passed
```

| 探针 | 断言 | 观察 |
| --- | --- | --- |
| P1 自定义节点 | `OpenAiCompatible::with_id(id, base).api_key(k)` 恰一次发送 | `sends=1 POST http://127.0.0.1:9/v1/chat/completions`，`Authorization: Bearer k`，`usage{in 3, out 2, total 5}` |
| P2 Anthropic 经网关地址 | 恰一次发送 | `sends=1 .../v1/messages?beta=true`。供应商 id 为 `anthropic` 时走 beta 路径（[anthropic_messages.rs:646](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/ai-rs/crates/opencode-ai/src/protocols/anthropic_messages.rs#L646)） |
| P3 Gemini | 恰一次发送 | `sends=1 .../models/gemini-x:streamGenerateContent?alt=sse`，凭据头 `x-goog-api-key` |
| P4 供应商错误 | SDK 不重发 | 429 / 500 / 503 均 `sends=1`，`retryable=true`，429 带 `retry_after=1s` |
| P5 中间件直接应答 | 零发送 | `sends=0`，流照常产出文本 |
| P6 中间件改写 | 改 URL 与凭据后恰一次发送 | `sends=1 https://gateway.invalid/v1/chat/completions`，`Bearer platform-token` |
| P7 读到一半丢流 | 响应体被释放 | `sends=1`，丢弃后释放 |
| P8 等响应头时超时 | 在途发送被丢弃 | `timed_out=true sends=1 send_future_dropped=true` |
| P9 环境密钥 | `from_env` 读环境 | 无密钥时发送前报错（0 次发送）；设了 `ANTHROPIC_API_KEY` 即被带出；`OpenAiCompatible::new()` 不读 `OPENAI_API_KEY`；显式密钥优先 |

### T07.4 三路线、钩子、单次发送、用量与取消的对应

| CodePuppy 需求 | 在 `opencode-ai` 上的落法 | 证据 |
| --- | --- | --- |
| 平台 Gateway | 无密钥或显式密钥的供应商，加每次调用的中间件改写地址和平台凭据头（等同现有 ext 的 `http.request`） | P6 |
| BYOK | 供应商构造器加显式 `api_key`；禁止不带密钥的 `from_env()` | P2、P3、P9 |
| 自定义节点 | `OpenAiCompatible::with_id(id, 设置里的地址)` 加显式密钥 | P1 |
| 供应商白名单 | 留在 TS 的 `model.request`，它在调用 `AI.Service` 之前执行 | plugin.ts:468 |
| 单次发送权 | 每次流调用一次 `send`，SDK 不重试；重试预算仍归 `SessionRunnerRetry` | P1–P4 |
| 直接应答 | 中间件返回响应即零发送，对应 `before.response` | P5 |
| 取消 | 丢弃流或在途 future 即释放；桥接层须把 Effect 中断 / `AbortSignal` 转成丢弃 | P7、P8 |
| 用量 | `Finish.usage` 给出 in / out / total 和按供应商 id 的原始用量；计费仍以 Gateway 为准 | P1–P3 |
| 重定向 | SDK 请求缺省 `RedirectMode::Follow`；CodePuppy 的传输不得跨跳转发凭据 | P1、P2 |

### T07.5 判定与 T12 前置

**官方接口不足以直接接入。** 理由：

- 上游没有 TS→Rust 桥。
- CodePuppy 使用的监听路径 `start()` 不接受层替换（[routes.ts:140](https://github.com/anomalyco/opencode/blob/adc701182843aa571988547015c31c3117d3b82f/packages/server/src/routes.ts#L140) 的 `overrides` 只经 `ServerFetch` 传入）。
- `ServerFetch` 路径会无条件续跑会话，违反 N1，也没有监听。

**最小候选（供 T12 评审，未实施）：** 沿用 `build-engine.ts` 现有的 `packageManagerAdapters` 构建期替换（L1，与 ADR-051 的 FSUtil 同一机制）。加一个适配模块，重新导出 `app-node-platform`，把 `aiClient` 换成一个层：

- `stream`、`generate`、`compact` 调 CodePuppy 自有 Node-API 模块（包装 `opencode-ai`），每个 HTTP 尝试经 `StreamOptions.http` 回到 TS 钩子，再走受控 Node 传输（保留出网代理）；
- 图像、视频、语音、转写、决策、嵌入委托原 TS 层。

这样不新增 `UPSTREAM_EXCLUDES`。备选是 L3 在 `server/src/process.ts` 的 `start()` 里透传 `overrides`（新接管）。

由此 `packages/codepuppy-engine-native/` **有条件地需要**：仅作 Node-API 包装，按目标架构独立构建，加载时校验 N-API 版本（ABI 判断为推断，未测）。

T12 开工前须满足：

- **ADR-037**：把模型协议实现从 TS `@opencode/ai` 换成 `opencode-ai` 视为独立代次变更，要有独立 Issue / PR / 决策、六轴能力清点和反转门禁。
- **ADR-048#sovereignty**：`l1r-platform-credential-header`、`l1r-output-caps` 与供应商白名单在原生层就位后必须照旧通过。
- **ADR-061**：创建 crate 前按精确包名、清单路径和加载方登记；桌面不得链接 `opencode-ai`。

未验证：

- OpenAI Responses 与 WebSocket 模式；
- Bedrock（SigV4 读 `AWS_*` 环境）与 Vertex（ADC 读环境 / 元数据）；
- 真实出网、工具调用流、Node-API 编组开销；
- TS `LLMRequest` 与 `opencode_ai::Request` 的序列化等价。

## 剩余动作

**C3**

- 在隔离升级分支移植 37 个冲突接管路径和 6 个其他冲突。
- 用非 `instanceof` 方式重写项目闸门的托管判断。
- 由 owner 决定自动化默认值并注入，补 ADR-048#sovereignty 权威项。
- 重新落点 ADR-051 环境接管与 `compaction.ts` 的 `LLMClient`。
- 给 `build-engine` 一个模块形态的 `modelsSnapshot`，然后在升级后的树上重跑同一套构建与运行时探针。

**T12**

- 先完成 §T07.5 的三项前置。
- 再用真实 Node-API 模块重跑 P1–P9（含反转：关掉原生层后同一入口必须回到 TS 路径并被计数识别）。

## 复现

探针脚本不入库（写入范围限本目录），步骤如下：

1. `git archive adc7011828 packages/ai-rs` 解到临时目录。探针 crate 以路径依赖引用 `crates/opencode-ai`，复制上游 `Cargo.lock` 与 `rust-toolchain.toml`。按 §T07.3 的命令运行，`CARGO_BUILD_JOBS=2`。
2. 复制 `packages/ui-mac/scripts/build-engine.ts` 与 `packages/ext/scripts/build.ts`，只把导入改为绝对路径、输出改到临时目录，然后用 `bun` 运行。
3. 给 `engine.mjs` 前置四行 CommonJS 前导（与 `electron.vite.config.ts` 提供的相同），拷贝 `assets/`。用 `Bun.build` 打包驱动与 `src/main/execution-file-worker.ts`，`engine-embed` 外部化到该 `engine.mjs`（importer 要用 realpath）。
4. 用 `ELECTRON_RUN_AS_NODE=1 <electron> driver.js` 运行，给最小围栏配置（`(deny file-write*)` 加沙箱 subpath 放行）和 `OPENCODE_PHOTON_WASM_PATH`（驱动包在仓库外，解析不到 photon）。
5. `git clone --shared --no-checkout` 到临时目录，运行 `git merge-tree --write-tree --name-only HEAD adc7011828`。

收尾：临时目录与克隆均已删除，无残留进程。探针期间仓库内未产生新文件（`git status` 干净，已忽略目录的时间戳早于探针）。
