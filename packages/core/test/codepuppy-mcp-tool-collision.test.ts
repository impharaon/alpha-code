import { tempLocationLayer } from "./fixture/location"
import { Location } from "@opencode/core/location"
// ADR-041 decision 2 on OpenCode 2 (#1662 L4 Unit C; #1666 ruling 6756103246 item 4): an MCP tool whose effective name
// a builtin already holds is refused, never last-wins. The re-taken file is packages/core/src/tool/mcp.ts; the registry
// and the McpTool layer are production (`Tool.node` + `McpTool.node`), only the MCP runtime is a stand-in catalog.
//
// The reachable 2.x pairs (the ruling's `apply_patch` is v1's name; 2.x calls it `patch`): builtins registered under
// the `opencode` namespace (tool/plugin/{artifact,mcp-resource,opencode,schedule}.ts) against an MCP server named
// `opencode`, and `experimental_image_generate` against server `experimental`'s tool `image_generate`.
//
// Red if mcp.ts stops refusing: with the builtin registered first, the MCP tool's later `editor.add` overwrites it
// (tool.ts commit is last-wins) and the name holds the MCP tool.
import { describe, expect } from "bun:test"
import os from "node:os"
import fs from "node:fs"
import { Context, Option, Deferred, Effect, Layer, Schema, Stream } from "effect"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Bus } from "@opencode/core/bus"
import { Image } from "@opencode/core/image"
import { Mcp } from "@opencode/core/mcp/index"
import { Permission } from "@opencode/core/permission"
import { Tool } from "@opencode/core/tool"
import { McpTool } from "@opencode/core/tool/mcp"
import { Global } from "@opencode/util/global"
import { emptyMcp } from "./fixture/mcp"
import { tempGlobalLayer } from "./fixture/global"
import { imagePassthrough } from "./lib/image"
import { testEffect } from "./lib/effect"
import { hostedEngine } from "./fixture/codepuppy-bootstrap"
import { permissionLayer } from "./lib/permission"
import { toolIdentity } from "./lib/tool"
import { Session } from "@opencode/core/session"
import { MCP_PROGRESS_KEY, VIDEO_PROGRESS_KEY } from "@opencode/schema/codepuppy-video-progress"

hostedEngine()

const mcpTool = (server: string, name: string) =>
  ({ server: Mcp.ServerName.make(server), name, description: name, codemode: true, inputSchema: { type: "object", properties: {} } }) satisfies Mcp.Tool
// I-02: a listed tool's display title and annotations, which the layer must keep on its registration.
const DELETE = { ...mcpTool("files", "delete"), title: "Delete file", annotations: { destructiveHint: true } } satisfies Mcp.Tool
const CATALOG = [mcpTool("video", "progress"), mcpTool("opencode", "session_rename"), mcpTool("opencode", "session_renamed"), mcpTool("experimental", "image_generate"), DELETE]

let gate = Deferred.makeUnsafe<void>()
/** What the registry handed the MCP service for each call. */
const sent: Array<Parameters<Mcp.Interface["callTool"]>[0]> = []
// The catalog is held until the test opens the gate, so the test decides whether the builtins register first.
const mcp = Layer.succeed(
  Mcp.Service,
  Mcp.Service.of({
    ...emptyMcp,
    tools: () => Deferred.await(gate).pipe(Effect.as(CATALOG)),
    callTool: (input, progress, preparation) => Effect.promise(async () => {
      sent.push(input)
      await progress?.({ [VIDEO_PROGRESS_KEY]: { phase: "transcribing", completed: 1000, total: 2000, unit: "ms" } })
      await progress?.({ [MCP_PROGRESS_KEY]: { progress: 1, total: 4 } }) // I-02: standard progress from any server
      await preparation?.report({ id: "speech-model/any/owned-fixture", phase: "download", sequence: 1, receivedBytes: 10, totalBytes: 20 })
      return { isError: false, content: [{ type: "text" as const, text: "answer" }], blocks: [] }
    }),
  }),
)
const it = testEffect(
  AppNodeBuilder.build(LayerNode.group([Tool.node, McpTool.node, Global.node]), [
    Location.node.replace(tempLocationLayer),
    Mcp.node.replace(mcp),
    Permission.node.replace(permissionLayer({ assert: () => Effect.void })),
    Bus.node.replace(Layer.mock(Bus.Service, { subscribe: () => Stream.never })),
    Image.node.replace(imagePassthrough),
    // Every Global root (data, log, repos, cache, ...) in a temp folder, not only data (review R1 #10).
    Global.node.replace(tempGlobalLayer),
  ]),
)

/** The two builtins as their plugins register them (opencode.ts: `opencode` namespace; image-generate.ts: none). */
const builtins = (registry: Tool.Interface) =>
  registry.transform((editor) => {
    for (const [name, namespace] of [["session_rename", "opencode"], ["experimental_image_generate", undefined]] as const)
      editor.add({
        name,
        options: { codemode: namespace !== undefined, ...(namespace ? { namespace } : {}) },
        description: "builtin",
        input: Schema.Struct({}),
        output: Schema.String,
        execute: () => Effect.succeed({ output: "builtin" }),
      })
  })

// What the registry holds under each effective name (Code Mode tools are not direct definitions; Code Mode runs the
// entry registered under the name). The builtins' description is "builtin", the MCP tools' is their own name.
const held = (registry: Tool.Interface) =>
  registry.list().pipe(Effect.map((tools) => Object.fromEntries(tools.map((tool) => [tool.id, tool.description]))))

const expectBuiltinsHold = (registry: Tool.Interface) =>
  Effect.gen(function* () {
    const names = yield* held(registry)
    expect(names["opencode_session_rename"]).toBe("builtin")
    expect(names["experimental_image_generate"]).toBe("builtin")
    expect(names["opencode_session_renamed"]).toBe("session_renamed")
  })

describe("ADR-041: an MCP tool never takes a builtin's effective name", () => {
  it.live("builtins registered first: the MCP tools with their names are refused; the near miss stays", () =>
    Effect.gen(function* () {
      const registry = yield* Tool.Service
      yield* builtins(registry)
      yield* Deferred.succeed(gate, undefined)
      yield* (yield* McpTool.Service).flush
      yield* expectBuiltinsHold(registry)
      gate = Deferred.makeUnsafe<void>()
    }),
  )

  it.live("builtins registered after the MCP tools: the builtins still hold the names", () =>
    Effect.gen(function* () {
      const registry = yield* Tool.Service
      yield* Deferred.succeed(gate, undefined)
      yield* (yield* McpTool.Service).flush
      yield* builtins(registry)
      yield* expectBuiltinsHold(registry)
      gate = Deferred.makeUnsafe<void>()
    }),
  )
})

// I-02: red if mcp.ts drops the listed title or annotations again (the extension's risk classification reads them).
describe("I-02: the registration keeps the server's title and annotations", () => {
  it.live("an MCP tool's registry entry carries its title and annotations; a tool without them gets neither key", () =>
    Effect.gen(function* () {
      const registry = yield* Tool.Service
      yield* Deferred.succeed(gate, undefined)
      yield* (yield* McpTool.Service).flush
      const tools = yield* registry.list()
      expect(tools.find((tool) => tool.id === "files_delete")).toMatchObject({ title: "Delete file", annotations: { destructiveHint: true } })
      const plain = tools.find((tool) => tool.id === "video_progress")!
      expect("title" in plain || "annotations" in plain).toBe(false)
      gate = Deferred.makeUnsafe<void>()
    }),
  )
})

// #1885: red if mcp.ts stops naming the TaskOwner, so a background task's result could not return to the call that began it.
describe("#1885: a call names the message and tool call that own it", () => {
  it.live("directly and through Code Mode", () =>
    Effect.gen(function* () {
      const registry = yield* Tool.Service
      yield* Deferred.succeed(gate, undefined)
      yield* (yield* McpTool.Service).flush
      const tools = yield* registry.snapshot()
      sent.length = 0
      const call = (id: string, name: string, input: unknown) =>
        tools.execute({ sessionID: Session.ID.make("ses_owner"), ...toolIdentity, call: { type: "tool-call", id, name, input } })
      yield* call("call_direct", "files_delete", {})
      yield* call("call_codemode", "execute", { code: "return await tools.files.delete({})" })
      expect(sent).toEqual(
        ["call_direct", "call_codemode"].map((toolCallID) => ({
          server: "files", name: "delete", args: {}, sessionID: Session.ID.make("ses_owner"),
          owner: { messageID: toolIdentity.messageID, toolCallID },
        })) as never,
      )
      gate = Deferred.makeUnsafe<void>()
    }),
  )
})

// Review R1 #10: no root of the engine's Global (data, log, repos, cache, config, state) is the real user directory.
describe("test isolation", () => {
  it.live("every Global root is under the temp folder", () =>
    Effect.gen(function* () {
      const global = yield* Global.Service
      const temp = [os.tmpdir(), fs.realpathSync(os.tmpdir())]
      for (const dir of [global.data, global.log, global.repos, global.cache, global.config, global.state])
        expect(temp.some((root) => dir.startsWith(root))).toBe(true)
    }),
  )
})


class ProgressContext extends Context.Service<ProgressContext, { location: string }>()("test/video-progress-context") {}
it.live("video and pinned progress bind the whole current invocation context instead of the registry's initialization context", () =>
  Effect.gen(function* () {
    const registry = yield* Tool.Service
    yield* Deferred.succeed(gate, undefined)
    const mcpTools = yield* McpTool.Service
    yield* mcpTools.flush
    const tool = (yield* registry.list()).find((tool) => tool.id === "video_progress")!
    const received: unknown[] = []
    for (const location of ["first", "second"]) yield* tool.execute({}, {
      id: "call" as never, tool: "video_progress" as never, sessionID: "session" as never, messageID: "message" as never, agent: "build" as never,
      progress: (update) => Effect.gen(function* () { received.push({ location: Option.getOrThrow(yield* Effect.serviceOption(ProgressContext)).location, update }) }),
    }).pipe(Effect.provideService(ProgressContext, { location }))
    expect(received).toEqual(["first", "second"].flatMap((location) => [
      { location, update: { "codepuppy.video.progress": { phase: "transcribing", completed: 1000, total: 2000, unit: "ms" } } },
      { location, update: { "codepuppy.mcp.progress": { progress: 1, total: 4 } } },
      { location, update: { preparation: { id: "speech-model/any/owned-fixture", phase: "download", sequence: 1, receivedBytes: 10, totalBytes: 20 } } },
    ]))
    gate = Deferred.makeUnsafe<void>()
  }),
)
