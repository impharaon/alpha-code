---
id: VERIFY-2026-12-22-t12-rust-ai-sdk-g9
title: "T12：本地 Rust AI SDK 隔离验证与 G9 门禁"
kind: verification
scope: native
status: active
summary: "在本机 TCP/SSE 回环端点上验证固定上游的 opencode-ai：三路单次发送与取消，以及 ADR-037#switch 六轴的隔离证明和反转对照。生产没有切换，六轴的生产缺口与切换前提单独列出。"
owners: [owner]
last_reviewed: 2026-12-22
---

# T12：本地 Rust AI SDK 隔离验证与 G9 门禁

日期 2026-12-22，macOS arm64。回执针对的产品提交见其中的 `codepuppyRevision`，本次为 `alpha-code@739420883c`。规格 `alpha-work@624bdac`，固定上游 OpenCode v2.6.7 `adc701182843aa571988547015c31c3117d3b82f` 的 `opencode-ai` 0.1.1。前置探针见 [T06 / T07](../2026-12-22-t06-t07-opencode-267-probe/README.md)。机器可读回执见 [t12-evidence.json](t12-evidence.json)。

## 结论

两件事要分开看：

- **六轴隔离证明：已通过。** Rust SDK 在独立进程里，经一座探针用的桥接到引擎自己的钩子、工具、审批和存储模块上，六个轴各有断言和一个会失败的对照。
- **ADR-037#switch 生产切换：没有做，也没有授权。** 受管引擎里没有这座桥，用户的“发送”仍然走 TypeScript。AC-03 因此仍未通过，回执状态仍是 `isolated-verified-pending-adr037-production-switch`，`switchAllowed` 仍为 `false`。

| AC / 门禁 | 结论 | 依据 |
| --- | --- | --- |
| P0-03、AC-03 | **隔离已验证，待生产切换。** 平台、BYOK、自定义节点各发一次，流、工具调用、用量正确，取消即断开。六轴在桥上通过。但没有一条经过受管引擎或用户的“发送”，Windows 也没有跑 | 场景、六轴隔离证明 |
| AC-12 | **本任务的部分已核。** 429 / 503 分级为可重试，SDK 自己不重发，重试权仍在 `SessionRunnerRetry`。分级与 TypeScript 两个版本一致。上游版本、来源或回执与登记不一致时 G9 指名失败 | BYOK、事件轴、G9 |
| AC-17 | **已核。** 23 个桌面包都不链接 `opencode-ai`，仓库里也没有引擎原生模块或它的加载方 | G9 |
| G9 | 对本仓通过。[rust-workspaces.json](../../../scripts/native-architecture/baseline/rust-workspaces.json) 的 7 个反例和被改坏的回执都被拒绝 | [g9.cases.ts](../../../scripts/native-architecture/g9.cases.ts) |

## 复现

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 与 cargo 须在 PATH
bun scripts/native-sdk-probe/verify-t12.ts            # 约半分钟，首次编译桌面时一分多钟；重写回执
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
- 六轴的场景在 [switch-axes.ts](../../../scripts/native-sdk-probe/switch-axes.ts)，桥是 [rust-bridge.ts](../../../scripts/native-sdk-probe/rust-bridge.ts)：同一个客户端程序的另一种模式，一个进程跑多次调用，两边用 JSON 行通信，不是 Node-API。桥实现的是引擎 `LLMClient.stream(request, { http })` 的 `http` 中间件契约，所以引擎的钩子不用改就能接上，读写响应正文的除外（见清点）。
- 宿主侧 [host-turn.ts](../../../scripts/native-sdk-probe/host-turn.ts) 用的是产品源码里的模块，不是仿写：钩子注册表 `PluginHooks`，平台凭据、地址改写和供应商白名单函数，事件发布与消息归并，存储消息的编解码，下一次请求的消息转换。回合循环、工具和审批决定由探针自己提供。
- Rust 进程在 SDK 之下给每个请求加一个 `x-t12-rust-call` 头，钩子碰不到它。端点据此判定请求是不是 Rust 发的，反转对照也靠它转红。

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

## 六轴隔离证明

回执的 `switchAxes` 一节。任何一条断言不成立，脚本就退出并且不写回执。

| 轴 | 场景与结果 | 对照：检查确实会失败 |
| --- | --- | --- |
| 凭证面 `credentials` | 平台、Anthropic、Gemini、自定义四路配置的都是不可解析的 `.invalid` 地址，每次调用都是 `AuthSource::None`，地址和凭据只来自 `http.request` 钩子。各 1 个请求，凭据头正确，没有环境里的密钥，平台凭据也不会出现在别的路上。后三路缺密钥时各发 1 个不带凭据的请求，得到 401，不可重试，**付费网关收到 0 个** | 故意把自定义路的调用送到付费网关，网关数到第 2 个 |
| 工具运行时 `toolRuntime` | 第一轮流出 `get_weather {"city":"Paris"}`，宿主执行 1 次，第二轮带回调用和结果，得到 “Paris is sunny.”。**一共 2 个请求**，宿主执行工具期间端点只收到 1 个。第二轮的消息与上游 TypeScript SDK 当时发给真实供应商的相同，只少该供应商特有的 `reasoning` 字段。客户端源码里没有 `agent_loop` | 工具执行时多等 0.3 秒，SDK 若自带循环，请求会先到 |
| 插件钩子 `pluginHooks` | `model.request` 用产品的白名单函数拒绝，0 个请求。`http` 中间件直接应答，0 个请求。改写地址和头，1 个请求。`model.request` 加的头和 `http.request` 换掉的 JSON 正文，经 Rust 和 TypeScript 两条路都到达端点，两边正文相同。`http.response` 看到 200 与 429 的状态和头，每个请求一次。这个钩子抛错时调用失败，不产生事件，也不重发。流到一半触发 `AbortSignal`，端点在发剩余部分之前看到断线，Rust 进程仍在，残留任务和套接字为 0，同一进程的下一次调用正常 | 白名单内的供应商照常放行。没有信号时连接保持，流读到结尾。两条路各去掉这个头或换回原来的正文，共 4 次，同一条断言都指名失败 |
| 事件 `events` | 6 段录音、相同的分块，分别交给 Rust、固定上游的 `AI.Service.stream`（2.6.7）和今天引擎的 `LLMClient.stream`（2.2.5）。三者的请求正文相同，Rust 与 `AI.Service` 的事件除下表所列外相等，存下的消息与今天的引擎相同。429 / 503 的原因、文字、可否重试和等待时间与 `AI.Service` 相同 | 改动一段文本增量，比较就失败 |
| 持久化 `persistence` | Claude 思考块的签名和 Gemini 工具调用的 `thoughtSignature` 从 Rust 出来，存成引擎的消息 JSON，再读出，原样出现在下一次请求里。Claude 的助手消息和工具结果与录音里真实供应商接受过的相同（不计 `cache_control`） | 从存储的行里去掉供应商元数据，下一次请求里就没有签名 |
| 审批 `approvals` | 审批未决时工具没有执行，也没有第二个请求。允许：执行 1 次，共 2 个请求。拒绝、带意见拒绝、1 秒无人应答：执行 0 次，工具记为错误，模型读到的是错误 | 见下文反转 |

**反转。** 同一个回合开着桥跑 3 次、关掉桥跑 3 次。关掉后请求改走 TypeScript，请求正文、存储的消息和触发的钩子都一样，但“请求由 Rust 发出”这条断言 3 次都失败，文字相同：`requests without a call of the Rust SDK: 2 of 2`。这个开关只在探针里，生产没有。

拒绝之后怎么走按引擎现有行为：单纯拒绝和无人应答会结束本回合，错误随用户的下一句话交给模型；只有带意见的拒绝会立刻发出第二个请求。

### Rust 与 `AI.Service` 的事件差异

逐段录音列出，多一条或少一条脚本都失败。没有一条影响存下的消息。

| 差异 | 出现在 |
| --- | --- |
| `finish.message`：只有 Rust 在结尾重复整条消息 | 全部 |
| `tool-input-delta.input`：只有 TypeScript 给出目前已解析的参数 | OpenAI 兼容协议 |
| 顺序：Rust 在工具调用之前结束文本块，TypeScript 在之后 | OpenAI 兼容协议，文本后接工具调用 |
| `finish.usage.cost`：只有 TypeScript 按自带目录估价。引擎只采用供应商报出的价格 | Anthropic 的已知型号 |
| `finish.usage.native` 的 3 个字段：只有 Rust 保留 | Gemini |

今天的引擎停在 2.2.5，事件形状与 2.6.7 不同，要经过 [engine-shapes.ts](../../../scripts/native-sdk-probe/engine-shapes.ts) 的转换才能读。引擎先升到固定版本的话，就不需要这层转换。

`AI.Service` 从固定提交的源码运行，依赖用的是本仓库已安装的，没有下载。唯一版本不同的是 `google-auth-library`（10.5.0，上游固定 10.9.1），只有 Vertex 会用到。

## 生产现状与反转


`engineNative.registered` 为 `false`，仓库里没有 `packages/codepuppy-engine-native/`，`packages/` 与 `codepuppy-desktop/` 的产品代码也没有提到它。同一次运行里执行了桌面的 [foundation_proof_c5](../2026-12-22-c5-foundation-proof/README.md)，4 个用例通过：从“发送”按下到本机模型端点，3 条提示对应 3 个请求，没有重复，也没有桌面自己发出的请求。另有 1 个请求是引擎给新会话起标题，不属于回合。调用点是 `packages/core/src/session/runner/step.ts:110`，即 TypeScript 的 `@opencode/ai`。

两点限制：

- 这证明的是现状。产品里没有原生层，所以“关掉它就回到 TypeScript”在产品里无从测试，只在探针里做过（见上文反转），要由切换时用户入口的门禁证明。
- 单次发送的依据只有 `foundation_proof_c5`。T06.5 没有跑过模型回合，不能作为依据。

## ADR-037#switch 六轴清点

行号由脚本从 git 查出，原文不在或不唯一时停止。完整出处见回执的 `capabilityInventory`，其中 `isolated` 是隔离证明，`open` 是生产缺口。**六轴的隔离证明都已通过，六轴在生产里都还有缺口，因此不允许切换。**

| 轴 | 隔离证明 | 生产缺口 |
| --- | --- | --- |
| 凭证面 | 通过 | 受管引擎里没有桥。`from_env()` 会读环境，所以将来的桥每次都要给显式密钥或 `AuthSource::None`。没有真实网关或供应商接受过这样送出的凭据 |
| 工具运行时 | 通过 | 工具是探针的。受管引擎的 `executeTool` 连同注册表、输出上限和 MCP 没有在 SDK 之上跑过。`agent_loop` 不得使用 |
| 插件钩子 | 通过 | 受管引擎入口 `start()` 不接受层替换，钩子没有与 SDK 相接的位置。响应正文留在 Rust，要读或替换正文的 `http.response` 钩子用不了，引擎自带的 Snowflake Cortex 和 OpenCode 供应商插件正是这样做的。用 Node-API 还是独立进程没有定，开销没有测 |
| 事件 / 投影面 | 通过 | 今天的引擎要先升级或加转换。推给客户端的实时更新、内容过滤和其他协议没有比对 |
| 持久化面 | 通过 | 引擎的数据库、重启、分叉和压缩没有参与，也没有用 Rust 接着跑过 TypeScript 开始的会话 |
| 审批 / 权限面 | 通过 | `Permission.assert`、已保存的规则和桌面的审批卡没有在 SDK 之上跑过。生产没有开关，也就没有撤回时转红的门禁 |

切换须由负责人另行授权。在此之前还须具备：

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

G9 不核对 `switchAxes` 的内容，只保证写回执之后脚本没有改过；这一节的结论由脚本在写回执之前断言。G9 是静态检查，看不出运行时拼出来的路径。它已接入 `check.ts`，随每次原生架构检查运行。`native-architecture.fast.test.ts` 运行它的全部反例。

## 没有证明的

- 真实供应商或真实 Gateway、TLS、代理、重定向，以及 SDK 自带的 `ReqwestTransport`。
- Windows 与安装包。
- Node-API 模块及其开销。
- 6 段录音以外的请求和事件是否等价。
- OpenAI Responses、WebSocket、Bedrock、Vertex。
