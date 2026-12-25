// `#1665` 退出条件「ext 的测试在 2.x 插件宿主里跑(不是替身)」的宿主:上游 core 自己的插件测试层(`PluginTestLayer`,
// `packages/core/test/plugin/fixture.ts`)+ 真的 `PluginHost.make` 与 promise 适配器(`PluginPromise.fromPromise`)。
// 钩子链(`PluginHooks`)、工具注册表(`Tool`)、agent / command / skill / provider / model 的 transform 都是上游的真服务;
// 只有上游测试层自己也替掉的那几样(权限的问答、MCP 连接)是桩 —— 与上游插件测试同一个口径。
//
// MCP:上游测试层的 MCP 服务对 transform 不回调(没有 server 可重建),这里换成一个按 2.x `MCPEditor` 接口记账的服务,
// 让 ext 的 mcp.transform 真被宿主调用(项目 MCP / 第一方 Office 连接器 / `{workspace}` 替换走的都是生产代码)。
//
// 文件名带 `.harness.ts`:它 import 上游的测试目录,不进 ext 的 typecheck(tsconfig exclude),也不是一个测试文件。

import type { Plugin as PromisePlugin } from "@opencode/plugin"
import { Effect } from "effect"
import { Agent } from "../../core/src/agent.ts"
import { Mcp } from "../../core/src/mcp/index.ts"
import { Plugin } from "../../core/src/plugin.ts"
import { AgentPlugin } from "../../core/src/plugin/agent.ts"
import { PluginHost } from "../../core/src/plugin/host.ts"
import { PluginPromise } from "../../core/src/plugin/promise.ts"
import { testEffect } from "../../core/test/lib/effect.ts"
import { emptyMcp } from "../../core/test/fixture/mcp.ts"
import { makePluginTestLayer } from "../../core/test/plugin/fixture.ts"
import { Watcher } from "../../core/src/filesystem/watcher"

/**
 * The upstream watcher service with its whole life cycle, its events in memory, as the core tests have it. `@parcel/watcher` 2.5.1 opens
 * and closes its FSEvents stream while the callback thread already or still uses it, and ends the process when files change at that
 * moment (#366: seven of ten runs of plugin-host.test.ts); no case here is about watching.
 */
export const watchesInMemory = Watcher.node.replace(Watcher.testLayer)
export const it = testEffect(makePluginTestLayer(undefined, undefined, [watchesInMemory]))

/** 记账的 MCP 编辑器状态:ext 的 mcp.transform 每次被宿主调用,都在 `servers` 上重放。 */
export function recordingMcp(initial: Record<string, unknown> = {}) {
  const servers = new Map<string, unknown>(Object.entries(initial))
  const callbacks: Array<(editor: unknown) => void> = []
  const editor = {
    list: () => Array.from(servers),
    get: (name: string) => servers.get(name),
    set: (name: string, config: unknown) => void servers.set(name, structuredClone(config)),
    update: (name: string, update: (config: unknown) => void) => {
      const current = servers.get(name)
      if (current) update(current)
    },
    remove: (name: string) => void servers.delete(name),
  }
  const service = Mcp.Service.of({
    ...emptyMcp,
    transform: (callback: (editor: unknown) => void) =>
      Effect.sync(() => {
        callbacks.push(callback)
        callback(editor)
        return { dispose: Effect.void }
      }),
  } as unknown as Parameters<typeof Mcp.Service.of>[0])
  return { servers, service, rerun: () => callbacks.forEach((callback) => callback(editor)) }
}

/**
 * 上游内置 agent(`opencode.agent`:build / plan / general / explore …)。生产里内置插件先于任何配置插件激活;L4 的策略按调用所属
 * agent 读它的规则(`agent.get`),没有这些 agent 的宿主会让每次调用以 `Agent not found` 失败。每个宿主(Agent 服务实例)只装一次。
 */
const seeded = new WeakSet<object>()
const builtinAgents = Effect.gen(function* () {
  const agents = yield* Agent.Service
  if (seeded.has(agents)) return
  seeded.add(agents)
  const plugins = yield* Plugin.Service
  yield* AgentPlugin.Plugin.effect(yield* PluginHost.make(plugins, AgentPlugin.Plugin.id))
})

/** 在真宿主里激活一个 promise 插件(ext 本体或测试用的旁路插件);上游内置 agent 先于它(同生产的激活次序)。 */
export const activate = (plugin: PromisePlugin.Plugin, options: { mcp?: ReturnType<typeof recordingMcp> } = {}) =>
  Effect.gen(function* () {
    yield* builtinAgents
    const plugins = yield* Plugin.Service
    const host = yield* PluginHost.make(plugins, plugin.id)
    yield* PluginPromise.fromPromise(plugin).effect(host)
  }).pipe(options.mcp ? Effect.provideService(Mcp.Service, options.mcp.service) : (effect) => effect)

/**
 * 记账的插件 Context(不是宿主):记下 ext 对每个 domain 的注册,transform / hook 的回调留给用例自己驱动。
 * 用于只关心 ext 自己做了什么的用例(注册次序、身份漂移时零触达);真宿主行为用上面的 `activate`。
 */
export function recordingContext(directory: string) {
  const calls: string[] = []
  const invocations: Array<{ call: string; args: unknown[] }> = []
  const transforms: Record<string, Array<(editor: never) => void>> = {}
  const hooks: Record<string, Array<(event: never) => unknown>> = {}
  const domain = (name: string) =>
    new Proxy(
      {},
      {
        get: (_target, method: string) => {
          if (name === "event" && method === "subscribe")
            return () => ({
              [Symbol.asyncIterator]: () => ({ next: () => new Promise(() => {}), return: async () => ({ done: true, value: undefined }) }),
            })
          return async (...args: unknown[]) => {
            calls.push(`${name}.${method}`)
            invocations.push({ call: `${name}.${method}`, args })
            if (method === "transform") (transforms[name] ??= []).push(args[0] as never)
            if (method === "hook") (hooks[`${name}.${String(args[0])}`] ??= []).push(args[1] as never)
            // 读类调用回真宿主的空形状(工具表是数组,客户端 API 回 `{ data }`):L4 的 registerPolicy 在 setup / seal 里读它们。
            // session.list 是分页接口(protocol groups/session.ts 的 SessionsResponse:`{ data, cursor }`,cursor 必有)。
            if (method === "list") return name === "tool" ? [] : name === "session" ? { data: [], cursor: {} } : { data: [] }
            return { dispose: async () => {} }
          }
        },
      },
    )
  const context = new Proxy(
    { location: { directory, project: { id: "global", directory, canonical: directory } } },
    { get: (target, key: string) => (key in target ? (target as Record<string, unknown>)[key] : domain(key)) },
  )
  return { context: context as never, calls, invocations, transforms, hooks }
}

// Real package invocation journeys use an offline model client; all registry/session/job services remain production.
import { AppNodeBuilder } from "../../core/src/effect/app-node-builder"
import { LayerNode } from "../../util/src/effect/layer-node"
import { LayerNodePlatform } from "../../core/src/effect/app-node-platform"
import { AppProcess } from "../../util/src/process"
import { FSUtil } from "../../util/src/fs-util"
import { Config } from "../../core/src/config"
import { Global } from "../../util/src/global"
import { Location } from "../../core/src/location"
import { ShellSelect } from "../../core/src/shell/select"
import { Flag } from "../../core/src/flag"
import { Job } from "../../core/src/job"
import { SdkPlugins } from "../../core/src/plugin/sdk"
import { SubagentJob } from "../../core/src/session/subagent-job"
import { SessionRunnerModel } from "../../core/src/session/runner/model"
import { ChatCompletions } from "../../ai/src/apis"
import { languageModel } from "../../ai/test/lib/model"
import { TestLLM } from "../../ai/src/testing"
import { Layer } from "effect"
import { tempGlobalLayer } from "../../core/test/fixture/global"
import { tempLocationLayer } from "../../core/test/fixture/location"
import { offlineModels } from "../../core/test/fixture/models"

import { FileAccess } from "../../core/src/file-access"
import { SessionInstructions } from "../../core/src/session/instructions"
import { Environment } from "../../core/src/environment/index"
import { SkillDiscovery } from "../../core/src/skill/discovery"
const packageLlm = TestLLM.layer({ fallback: TestLLM.text("Package child result", "package-child") })
export const packageIt = testEffect(Layer.merge(packageLlm, AppNodeBuilder.build(
  LayerNode.group([PluginHost.requirements, SdkPlugins.node, FileAccess.node, SessionInstructions.node, Environment.node, SkillDiscovery.node, Config.node, Flag.node, Job.node, Plugin.node, SubagentJob.node, ShellSelect.node, AppProcess.node, FSUtil.node]),
  [
    Config.node.replace(Config.testLayer([])),
    Global.node.replace(tempGlobalLayer),
    Location.node.replace(tempLocationLayer),
    watchesInMemory,
    offlineModels,
    LayerNodePlatform.aiClient.replace(packageLlm),
    SessionRunnerModel.node.replace(Layer.succeed(SessionRunnerModel.Service, {
      select: session => Effect.fail(new SessionRunnerModel.ModelNotSelectedError({ sessionID: session.id })),
      resolve: session => Effect.succeed(SessionRunnerModel.resolved(languageModel({ id: session.model?.id ?? "source", provider: "test", api: ChatCompletions.with({ baseURL: "https://api.openai.com/v1", metadataKey: "openai" }) }), {
        capabilities: { tools: true, input: ["text"], output: ["text"] }, cost: [], limit: { context: 200_000, output: 32_000 }, ...(session.model?.variant ? { variant: session.model.variant } : {}),
      })),
    })),
  ],
)))
