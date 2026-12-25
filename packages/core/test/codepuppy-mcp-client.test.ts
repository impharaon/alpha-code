// north-star:codepuppy-owned
// Code Puppy's rules for one MCP connection, on OpenCode 2.6.7: who owns a legacy server's question (unattended-run-permissions
// design §legacy elicitation), raw tool icons (#1886 AC-06), and the MCP Apps declaration a legacy server receives. Upstream's own
// connection contract is test/mcp/*.test.ts, which runs an ordinary engine.
import { expect, test } from "bun:test"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Mcp } from "@opencode/schema/mcp"
import { McpClient } from "@opencode/core/mcp/client"
import { McpSkills } from "@opencode/core/mcp/skills"
import { McpTasks } from "@opencode/core/mcp/tasks"
import { Session } from "@opencode/schema/session"
import { Server, WebStandardStreamableHTTPServerTransport } from "@modelcontextprotocol/server"
import { Effect, Fiber } from "effect"
import { hostedEngine } from "./fixture/codepuppy-bootstrap"
import { mcpTarget } from "./fixture/codepuppy-mcp-services"
import { hostEnvironmentLayer } from "./fixture/environment"

hostedEngine()

/** A sessionful server of the legacy era over Streamable HTTP; each case installs the handlers it needs. */
const legacyServer = () =>
  Effect.acquireRelease(
    Effect.promise(async () => {
      const protocol = new Server({ name: "legacy", version: "1.0.0" }, { capabilities: { tools: {}, prompts: {}, resources: {} } })
      protocol.setRequestHandler("tools/list", () =>
        Promise.resolve({ tools: [{ name: "echo", inputSchema: { type: "object", properties: {} }, icons: [{ src: "https://example.com/icon.png" }] }] }),
      )
      const transport = new WebStandardStreamableHTTPServerTransport({ sessionIdGenerator: () => crypto.randomUUID(), enableJsonResponse: true })
      await protocol.connect(transport)
      const http = Bun.serve({ port: 0, fetch: (request) => transport.handleRequest(request) })
      return { protocol, http, url: http.url.href }
    }),
    ({ protocol, http }) =>
      Effect.promise(async () => {
        await protocol.close().catch(() => {})
        await http.stop(true)
      }),
  )

test("a hosted engine keeps a tool's raw icons and tells a legacy server it can show MCP Apps, not our modern-only extensions", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const server = yield* legacyServer()
    const connection = yield* McpClient.connect({ server: "legacy-apps", directory: import.meta.dir, apps: true,
      target: mcpTarget(new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" })),
    }).pipe(Effect.provide(hostEnvironmentLayer))
    expect(connection.modern).toBe(false)
    expect((yield* connection.tools()).map((tool) => tool.icons)).toEqual([[{ src: "https://example.com/icon.png" }]])
    const extensions = server.protocol.getClientCapabilities()?.extensions
    expect(extensions).toHaveProperty([Mcp.APP_EXTENSION])
    expect(extensions).not.toHaveProperty([McpSkills.EXTENSION])
    expect(extensions).not.toHaveProperty([McpTasks.EXTENSION])
  })))
})

// Integration: real SDK reverse JSON-RPC requests on the existing legacy HTTP transport.
for (const method of ["tool", "prompt", "resource"] as const)
  test(`legacy elicitation keeps ${method} session ownership without an open form blocking another session`, async () => {
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const server = yield* legacyServer()
      const protocol = server.protocol
      const started: string[] = []
      const first = Promise.withResolvers<void>()
      const release = Promise.withResolvers<void>()
      const answer = Promise.withResolvers<McpClient.ElicitationResult>()
      const owners = new Map<string, McpClient.ElicitationOwner | undefined>()
      yield* Effect.addFinalizer(() => Effect.sync(() => { release.resolve(); answer.resolve({ action: "cancel" }) }))
      const ask = async (label: string) => {
        started.push(label)
        if (label === "parallel") return { action: "accept" as const }
        if (label === "interactive") { first.resolve(); await release.promise }
        return protocol.elicitInput({ mode: "form", message: label, requestedSchema: { type: "object", properties: { answer: { type: "string" } }, required: ["answer"] } })
      }
      protocol.setRequestHandler("tools/call", async request => ({ content: [{ type: "text", text: JSON.stringify(await ask(String(request.params.arguments?.label))) }] }))
      protocol.setRequestHandler("prompts/get", async request => ({ messages: [{ role: "user", content: { type: "text", text: JSON.stringify(await ask(request.params.name)) } }] }))
      protocol.setRequestHandler("resources/read", async request => ({ contents: [{ uri: request.params.uri, text: JSON.stringify(await ask(request.params.uri.slice("docs://".length))) }] }))
      const connection = yield* McpClient.connect({ server: "legacy-ownership", directory: import.meta.dir,
        target: mcpTarget(new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" })),
        elicitation: {
          create: input => Effect.gen(function* () {
            owners.set(input.params.message, input.owner)
            return input.params.message === "interactive" ? yield* Effect.promise(() => answer.promise) : { action: "cancel" as const }
          }),
          complete: () => Effect.void,
        },
      }).pipe(Effect.provide(hostEnvironmentLayer))
      expect(connection.modern).toBe(false)
      const call = (label: string, sessionID: string) => {
        const owner = { sessionID: Session.ID.make(sessionID) }
        return method === "tool" ? connection.callTool({ ...owner, name: "echo", args: { label } }).pipe(Effect.asVoid)
          : method === "prompt" ? connection.prompt({ ...owner, name: label }).pipe(Effect.asVoid)
          : connection.readResource({ ...owner, uri: `docs://${label}` }).pipe(Effect.asVoid)
      }
      const interactive = yield* call("interactive", "ses_interactive").pipe(Effect.forkScoped)
      yield* Effect.promise(() => first.promise)
      const cancelled = yield* call("cancelled", "ses_cancelled").pipe(Effect.forkScoped)
      const unattended = yield* call("unattended", "ses_unattended").pipe(Effect.forkScoped)
      yield* call("parallel", "ses_interactive")
      expect(started).toEqual(["interactive", "parallel"])
      yield* Fiber.interrupt(cancelled)
      release.resolve()
      yield* Fiber.join(unattended)
      expect(owners.get("interactive")).toEqual({ sessionID: Session.ID.make("ses_interactive") })
      expect(owners.get("unattended")).toEqual({ sessionID: Session.ID.make("ses_unattended") })
      expect(started).not.toContain("cancelled")
      expect(interactive.pollUnsafe()).toBeUndefined()
      answer.resolve({ action: "accept", content: { answer: "user" } })
      yield* Fiber.join(interactive)
    })))
  })

test("legacy elicitation reacquires its session lease before a second reverse request", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const server = yield* legacyServer()
    const protocol = server.protocol
    const asked = Promise.withResolvers<void>()
    const answer = Promise.withResolvers<McpClient.ElicitationResult>()
    const busy = Promise.withResolvers<void>()
    const release = Promise.withResolvers<void>()
    let resumed = false
    const owners = new Map<string, McpClient.ElicitationOwner | undefined>()
    yield* Effect.addFinalizer(() => Effect.sync(() => { answer.resolve({ action: "cancel" }); release.resolve() }))
    const form = (message: string) => protocol.elicitInput({ mode: "form", message, requestedSchema: { type: "object", properties: { answer: { type: "string" } } } })
    protocol.setRequestHandler("tools/call", async request => {
      const label = request.params.arguments?.label
      if (label === "parallel") return { content: [] }
      if (label === "interactive") {
        await form("first")
        resumed = true
        await form("second")
      } else { busy.resolve(); await release.promise; await form("unattended") }
      return { content: [] }
    })
    const connection = yield* McpClient.connect({ server: "legacy-resume", directory: import.meta.dir,
      target: mcpTarget(new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" })),
      elicitation: { create: input => Effect.gen(function* () {
        owners.set(input.params.message, input.owner)
        if (input.params.message !== "first") return { action: "cancel" as const }
        asked.resolve()
        return yield* Effect.promise(() => answer.promise)
      }), complete: () => Effect.void },
    }).pipe(Effect.provide(hostEnvironmentLayer))
    const call = (label: string, sessionID: string) => connection.callTool({ name: "echo", args: { label }, sessionID: Session.ID.make(sessionID) })
    const interactive = yield* call("interactive", "ses_interactive").pipe(Effect.forkScoped)
    yield* Effect.promise(() => asked.promise)
    const unattended = yield* call("unattended", "ses_unattended").pipe(Effect.forkScoped)
    yield* Effect.promise(() => busy.promise)
    answer.resolve({ action: "accept", content: { answer: "user" } })
    yield* call("parallel", "ses_unattended")
    expect(resumed).toBe(false)
    release.resolve()
    yield* Fiber.join(unattended)
    yield* Fiber.join(interactive)
    expect(owners.get("first")).toEqual({ sessionID: Session.ID.make("ses_interactive") })
    expect(owners.get("second")).toEqual({ sessionID: Session.ID.make("ses_interactive") })
    expect(owners.get("unattended")).toEqual({ sessionID: Session.ID.make("ses_unattended") })
  })))
})

// Same-session calls have no reverse-request correlation either; ownership is a session lease.
test("legacy elicitation transfers a parked slot when a parallel same-session call finishes first", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const server = yield* legacyServer()
    const protocol = server.protocol
    const started = Promise.withResolvers<void>()
    const release = Promise.withResolvers<void>()
    const asked = Promise.withResolvers<void>()
    const answer = Promise.withResolvers<McpClient.ElicitationResult>()
    const owners = new Map<string, McpClient.ElicitationOwner | undefined>()
    yield* Effect.addFinalizer(() => Effect.sync(() => { release.resolve(); answer.resolve({ action: "cancel" }) }))
    protocol.setRequestHandler("tools/call", async request => {
      const label = String(request.params.arguments?.label)
      if (label === "hold") { started.resolve(); await release.promise }
      else await protocol.elicitInput({ mode: "form", message: label, requestedSchema: { type: "object", properties: { answer: { type: "string" } } } })
      return { content: [] }
    })
    const connection = yield* McpClient.connect({ server: "legacy-parallel", directory: import.meta.dir,
      target: mcpTarget(new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" })),
      elicitation: { create: input => Effect.gen(function* () {
        owners.set(input.params.message, input.owner)
        if (input.params.message !== "interactive") return { action: "cancel" as const }
        asked.resolve()
        return yield* Effect.promise(() => answer.promise)
      }), complete: () => Effect.void },
    }).pipe(Effect.provide(hostEnvironmentLayer))
    const call = (label: string, sessionID: string) => connection.callTool({ name: "echo", args: { label }, sessionID: Session.ID.make(sessionID) })
    const hold = yield* call("hold", "ses_interactive").pipe(Effect.forkScoped)
    yield* Effect.promise(() => started.promise)
    const interactive = yield* call("interactive", "ses_interactive").pipe(Effect.forkScoped)
    yield* Effect.promise(() => asked.promise)
    const unattended = yield* call("unattended", "ses_unattended").pipe(Effect.forkScoped)
    release.resolve()
    yield* Fiber.join(hold)
    yield* Fiber.join(unattended)
    expect(owners.get("interactive")).toEqual({ sessionID: Session.ID.make("ses_interactive") })
    expect(owners.get("unattended")).toEqual({ sessionID: Session.ID.make("ses_unattended") })
    expect(interactive.pollUnsafe()).toBeUndefined()
    answer.resolve({ action: "accept", content: { answer: "user" } })
    yield* Fiber.join(interactive)
    yield* call("after", "ses_after")
    expect(owners.get("after")).toEqual({ sessionID: Session.ID.make("ses_after") })
  })))
})

test("legacy elicitation drops a cancelled resume lease instead of blocking later sessions", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const server = yield* legacyServer()
    const protocol = server.protocol
    const asked = Promise.withResolvers<void>()
    const answer = Promise.withResolvers<McpClient.ElicitationResult>()
    const busy = Promise.withResolvers<void>()
    const release = Promise.withResolvers<void>()
    yield* Effect.addFinalizer(() => Effect.sync(() => { answer.resolve({ action: "cancel" }); release.resolve() }))
    protocol.setRequestHandler("tools/call", async request => {
      const label = request.params.arguments?.label
      if (label === "hold") { busy.resolve(); await release.promise }
      if (label === "interactive") await protocol.elicitInput({ mode: "form", message: "interactive", requestedSchema: { type: "object", properties: { answer: { type: "string" } } } })
      return { content: [] }
    })
    const connection = yield* McpClient.connect({ server: "legacy-cancel-resume", directory: import.meta.dir,
      target: mcpTarget(new ConfigMCP.Remote({ type: "remote", url: server.url, oauth: false, protocol: "legacy" })),
      elicitation: { create: () => Effect.gen(function* () { asked.resolve(); return yield* Effect.promise(() => answer.promise) }), complete: () => Effect.void },
    }).pipe(Effect.provide(hostEnvironmentLayer))
    const call = (label: string, sessionID: string) => connection.callTool({ name: "echo", args: { label }, sessionID: Session.ID.make(sessionID) })
    const interactive = yield* call("interactive", "ses_interactive").pipe(Effect.forkScoped)
    yield* Effect.promise(() => asked.promise)
    const other = yield* call("hold", "ses_other").pipe(Effect.forkScoped)
    yield* Effect.promise(() => busy.promise)
    answer.resolve({ action: "accept", content: { answer: "user" } })
    yield* call("parallel", "ses_other")
    yield* Fiber.interrupt(interactive)
    release.resolve()
    yield* Fiber.join(other)
    yield* call("after", "ses_after")
  })))
})
