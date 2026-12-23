---
id: VERIFY-2026-12-22-t12-rust-ai-sdk-g9
title: "T12：本地 Rust AI SDK 隔离验证与 G9 门禁"
kind: verification
status: active
summary: "在真实本地 TCP/SSE 回环对端上验证锁定上游 opencode-ai 平台网关、BYOK、自定义端点单次发送与断流取消，并记录 ADR-037 六轴切换缺口与 G9 门禁证据。"
owners: [owner]
last_reviewed: 2026-12-22
---

# T12：本地 Rust AI SDK 隔离验证与 G9 门禁

日期 2026-12-22，macOS arm64。产品基线 `alpha-code@8c02e4feea`，回执已在第四批的提交上重跑，具体提交见其中的 `codepuppyRevision`。规格 `alpha-work@624bdac`，固定上游 OpenCode v2.6.7 `adc701182843aa571988547015c31c3117d3b82f` 的 `opencode-ai` 0.1.1。前置探针见 [T06 / T07](../2026-12-22-t06-t07-opencode-267-probe/README.md)。机器可读回执见 [t12-evidence.json](t12-evidence.json)。

## 结论

**生产没有切换，AC-03 仍未通过。** SDK 本身在隔离环境里满足三路、单次发送和取消的要求，回执状态记为 `isolated-verified-pending-adr037-production-switch`。

| AC / 门禁 | 结论 | 依据 |
| --- | --- | --- |
| AC-03 | **隔离已验证，待生产切换。** 平台、BYOK、自定义节点各发一次，流、工具调用、用量正确，取消即断开。但没有一条经过受管引擎或用户的“发送”，Windows 也没有跑 | 下文各场景 |
| AC-12 | **本任务的部分已核。** 429 / 503 分级为可重试，SDK 自己不重发，重试权仍在 `SessionRunnerRetry`。上游版本、来源或回执与登记不一致时 G9 指名失败 | BYOK、G9 |
| AC-17 | **已核。** 23 个桌面包都不链接 `opencode-ai`，仓库里也没有引擎原生模块或它的加载方 | G9 |
| G9 | 对本仓通过。[rust-workspaces.json](../../../scripts/native-architecture/baseline/rust-workspaces.json) 的 7 个反例和被改坏的回执都被拒绝 | [g9.cases.ts](../../../scripts/native-architecture/g9.cases.ts) |

## 复现

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 与 cargo 须在 PATH
bun scripts/native-sdk-probe/verify-t12.ts            # 约半分钟，重写回执
(cd packages/ui-mac && bun test ./src/main/native-architecture.fast.test.ts)   # G9 的用例从这里运行
bun scripts/native-architecture/g9.ts                 # 只跑门禁
```

- 本地须有固定的上游提交。`packages/` 与 `codepuppy-desktop/` 有未提交改动时拒绝运行，因为回执要指明它说的是哪个版本。
- 回执不含时间、端口、路径和令牌，输入不变时逐字节相同。它记录了脚本的摘要，脚本改了而没有重跑，G9 就失败。
- 临时目录在结束、失败或收到信号时删除。cargo 经 `gate slot` 排队，先离线构建，只有缺少锁定的包时才下载。本次全部来自本机缓存。

## 怎么测的

- 上游源码由 `git archive` 取到仓库外，沿用上游 `Cargo.lock`。用到的 73 个包都在上游锁文件里，没有偏离。
- 客户端 [t12-client.rs](../../../scripts/native-sdk-probe/t12-client.rs) 是独立进程，每个场景一个。它在 SDK 公开的 `Transport` 接缝上用真实 TCP 套接字收发 HTTP/1.1，只连 `127.0.0.1`，去别处的请求会被拒绝并计数，结果为 0。
- 端点 [loopback-endpoint.ts](../../../scripts/native-sdk-probe/loopback-endpoint.ts) 在另一个进程里，请求次数、请求头和断线都由它判定，不靠 SDK 自报。
- 端点只应答当前场景应走的那一条路径（含查询串），其余一律回答 404。它记录每个请求的方法、路径和实际应答的状态码，回执里逐场景保留。
- 端点回放的是上游测试库里真实供应商的录音，每 97 字节切一块，事件、行和 JSON 都会从中间断开。429 / 503 的正文按上游分类测试里的形状编写，不是录音。
- 没有访问外部模型，没有费用。

## 场景

| 场景 | 端点收到的请求 | 观察 |
| --- | --- | --- |
| 平台 Gateway | 1 | `/v1/chat/completions`。供应商地址是不可解析的 `provider.invalid`，中间件改写到端点并加上平台凭据与 `x-correlation-id`，两者原样到达。改写前没有凭据。收到文本、`get_weather {"city":"Paris"}`、用量 566 / 156 / 722 |
| BYOK Anthropic | 1 | `/v1/messages?beta=true`，`x-api-key` 为显式密钥，用量 15 / 4 / 19 |
| BYOK Gemini | 1 | `:streamGenerateContent?alt=sse`，`x-goog-api-key` 为显式密钥，用量 9 / 1 / 10 |
| BYOK，`AuthSource::None` | 各 1 | 环境里放了 5 个供应商密钥变量，请求中没有任何凭据头，也找不到环境里的值 |
| BYOK，429 与 503 | 各 1 | 两个状态码分别记录、分别核对。错误标为可重试，429 带回 `retry-after` 1 秒。之后再等 1.5 秒，没有第二个请求 |
| 自定义节点 | 1 | `/lab/v1/chat/completions`，`OpenAiCompatible::with_id("my-lab", …)`，`Authorization` 为该节点的密钥，用量 25 / 3 / 28 |
| 取消：流到一半 | 1 | 第一段文本之后丢弃流，端点在发第二段之前看到断线。客户端此时仍在运行，断线不是进程退出造成的。残留套接字 0，残留任务 0 |
| 取消：响应头之前 | 1 | 丢弃在途调用，端点还没有应答就看到断线。残留同为 0 |

四个对照说明这些检查会失败：

- 连续调用两次，端点数到 2。
- `from_env()` 不带密钥时，环境里的密钥确实会发出去，并被认出来。
- 不丢弃流时，连接保持，第二段照常读完。
- 让客户端走错路径（去掉 `/lab`），端点回答 404，场景得不到回答。

另外手工把客户端的“丢弃流”改成“泄漏流”，端点看不到断线，场景随之失败。

## 反转对照

`engineNative.registered` 为 `false`，仓库里没有 `packages/codepuppy-engine-native/`，`packages/` 与 `codepuppy-desktop/` 的产品代码也没有提到它。同一次运行里执行了桌面的 [foundation_proof_c5](../2026-12-22-c5-foundation-proof/README.md)，4 个用例通过：从“发送”按下到本机模型端点，3 条提示对应 3 个请求，没有重复，也没有桌面自己发出的请求。另有 1 个请求是引擎给新会话起标题，不属于回合。调用点是 `packages/core/src/session/runner/step.ts:110`，即 TypeScript 的 `@opencode/ai`。

两点限制：

- 这证明的是现状。原生层不存在，所以“关掉它就回到 TypeScript”现在无从测试，要由切换时的门禁证明。
- 单次发送的依据只有 `foundation_proof_c5`。T06.5 没有跑过模型回合，不能作为依据。

## ADR-037#switch 六轴清点

行号由脚本从 git 查出，原文不在或不唯一时停止。完整出处见回执的 `capabilityInventory`。**六轴都有缺口，因此不允许切换。**

| 轴 | 已证明 | 缺口 |
| --- | --- | --- |
| 凭证面 | 三路的凭据都能经 `HttpMiddleware` 或显式密钥到达 | 没有桥把 `http.request` 钩子接到中间件。桥必须每次给显式密钥或 `AuthSource::None`，否则会读环境 |
| 工具运行时 | 工具调用能完整流出 | 带回工具结果的那次请求没有测。`agent_loop` 会在 Rust 里执行工具，不得使用 |
| 插件钩子 | 无 | 受管引擎入口 `start()` 不接受层替换，三个钩子没有与 SDK 相接的位置 |
| 事件 / 投影面 | 文本、工具、用量事件在 Rust 侧正确 | 没有比对两边事件的 JSON 是否等价 |
| 持久化面 | 无，写入仍只在引擎 | 思考签名等供应商元数据能否往返没有验证 |
| 审批 / 权限面 | 无，审批在 `executeTool` 之前，不在 SDK 内 | 没有在 SDK 之上跑过带审批的回合 |

切换之前还须具备：

- **ADR-037#switch**：独立的 Issue、决策和变更，并有一道从用户入口驱动、撤回切换就转红的门禁。
- **ADR-048#sovereignty**：原生层就位后，`l1r-platform-credential-header`、`l1r-output-caps`、`provider-allowlist` 的证明照旧通过。
- **ADR-061#rust**：先按包名、清单和加载方登记，再创建 `codepuppy-engine-native`。

## G9 检查什么

| 检查 | 失败条件 |
| --- | --- |
| `source-ownership` | 上游清单与 `pins.opencode` 不同，或任何来自 Rune 仓库的依赖没有落在唯一的固定版本 |
| `manifest-classification` | 有清单不属于桌面、上游、引擎原生三类，或未登记就出现引擎原生包。登记后包名、路径、加载方、`desktopLink` 必须全部相符 |
| `resolved-dependency-closure` | 23 个桌面包中任何一个声明或间接链接引擎专用库，报出路径 |
| `actual-loader` | 桌面源码按名加载动态库，或未登记时有产品代码提到引擎原生模块 |
| `desktop-model-dispatch` | 桌面的非测试代码出现模型调用路径。是不是测试只看它在 `codepuppy-desktop/tests/` 里，或只经 `#[cfg(test)]` 引入，不看文件名。`/v1/models`、`/v1/cloud/jobs`、`/v1/tools/*` 不受限 |
| `t12-evidence` | 回执缺失、过期、含凭据、任一场景不是恰好一次、路径或状态码不符、工具调用增量为 0，或在未登记时声称生产已切换 |

G9 是静态检查，看不出运行时拼出来的路径。它已接入 `check.ts`，随每次原生架构检查运行。`native-architecture.fast.test.ts` 运行它的全部反例。

## 没有证明的

- 真实供应商或真实 Gateway、TLS、代理、重定向，以及 SDK 自带的 `ReqwestTransport`。
- Windows 与安装包。
- Node-API 模块及其开销，TypeScript 与 Rust 请求的序列化等价。
- OpenAI Responses、WebSocket、Bedrock、Vertex。
