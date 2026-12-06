// north-star:codepuppy-owned
import { McpResources } from "@opencode/core/mcp/resources"
import type { McpSubscription } from "@modelcontextprotocol/client"
import { describe, expect, test } from "bun:test"
import { pathToFileURL } from "node:url"
import {
  CLIENT_CAPABILITIES_META_KEY,
  InMemoryTransport,
  type JSONRPCMessage,
} from "@modelcontextprotocol/client"
import {
  createMcpHandler,
  inputRequired,
  inputResponse,
  Server,
  WebStandardStreamableHTTPServerTransport,
} from "@modelcontextprotocol/server"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Document, Info } from "@opencode/schema/config"
import { ID, type Payload } from "@opencode/schema/event"
import { McpEvent } from "@opencode/schema/mcp-event"
import {
  type DeclaredFirstParty,
  type ManagedFirstPartyBinding,
} from "@opencode/util/codepuppy-connector-launch"
import { CrossSpawnSpawner } from "@opencode/util/cross-spawn-spawner"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { isRecord } from "@opencode/util/record"
import { Effect, Layer, Schedule, Stream } from "effect"
import { ChildProcessSpawner } from "effect/process/ChildProcessSpawner"
import { Bus } from "@opencode/core/bus"
import { Config } from "@opencode/core/config"
import { ConfigMcpPlugin } from "@opencode/core/config/plugin/mcp"
import { Credential } from "@opencode/core/credential"
import { Environment } from "@opencode/core/environment/index"
import { Form } from "@opencode/core/form"
import { Integration } from "@opencode/core/integration"
import { Location } from "@opencode/core/location"
import { Project } from "@opencode/core/project"
import { AbsolutePath } from "@opencode/core/schema"
import { State } from "@opencode/core/state"
import { registerIntegrationPolicy } from "./fixture/policy"
import { McpClient } from "@opencode/core/mcp/client"
import { Mcp } from "@opencode/core/mcp/index"
import { McpPool } from "@opencode/core/mcp/pool"

const hostEnvironmentLayer = Layer.effect(
  Environment.Service,
  Effect.gen(function* () {
    const driver = Environment.makeLocalDriver(yield* ChildProcessSpawner)
    return Environment.Service.of({ files: Environment.makeFiles(driver), spawner: driver.spawner })
  }),
).pipe(Layer.provide(LayerNode.compile(CrossSpawnSpawner.node)))

const poolLayer = McpPool.layer.pipe(Layer.provide(LayerNode.compile(CrossSpawnSpawner.node)))

type CompleteRecord = {
  readonly ref: { readonly type: "ref/prompt"; readonly name: string } | { readonly type: "ref/resource"; readonly uri: string }
  readonly argument: { readonly name: string; readonly value: string }
  readonly context?: { readonly arguments?: Record<string, string> }
}

interface LoopbackServerOptions {
  readonly modern?: boolean
  readonly completions?: boolean
  readonly subscribe?: boolean
  readonly listChanged?: boolean
  readonly maxSubscriptions?: number
  readonly rejectUris?: ReadonlyArray<string>
  readonly rootsTool?: boolean
  readonly samplingTool?: boolean
  readonly completeDelayMs?: number
  readonly readDelayMs?: number
}

function loopbackServer(options: LoopbackServerOptions = {}) {
  return Effect.acquireRelease(
    Effect.promise(async () => {
      const state = {
        contents: new Map<string, string>([
          ["docs://a", "a-v1"],
          ["docs://b", "b-v1"],
        ]),
        failingReads: new Set<string>(),
        readCalls: [] as string[],
        completeCalls: [] as CompleteRecord[],
        methods: [] as string[],
        listenFilters: [] as Array<Record<string, unknown>>,
        subscribeCalls: [] as string[],
        unsubscribeCalls: [] as string[],
        modernCapabilities: [] as Array<Record<string, unknown>>,
        legacyInitCapabilities: [] as Array<Record<string, unknown>>,
        readGate: undefined as { readonly uri: string; readonly wait: Promise<void>; readonly release: () => void } | undefined,
        readStarted: undefined as { readonly wait: Promise<void>; readonly notify: () => void } | undefined,
      }

      const buildProtocol = () => {
        const protocol = new Server(
          { name: "loopback-mcp", title: "Loopback MCP", version: "1.0.0" },
          {
            capabilities: {
              tools: options.listChanged ? { listChanged: true } : {},
              prompts: {},
              resources: {
                ...(options.subscribe ? { subscribe: true } : {}),
                ...(options.listChanged ? { listChanged: true } : {}),
              },
              ...(options.completions ? { completions: {} } : {}),
            },
          },
        )

        protocol.setRequestHandler("tools/list", () =>
          Promise.resolve({
            tools: [
              { name: "ping", inputSchema: { type: "object" as const, properties: {} } },
              ...(options.rootsTool ? [{ name: "ask-roots", inputSchema: { type: "object" as const, properties: {} } }] : []),
              ...(options.samplingTool
                ? [{ name: "ask-sampling", inputSchema: { type: "object" as const, properties: {} } }]
                : []),
            ],
          }),
        )

        protocol.setRequestHandler("tools/call", async (request, ctx) => {
          if (request.params.name === "ask-roots") {
            if (options.modern) {
              if (!ctx.mcpReq.inputResponses) {
                return inputRequired({ inputRequests: { roots: inputRequired.listRoots() } })
              }
              return { content: [], structuredContent: inputResponse(ctx.mcpReq.inputResponses, "roots") }
            }
            const roots = await protocol.listRoots()
            return { content: [], structuredContent: roots }
          }
          if (request.params.name === "ask-sampling") {
            if (options.modern) {
              if (!ctx.mcpReq.inputResponses) {
                return inputRequired({
                  inputRequests: {
                    sample: inputRequired.createMessage({
                      messages: [{ role: "user", content: { type: "text", text: "hi" } }],
                      maxTokens: 16,
                    }),
                  },
                })
              }
              return { content: [], structuredContent: inputResponse(ctx.mcpReq.inputResponses, "sample") }
            }
            const sampled = await protocol.createMessage({
              messages: [{ role: "user", content: { type: "text", text: "hi" } }],
              maxTokens: 16,
            })
            return { content: [], structuredContent: sampled }
          }
          return { content: [{ type: "text", text: "pong" }] }
        })

        protocol.setRequestHandler("prompts/list", () =>
          Promise.resolve({
            prompts: [
              {
                name: "review",
                arguments: [
                  { name: "language", required: true },
                  { name: "style", required: false },
                ],
              },
            ],
          }),
        )

        protocol.setRequestHandler("resources/list", () =>
          Promise.resolve({
            resources: [
              { name: "a", uri: "docs://a", mimeType: "text/plain" },
              { name: "b", uri: "docs://b", mimeType: "text/plain" },
            ],
          }),
        )

        protocol.setRequestHandler("resources/templates/list", () =>
          Promise.resolve({
            resourceTemplates: [{ name: "doc", uriTemplate: "docs://{section}/{slug}" }],
          }),
        )

        protocol.setRequestHandler("resources/read", async (request) => {
          const uri = request.params.uri
          state.readCalls.push(uri)
          // A gated read answers with the content it found when it started: only a later read can return a later value.
          const gate = state.readGate?.uri === uri ? state.readGate : undefined
          const startedWith = state.contents.get(uri)
          if (gate) {
            state.readStarted?.notify()
            await gate.wait
          }
          if (options.readDelayMs) await Bun.sleep(options.readDelayMs)
          if (state.failingReads.has(uri)) throw new Error(`read failed for ${uri}`)
          const text = (gate ? startedWith : state.contents.get(uri)) ?? ""
          return {
            contents: [{ uri, text, mimeType: "text/plain" }],
            // Include a long cache TTL to prove reopen/update refreshes bypass stale SDK caches.
            _meta: {},
          }
        })

        if (options.completions) {
          protocol.setRequestHandler("completion/complete", async (request) => {
            state.completeCalls.push({
              ref: request.params.ref,
              argument: request.params.argument,
              context: request.params.context,
            })
            if (options.completeDelayMs) await Bun.sleep(options.completeDelayMs)
            const prefix = request.params.argument.value
            if (request.params.ref.type === "ref/prompt") {
              const lang = request.params.context?.arguments?.language
              const pool =
                request.params.argument.name === "style" && lang === "ts"
                  ? ["strict", "concise", "idiomatic"]
                  : ["ts", "typescript", "python", "rust"]
              const values = pool.filter((item) => item.startsWith(prefix))
              return { completion: { values, total: pool.length, hasMore: values.length < pool.length } }
            }
            const pool = ["getting-started", "guides", "glossary", "api"]
            const values = pool.filter((item) => item.startsWith(prefix))
            return { completion: { values, total: 120, hasMore: true } }
          })
        }

        if (options.subscribe && !options.modern) {
          protocol.setRequestHandler("resources/subscribe", (request) => {
            state.subscribeCalls.push(request.params.uri)
            return Promise.resolve({})
          })
          protocol.setRequestHandler("resources/unsubscribe", (request) => {
            state.unsubscribeCalls.push(request.params.uri)
            return Promise.resolve({})
          })
        }

        return protocol
      }

      const buildLegacy = async () => {
        const protocol = buildProtocol()
        const transport = new WebStandardStreamableHTTPServerTransport({
          sessionIdGenerator: () => crypto.randomUUID(),
          enableJsonResponse: true,
        })
        await protocol.connect(transport)
        return { protocol, transport }
      }

      let legacy = await buildLegacy()
      const modernHandler = options.modern
        ? createMcpHandler(buildProtocol, {
            legacy: "reject",
            ...(options.maxSubscriptions !== undefined ? { maxSubscriptions: options.maxSubscriptions } : {}),
          })
        : undefined

      const http = Bun.serve({
        port: 0,
        fetch: async (request) => {
          if (request.method === "POST") {
            const raw: unknown = await request.clone().json().catch(() => undefined)
            if (isRecord(raw) && typeof raw.method === "string") {
              state.methods.push(raw.method)
              if (raw.method === "initialize" && isRecord(raw.params) && isRecord(raw.params.capabilities)) {
                state.legacyInitCapabilities.push(raw.params.capabilities)
              }
              if (isRecord(raw.params) && isRecord(raw.params._meta)) {
                const caps = raw.params._meta[CLIENT_CAPABILITIES_META_KEY]
                if (isRecord(caps)) state.modernCapabilities.push(caps)
              }
              if (raw.method === "subscriptions/listen" && isRecord(raw.params) && isRecord(raw.params.notifications)) {
                state.listenFilters.push(raw.params.notifications)
                if (options.rejectUris && Array.isArray(raw.params.notifications.resourceSubscriptions)) {
                  const filtered = raw.params.notifications.resourceSubscriptions.filter(
                    (uri): uri is string => typeof uri === "string" && !options.rejectUris?.includes(uri),
                  )
                  const mutated = {
                    ...raw,
                    params: {
                      ...raw.params,
                      notifications: {
                        ...raw.params.notifications,
                        ...(filtered.length > 0 ? { resourceSubscriptions: filtered } : {}),
                      },
                    },
                  }
                  if (filtered.length === 0) delete (mutated.params.notifications as Record<string, unknown>).resourceSubscriptions
                  const rewritten = new Request(request.url, {
                    method: request.method,
                    headers: request.headers,
                    body: JSON.stringify(mutated),
                    signal: request.signal,
                  })
                  return (await modernHandler?.fetch(rewritten)) ?? legacy.transport.handleRequest(rewritten)
                }
              }
            }
          }
          return (await modernHandler?.fetch(request)) ?? legacy.transport.handleRequest(request)
        },
      })

      return {
        state,
        url: http.url.toString(),
        notifyResourceUpdated: (uri: string) =>
          modernHandler ? Promise.resolve(modernHandler.notify.resourceUpdated(uri)) : legacy.protocol.sendResourceUpdated({ uri }),
        notifyToolsChanged: () =>
          modernHandler ? Promise.resolve(modernHandler.notify.toolsChanged()) : legacy.protocol.sendToolListChanged(),
        restartLegacy: async () => {
          await legacy.protocol.close().catch(() => undefined)
          legacy = await buildLegacy()
        },
        close: async () => {
          await legacy.protocol.close().catch(() => undefined)
          await modernHandler?.close()
          await http.stop(true)
        },
      }
    }),
    (server) => Effect.promise(server.close),
  )
}

function testMcpLayer(
  config: typeof ConfigMCP.Server.Type,
  events: Array<{ readonly type: string; readonly data: unknown }>,
  directory = import.meta.dir,
) {
  const unused = () => Effect.die("unused integration service")
  return Layer.effectDiscard(
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const mcp = yield* Mcp.Service
      yield* State.batch(
        Effect.gen(function* () {
          yield* ConfigMcpPlugin.register(bus.subscribe())
          yield* registerIntegrationPolicy({ mcp, events: bus.subscribe() })
        }),
      )
    }),
  ).pipe(
    Layer.provideMerge(Mcp.layer()),
    Layer.provideMerge(Form.layer),
    Layer.provide(
      Layer.mergeAll(
        poolLayer,
        Config.testLayer([
          new Document({
            type: "document",
            info: new Info({
              policies: [],
              mcp: new ConfigMCP.Info({ servers: { resources: config } }),
            }),
          }),
        ]),
        Layer.succeed(
          Location.Service,
          Location.Service.of({
            directory: AbsolutePath.make(directory),
            project: {
              id: Project.ID.make("test-project"),
              directory: AbsolutePath.make(directory),
              canonical: AbsolutePath.make(directory),
            },
          }),
        ),
        Layer.mock(Bus.Service, {
          subscribe: () => Stream.never,
          publish: (definition, data) =>
            Effect.sync(() => {
              events.push({ type: definition.type, data })
              return { id: ID.create(), type: definition.type, data } as Payload<typeof definition>
            }),
        }),
        Layer.mock(Integration.Service, {
          revision: () => 0,
          transform: () => Effect.succeed({ dispose: Effect.void }),
          connection: {
            active: unused,
            resolve: unused,
            key: unused,
            external: unused,
            activate: unused,
            update: unused,
            remove: unused,
            status: unused,
          },
          oauth: { connect: unused, status: unused, complete: unused, cancel: unused },
          command: { connect: unused, status: unused, cancel: unused },
        }),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) }),
        hostEnvironmentLayer,
      ),
    ),
  )
}

const waitUntil = <A>(check: () => A | undefined | false) =>
  Effect.sync(check).pipe(
    Effect.filterOrFail((value): value is Exclude<A, undefined | false> => Boolean(value)),
    Effect.retry({ times: 200, schedule: Schedule.spaced("10 millis") }),
  )

const settled = (mcp: Mcp.Interface, name = "resources") =>
  mcp.servers().pipe(
    Effect.map((list) => list.find((item) => item.name === name)),
    Effect.filterOrFail((item): item is Mcp.ServerInfo => item !== undefined && item.status.status !== "pending"),
    Effect.retry({ times: 200, schedule: Schedule.spaced("10 millis") }),
    Effect.tap((item) => Effect.sync(() => expect(item.status).toEqual({ status: "connected" }))),
  )

const completeOn = (
  mcp: Mcp.Interface,
  input: Parameters<typeof Mcp.complete>[0],
  signal?: AbortSignal,
) => Mcp.complete(input, signal).pipe(Effect.provideService(Mcp.Service, mcp))

const watchOn = (
  mcp: Mcp.Interface,
  input: Parameters<typeof Mcp.watchResource>[0],
  signal?: AbortSignal,
) => Mcp.watchResource(input, signal).pipe(Effect.provideService(Mcp.Service, mcp))

// Builds the layer in the caller's scope. `Effect.provide(layer)` would close it as soon as the services are read,
// taking the configured servers and their connections down before the test body runs.
const inScope =
  <ROut, E2, RIn>(layer: Layer.Layer<ROut, E2, RIn>) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    Effect.flatMap(Layer.build(layer), (context) => Effect.provide(effect, context))

describe("MCP completion/complete (AC-06 / BR-06)", () => {
  test("completes prompt arguments with context and resource template arguments on modern and legacy connections", async () => {
    for (const era of ["modern", "legacy"] as const) {
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const server = yield* loopbackServer({ modern: era === "modern", completions: true })
            const events: Array<{ readonly type: string; readonly data: unknown }> = []
            const mcp = yield* Mcp.Service.pipe(
              inScope(
                testMcpLayer(
                  new ConfigMCP.Remote({
                    type: "remote",
                    url: server.url,
                    oauth: false,
                    protocol: era === "modern" ? "2026-07-28" : "legacy",
                  }),
                  events,
                ),
              ),
            )
            yield* settled(mcp)

            const promptResult = yield* completeOn(mcp, {
              server: "resources",
              ref: { type: "ref/prompt", name: "review" },
              argument: { name: "style", value: "s" },
              context: { arguments: { language: "ts" } },
            })
            expect(promptResult).toEqual({
              completion: { values: ["strict"], total: 3, hasMore: true },
            })

            const resourceResult = yield* completeOn(mcp, {
              server: "resources",
              ref: { type: "ref/resource", uri: "docs://{section}/{slug}" },
              argument: { name: "section", value: "g" },
            })
            expect(resourceResult).toEqual({
              completion: { values: ["getting-started", "guides", "glossary"], total: 120, hasMore: true },
            })
            expect(server.state.completeCalls).toHaveLength(2)
          }),
        ),
      )
    }
  })

  test("returns undefined without sending wire requests when server lacks completions capability", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const server = yield* loopbackServer({ modern: true, completions: false })
          const events: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcp = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "2026-07-28" }),
                events,
              ),
            ),
          )
          yield* settled(mcp)

          const result = yield* completeOn(mcp, {
            server: "resources",
            ref: { type: "ref/prompt", name: "review" },
            argument: { name: "language", value: "t" },
          })
          expect(result).toBeUndefined()
          expect(server.state.methods).not.toContain("completion/complete")
        }),
      ),
    )
  })

  test("cancels an in-flight completion when the caller AbortSignal aborts", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const server = yield* loopbackServer({ modern: true, completions: true, completeDelayMs: 500 })
          const connection = yield* McpClient.connect({
            server: "resources",
            config: new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "2026-07-28" }),
            directory: import.meta.dir,
          }).pipe(Effect.provide(hostEnvironmentLayer))

          const controller = new AbortController()
          setTimeout(() => controller.abort(new Error("superseded input")), 25)
          const error = yield* connection
            .complete(
              {
                ref: { type: "ref/prompt", name: "review" },
                argument: { name: "language", value: "t" },
              },
              controller.signal,
            )
            .pipe(Effect.flip)
          expect(error.message).toContain("superseded input")
        }),
      ),
    )
  })
})

describe("MCP single-resource subscriptions (AC-06 / BR-06 / R1 Optional 2)", () => {
  test("modern subscriptions use subscriptions/listen, ref-count shared URIs, refresh on update, and reopen-refresh on union change", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const server = yield* loopbackServer({ modern: true, subscribe: true, listChanged: true })
          const events: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcp = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "2026-07-28" }),
                events,
              ),
            ),
          )
          yield* settled(mcp)
          events.length = 0

          // 1. Watch docs://a via subscriptions/listen (never legacy resources/subscribe).
          const watchA1 = yield* watchOn(mcp, { server: "resources", uri: "docs://a" })
          expect(watchA1.active()).toBe(true)
          expect(server.state.methods).not.toContain("resources/subscribe")
          expect(server.state.methods).not.toContain("resources/unsubscribe")

          // 2. Second watcher on docs://a reuses the existing listen stream without reopening.
          const listenCountBefore = server.state.listenFilters.length
          const watchA2 = yield* watchOn(mcp, { server: "resources", uri: "docs://a" })
          expect(watchA2.active()).toBe(true)
          expect(server.state.listenFilters.length).toBe(listenCountBefore)

          // 3. notifications/resources/updated refreshes only docs://a and emits mcp.resource.changed (not catalog list_changed).
          server.state.contents.set("docs://a", "a-v2")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          yield* waitUntil(() => watchA1.snapshot().revision === 1)
          expect(watchA1.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "a-v2" })
          expect(watchA2.snapshot().revision).toBe(1)
          expect(events.some((e) => e.type === Mcp.ResourceChanged.type)).toBe(true)
          expect(events.some((e) => e.type === McpEvent.ResourcesChanged.type)).toBe(false)

          // 4. Auto-opened tools/list_changed stream remains intact alongside single-resource subscriptions.
          yield* Effect.promise(() => server.notifyToolsChanged())
          yield* waitUntil(() => events.some((e) => e.type === McpEvent.ToolsChanged.type))

          // 5. R1 Optional 2: adding docs://b reopens Client.listen([docs://a, docs://b]) and immediately refreshes docs://a.
          server.state.contents.set("docs://a", "a-v3-reopen-add")
          const watchB = yield* watchOn(mcp, { server: "resources", uri: "docs://b" })
          expect(watchB.active()).toBe(true)
          yield* waitUntil(() => watchA1.snapshot().revision === 2)
          expect(watchA1.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "a-v3-reopen-add" })

          // 6. Closing one of two docs://a watchers does NOT reopen or close docs://a.
          const listenBeforeCloseA2 = server.state.listenFilters.length
          yield* Effect.promise(() => watchA2.close())
          expect(watchA2.active()).toBe(false)
          expect(watchA1.active()).toBe(true)
          expect(server.state.listenFilters.length).toBe(listenBeforeCloseA2)

          // 7. R1 Optional 2: closing docs://b reopens Client.listen([docs://a]) and immediately refreshes docs://a.
          server.state.contents.set("docs://a", "a-v4-reopen-remove")
          yield* Effect.promise(() => watchB.close())
          expect(watchB.active()).toBe(false)
          yield* waitUntil(() => watchA1.snapshot().revision === 3)
          expect(watchA1.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "a-v4-reopen-remove" })

          // 8. Reconnect re-subscribes watched URIs and performs one immediate content refresh.
          server.state.contents.set("docs://a", "a-v5-reconnect")
          yield* mcp.connect("resources")
          yield* waitUntil(() => watchA1.snapshot().revision === 4)
          expect(watchA1.active()).toBe(true)
          expect(watchA1.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "a-v5-reconnect" })

          yield* Effect.promise(() => watchA1.close())
          expect(watchA1.active()).toBe(false)
        }),
      ),
    )
  })

  test("coalesces burst updates into one in-flight read plus one trailing read and preserves last-known-good content on error", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const server = yield* loopbackServer({ modern: true, subscribe: true })
          const events: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcp = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "2026-07-28" }),
                events,
              ),
            ),
          )
          yield* settled(mcp)

          // One listen stream carries every watched resource. Watching docs://b first gives the burst below an ordering
          // fence; adding docs://a reopens the stream with both and refreshes docs://b once — let that refresh land.
          const watchB = yield* watchOn(mcp, { server: "resources", uri: "docs://b" })
          const watchA = yield* watchOn(mcp, { server: "resources", uri: "docs://a" })
          yield* waitUntil(() => watchB.snapshot().revision >= 1)
          const readsOf = (uri: string) => server.state.readCalls.filter((item) => item === uri).length
          const fenceReads = readsOf("docs://b")
          expect(readsOf("docs://a")).toBe(0)

          // Gate docs://a's first read so the burst arrives while it is in flight.
          let releaseGate = () => {}
          server.state.readGate = {
            uri: "docs://a",
            wait: new Promise<void>((resolve) => {
              releaseGate = resolve
            }),
            release: () => releaseGate(),
          }
          let notifyStarted = () => {}
          server.state.readStarted = {
            wait: new Promise<void>((resolve) => {
              notifyStarted = resolve
            }),
            notify: () => notifyStarted(),
          }

          server.state.contents.set("docs://a", "v-first")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          yield* Effect.promise(() => server.state.readStarted!.wait)

          server.state.contents.set("docs://a", "v-mid-1")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          server.state.contents.set("docs://a", "v-mid-2")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          server.state.contents.set("docs://a", "v-final")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          // The fence: docs://b's update follows the burst on the same stream, so once its read reaches the server the
          // client has taken all three docs://a updates while the first read is still held open.
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://b"))
          yield* waitUntil(() => readsOf("docs://b") > fenceReads)

          // Release the gate: the held read answers v-first, so v-final can only come from the one trailing read.
          server.state.readGate = undefined
          releaseGate()
          yield* waitUntil(() => {
            const part = watchA.snapshot().content?.contents[0]
            return part?.type === "text" && part.text === "v-final"
          })
          expect(readsOf("docs://a")).toBe(2)

          // Refresh failure preserves previous content and does not fabricate updated events (§5.3).
          const revBeforeFail = watchA.snapshot().revision
          const eventCountBeforeFail = events.filter((e) => e.type === Mcp.ResourceChanged.type).length
          server.state.failingReads.add("docs://a")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          yield* waitUntil(() => watchA.snapshot().error !== undefined)
          expect(watchA.snapshot().revision).toBe(revBeforeFail)
          expect(watchA.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "v-final" })
          expect(events.filter((e) => e.type === Mcp.ResourceChanged.type).length).toBe(eventCountBeforeFail)

          yield* Effect.promise(() => watchA.close())
          yield* Effect.promise(() => watchB.close())
        }),
      ),
    )
  })

  test("rejects unacknowledged subscriptions and servers with maxSubscriptions: 0", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const refused = yield* loopbackServer({ modern: true, subscribe: true, maxSubscriptions: 0 })
          const eventsA: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcpA = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: refused.url, oauth: false, protocol: "2026-07-28" }),
                eventsA,
              ),
            ),
          )
          yield* settled(mcpA)
          const errA = yield* watchOn(mcpA, { server: "resources", uri: "docs://a" }).pipe(Effect.flip)
          expect(errA.message).toContain("Subscription limit reached")

          const unacked = yield* loopbackServer({ modern: true, subscribe: true, rejectUris: ["docs://b"] })
          const eventsB: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcpB = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: unacked.url, oauth: false, protocol: "2026-07-28" }),
                eventsB,
              ),
            ),
          )
          yield* settled(mcpB)
          const errB = yield* watchOn(mcpB, { server: "resources", uri: "docs://b" }).pipe(Effect.flip)
          expect(errB.message).toContain("did not acknowledge")
        }),
      ),
    )
  })

  test("legacy connections use ref-counted resources/subscribe and resources/unsubscribe without subscriptions/listen", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const server = yield* loopbackServer({ modern: false, subscribe: true })
          const events: Array<{ readonly type: string; readonly data: unknown }> = []
          const mcp = yield* Mcp.Service.pipe(
            inScope(
              testMcpLayer(
                new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" }),
                events,
              ),
            ),
          )
          yield* settled(mcp)

          const w1 = yield* watchOn(mcp, { server: "resources", uri: "docs://a" })
          const w2 = yield* watchOn(mcp, { server: "resources", uri: "docs://a" })
          expect(w1.active()).toBe(true)
          expect(server.state.subscribeCalls).toEqual(["docs://a"])
          expect(server.state.methods).not.toContain("subscriptions/listen")

          server.state.contents.set("docs://a", "legacy-v2")
          yield* Effect.promise(() => server.notifyResourceUpdated("docs://a"))
          yield* waitUntil(() => w1.snapshot().revision === 1)
          expect(w1.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "legacy-v2" })

          // Closing first watcher keeps subscription active.
          yield* Effect.promise(() => w1.close())
          expect(server.state.unsubscribeCalls).toEqual([])
          expect(w2.active()).toBe(true)

          // Reconnect re-subscribes and refreshes.
          server.state.contents.set("docs://a", "legacy-v3-reconnect")
          yield* Effect.promise(() => server.restartLegacy())
          yield* mcp.connect("resources")
          yield* waitUntil(() => w2.snapshot().revision === 2)
          expect(w2.snapshot().content?.contents[0]).toMatchObject({ type: "text", text: "legacy-v3-reconnect" })

          // Closing last watcher sends resources/unsubscribe.
          yield* Effect.promise(() => w2.close())
          expect(server.state.unsubscribeCalls).toEqual(["docs://a"])
        }),
      ),
    )
  })
})

describe("§4.10 I-03 deprecated cleanup and pinned-files preservation (AC-07 / BR-07)", () => {
  test("modern connections (pinned and auto) never advertise roots/sampling/logging and reject embedded roots/sampling", async () => {
    for (const protocol of ["2026-07-28", "auto"] as const) {
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const server = yield* loopbackServer({ modern: true, rootsTool: true, samplingTool: true })
            const connection = yield* McpClient.connect({
              server: "resources",
              config: new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol }),
              directory: import.meta.dir,
              roots: true,
            }).pipe(Effect.provide(hostEnvironmentLayer))

            expect(connection.modern).toBe(true)
            expect(server.state.modernCapabilities.length).toBeGreaterThan(0)
            for (const caps of server.state.modernCapabilities) {
              expect(caps).not.toHaveProperty("roots")
              expect(caps).not.toHaveProperty("sampling")
              expect(caps).not.toHaveProperty("logging")
            }

            const rootsErr = yield* connection.callTool({ name: "ask-roots" }).pipe(Effect.flip)
            expect(rootsErr.message).toContain("roots/list")

            const samplingErr = yield* connection.callTool({ name: "ask-sampling" }).pipe(Effect.flip)
            expect(samplingErr.message).toContain("sampling/createMessage")

            expect(server.state.methods).not.toContain("logging/setLevel")
            expect(server.state.methods).not.toContain("notifications/roots/list_changed")
          }),
        ),
      )
    }
  })

  test("legacy non-shared fallback retains single-URI roots/list while rejecting sampling/logging/multi-root", async () => {
    for (const protocol of ["legacy", "auto"] as const) {
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const server = yield* loopbackServer({ modern: false, rootsTool: true, samplingTool: true })
            const connection = yield* McpClient.connect({
              server: "resources",
              config: new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol }),
              directory: import.meta.dir,
              roots: true,
            }).pipe(Effect.provide(hostEnvironmentLayer))

            expect(connection.modern).toBe(false)
            const initCaps = server.state.legacyInitCapabilities.at(-1)
            expect(initCaps).toMatchObject({ roots: {} })
            expect(isRecord(initCaps?.roots) ? initCaps.roots.listChanged : undefined).toBeUndefined()
            expect(initCaps).not.toHaveProperty("sampling")
            expect(initCaps).not.toHaveProperty("logging")

            const rootsResult = yield* connection.callTool({ name: "ask-roots" })
            expect(rootsResult.structured).toEqual({
              roots: [{ uri: pathToFileURL(import.meta.dir).href }],
            })

            // sampling/createMessage is not handled (-32601 / capability rejected).
            const samplingErr = yield* connection.callTool({ name: "ask-sampling" }).pipe(Effect.flip)
            expect(samplingErr.message.length).toBeGreaterThan(0)
          }),
        ),
      )
    }
  })

  test("manual deprecated requests receive -32601 and notifications/roots/list_changed is ignored", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair()
          const server = new Server({ name: "in-memory", version: "1.0.0" }, { capabilities: { tools: {} } })
          server.setRequestHandler("tools/list", () => Promise.resolve({ tools: [] }))
          yield* Effect.promise(() => server.connect(serverTransport))
          yield* Effect.addFinalizer(() => Effect.promise(() => server.close()).pipe(Effect.ignore))

          yield* McpClient.connect({
            server: "attached",
            config: { type: "attached", transport: clientTransport },
            directory: import.meta.dir,
            roots: false,
          }).pipe(Effect.provide(hostEnvironmentLayer))

          const replies = new Map<number, JSONRPCMessage>()
          const prevOnMessage = serverTransport.onmessage
          serverTransport.onmessage = (message) => {
            if ("id" in message && typeof message.id === "number") replies.set(message.id, message)
            prevOnMessage?.(message)
          }

          // Send deprecated requests directly to the client and verify -32601.
          for (const [id, method] of [
            [901, "roots/list"],
            [902, "sampling/createMessage"],
            [903, "logging/setLevel"],
          ] as const) {
            yield* Effect.promise(() => serverTransport.send({ jsonrpc: "2.0", id, method, params: {} }))
            const reply = yield* waitUntil(() => replies.get(id))
            expect(reply).toMatchObject({ jsonrpc: "2.0", id, error: { code: -32601 } })
          }

          // notifications/roots/list_changed produces no reply and does not break the connection.
          yield* Effect.promise(() =>
            serverTransport.send({ jsonrpc: "2.0", method: "notifications/roots/list_changed" }),
          )
          yield* Effect.promise(() => Bun.sleep(20))
          expect(replies.size).toBe(3)
        }),
      ),
    )
  })

  test("preserves experimental['codepuppy/pinned-files'] capability on legacy and modern connections", async () => {
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const declaration: DeclaredFirstParty = {
            declarationSha256: "a".repeat(64),
            recipeSha256: "b".repeat(64),
            tools: [{ name: "ping", inputSchema: { type: "object", properties: {} } }],
            recipe: [{ id: "speech-model/any/test", archive: "file", entry: "model.bin", required: [] }],
          }
          const binding: ManagedFirstPartyBinding = {
            identity: { directory: import.meta.dir, server: "pinned-server", attempt: "att-1" },
            sidecarGeneration: "gen-1",
            entry: { type: "local", command: ["node"] },
            declarationSha256: declaration.declarationSha256,
            recipeSha256: declaration.recipeSha256,
          }

          // Legacy attached connection retains experimental["codepuppy/pinned-files"].
          const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair()
          const legacyServer = new Server({ name: "pinned-server", version: "1.0.0" }, { capabilities: { tools: {} } })
          legacyServer.setRequestHandler("tools/list", () =>
            Promise.resolve({
              tools: [{ name: "ping", inputSchema: { type: "object" as const, properties: {} } }],
            }),
          )
          yield* Effect.promise(() => legacyServer.connect(serverTransport))
          yield* Effect.addFinalizer(() => Effect.promise(() => legacyServer.close()).pipe(Effect.ignore))

          yield* McpClient.connect({
            server: "pinned-server",
            config: { type: "attached", transport: clientTransport },
            directory: import.meta.dir,
            roots: false,
            managedFirstParty: { declaration, binding },
          }).pipe(Effect.provide(hostEnvironmentLayer))
          expect(legacyServer.getClientCapabilities()?.experimental).toEqual({ "codepuppy/pinned-files": {} })

          // Modern connection preserves experimental["codepuppy/pinned-files"] while omitting roots/sampling/logging.
          const modernServer = yield* loopbackServer({ modern: true })
          yield* McpClient.connect({
            server: "pinned-server",
            config: new ConfigMCP.Remote({
              type: "remote",
              url: modernServer.url,
              oauth: false,
              protocol: "2026-07-28",
            }),
            directory: import.meta.dir,
            roots: true,
            managedFirstParty: { declaration, binding },
          }).pipe(Effect.provide(hostEnvironmentLayer))

          expect(modernServer.state.modernCapabilities.length).toBeGreaterThan(0)
          for (const caps of modernServer.state.modernCapabilities) {
            expect(caps.experimental).toEqual({ "codepuppy/pinned-files": {} })
            expect(caps).not.toHaveProperty("roots")
            expect(caps).not.toHaveProperty("sampling")
            expect(caps).not.toHaveProperty("logging")
          }
        }),
      ),
    )
  })
})

describe("resource subscription channel recovery (§4.6)", () => {
  test("a listen stream that ends on its own is opened again with backoff and re-reads the watched resources", async () => {
    const opened: string[][] = []
    const refreshed: string[][] = []
    const ends: Array<() => void> = []
    let refuseOnce = true
    const channel = McpResources.makeSubscriptionChannel({
      modern: true,
      supported: true,
      timeoutMs: 1_000,
      relistenBaseMs: 5,
      listen: async (uris) => {
        opened.push([...uris])
        if (opened.length === 2 && refuseOnce) {
          refuseOnce = false
          throw new Error("stream refused")
        }
        const end = Promise.withResolvers<void>()
        ends.push(end.resolve)
        return {
          honoredFilter: { resourceSubscriptions: [...uris] },
          close: async () => end.resolve(),
          closed: end.promise,
        } as unknown as McpSubscription
      },
      subscribeLegacy: async () => {},
      unsubscribeLegacy: async () => {},
      onReopenRefresh: (uris) => {
        refreshed.push([...uris])
      },
    })
    const handle = await channel.subscribe("docs://a")
    expect(handle.active()).toBe(true)
    ends[0]!()
    for (let index = 0; index < 400 && refreshed.length === 0; index++) await Bun.sleep(5)
    expect(opened).toEqual([["docs://a"], ["docs://a"], ["docs://a"]])
    expect(refreshed).toEqual([["docs://a"]])
    expect(handle.active()).toBe(true)
    await channel.closeAll()
    await Bun.sleep(40)
    expect(opened).toHaveLength(3)
  })
})
