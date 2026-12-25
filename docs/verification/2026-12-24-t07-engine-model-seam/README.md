---
id: VERIFY-2026-12-24-t07-engine-model-seam
title: "T07：OpenCode 2.6.7 单步模型请求的挂点"
kind: verification
scope: native
status: active
summary: "在受管引擎（独立 Node 24）上确定 2.6.7 请求模型的唯一位置、钩子与取消和错误如何经过、为何需要 Node-API，并给出 T12 的接法。"
owners: [owner]
last_reviewed: 2026-12-24
---

# T07：OpenCode 2.6.7 单步模型请求的挂点

日期 2026-12-24，Refs impharaon/alpha-work#366。被测源码 `ecd2c2889c`（上游 `adc7011828`），独立 Node 24.24.0。全部请求只到本机回环地址，没有付费请求。

## 结论

**可行。挂点是 `AI.Service` 的文本操作，构建时替换一个 import，不改任何上游文件，需要一个 Node-API 模块。**

`packages/ai/src/ai.ts:8` 从 `./route/client.js` 取 `textOperations`，`:30` 把它放进 `AI.Service`。引擎的全部文本请求都从这个服务出去，包括 `step.ts:146` 的单步请求、标题、压缩和一次性生成。构建时把这一个 import 解析到另一个文件，产物里就只有一份实现。

## 位置比较

| 位置 | 公开程度 | 结论 |
| --- | --- | --- |
| `step.ts:146` 的 `llm.stream(...)` | 引擎内部代码，不在接管清单 | 不选。改它要新增一处上游接管，标题、压缩和生成仍走旧路，两种 SDK 会同时在线 |
| 供应商包加 `Api.make`（`packages/ai/src/api.ts:496`） | 公开 | 不选。交来的请求已被改写：命名空间摊平、系统更新变成用户文本、工具 schema 不清洗。压缩操作缺失，`native` 键不再区分，每个供应商还要另配 |
| 替换 `aiClient` 节点（`app-node-platform.ts:76`） | 节点可替换，但入口没有开放 | 不选。受管引擎用的 `start()`（`process.ts:118`）只收选项、生命周期和 `Transform`，`:192` 调 `createRoutes` 时不传替换表。只有 workerd 入口传 |
| `TextOperations`（`route/client.ts:43`），由 `ai.ts:8` 取用 | 类型即官方服务的公开方法，取用处是包内 import | **选用**。请求、选项、事件和错误都是官方类型，构建脚本已用同样办法替换另外四个模块 |

接管差异：上游文件零改动。替换依赖一个包内 import 的写法，所以构建必须断言它恰好被替换一次，上游改名时构建失败。

## 什么经过这里

| 事项 | 经过方式 |
| --- | --- |
| 请求体与请求头钩子 | `model-request.ts:664` 把 `http.request` 做成 `options.http` 中间件，随调用一起到达挂点。它拿到鉴权之后、即将发出的请求，可改写，也可直接作答 |
| 响应体钩子 | 同一个中间件执行 `http.response`，拿到带响应体的 `Response` 并可换掉。挂点之后的解码读到的是换过的响应体 |
| 凭据 | 挂点收到的 `request.model.auth` 仍是引擎的凭据来源。平台凭据由扩展在 `http.request` 里现读现写 |
| 取消 | Effect 中断。流的作用域关闭后连接断开，等响应头时与读流中途都成立 |
| 错误 | `AIError` 原样向上，重试由引擎的 `SessionRunnerRetry` 决定 |

这五项要求挂点的实现把每次发送交回官方 `RequestExecutor`（`textOperations` 的参数），否则钩子、超时、客户端证书和错误分类都会丢。

## 实测

`probe/seam.ts` 用产品自己的构建脚本造三份引擎：官方版、挂点上放转述层的版本、挂点上一律拒绝的版本。三份都装真实扩展，在 Node 24 上跑同一组回合。结果见 [seam.json](seam.json)。

| 观察 | 官方 | 转述 | 拒绝 |
| --- | --- | --- | --- |
| 模型端收到的请求 | 13 | 13 | **0** |
| 文本一步，工具加续轮 | 1，2 | 1，2 | 0，0 |
| 压缩，生成，标题 | 各 1 | 各 1 | 各 0 |
| 钩子直接作答 | 0 次出网，回复来自钩子 | 相同 | 0 |
| 钩子改请求体，改响应体 | 都生效 | 相同 | 0 |
| 流中取消，等响应头时取消 | 模型端都看到断开 | 相同 | 0 |

拒绝版是反例：挂点一堵，没有任何请求从别处出去。转述层记到 14 次调用，比模型端多的 1 次就是钩子直接作答的那次。

## 为什么需要 Node-API

- 新进程不在允许范围内。
- WebAssembly 不行：`packages/ai-rs/Cargo.toml:44` 给 tokio 开了 `rt-multi-thread` 与 `net`，tokio 1.54.1 在 `src/lib.rs:516` 对 wasm 目标直接 `compile_error!`。依赖方关不掉这两个特性。本机没有 wasm 目标，这一条依据源码，没有实际编译。
- 外部函数接口不行：Node 24.24.0 没有 `node:ffi`。
- Node-API 可行：`probe/abi/` 用锁定的 `opencode-ai` 离线编译，手写绑定，不加新依赖。在独立 Node 24 里把一份真实供应商录音解码成完整事件，见 [abi.json](abi.json)。SDK 的 future 由调用线程逐次轮询，不需要 tokio 运行时、额外线程或回调。关掉默认特性后，依赖里没有任何 HTTP 客户端，Rust 侧想自己发请求也做不到。

## 给 T12 的接法

1. 新包 `packages/codepuppy-engine-native` 含 Rust 模块与挂点上的 JS 薄层。
2. Rust 负责请求体构建与流解码。每次要发送时把请求交回 JS，由官方执行器发出，响应字节再交给 Rust。Rust 侧超时关闭，重试与超时都归引擎。
3. 模块在引擎装载时加载。缺失就起不来，不回退到 TypeScript。
4. 构建脚本归 PACKAGE，只需在 `native267RustAi` 时加上本包的插件。

## 重放

```bash
bun packages/ext/scripts/build.ts
bun docs/verification/2026-12-24-t07-engine-model-seam/probe/seam.ts out.json
bun docs/verification/2026-12-24-t07-engine-model-seam/probe/abi/abi.ts abi.json
```

`NODE24` 可指定另一个 Node 24。没有验证 Windows。
