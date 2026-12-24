import { pluginMcpFetch } from "@opencode/util/codepuppy-plugin-mcp" // codepuppy(#1776): OAuth retains the same instance-private fetch boundary
import { documentPythonEnvironmentFor } from "@opencode/util/codepuppy-document"
import type { ToolCallProgress } from "@opencode/schema/codepuppy-video-progress"
export * as Mcp from "./index.js"

import { Mcp } from "@opencode/schema/mcp"
import { McpEvent } from "@opencode/schema/mcp-event"
import { ephemeral } from "@opencode/schema/event"
import type { Session } from "@opencode/schema/session"
import type { Transport } from "@modelcontextprotocol/client"
import { computeScopeUnion } from "@modelcontextprotocol/client"
import { createHash, randomUUID } from "node:crypto"
import { isDeepStrictEqual } from "node:util"
import {
  Clock,
  Context,
  Effect,
  Exit,
  Fiber,
  FiberSet,
  Latch,
  Layer,
  Option,
  Schema,
  Scope,
  Semaphore,
  Stream,
  Types,
} from "effect"
import { FetchHttpClient } from "effect/http"
import { makeLocationNode } from "@opencode/util/effect/app-node"
import { httpFetch } from "@opencode/util/effect/app-node-platform"
import { Credential } from "../credential.js"
import { Bus } from "../bus.js"
import { Environment } from "../environment/index.js"
import { Form } from "../form.js"
import { Integration } from "../integration.js"
import { KeyedMutex } from "../effect/keyed-mutex.js"
import { Location } from "../location.js"
import { InActivation } from "../plugin/codepuppy-activation.js"
import { waitForAbort } from "@opencode/util/process"
import { State } from "../state.js"
import type { McpClient } from "./client.js"
import { McpConnection } from "./connection.js"
import { McpPool } from "./pool.js"
import { McpResources } from "./resources.js"
import { McpSkills } from "./skills.js" // codepuppy(#1885)
import { McpTasks } from "./tasks.js" // codepuppy(#1885)
import { Global } from "@opencode/util/global" // codepuppy(#1885): engine state dir for background task records
import fsp from "node:fs/promises"
import path from "node:path"
import { Skill } from "../skill.js" // codepuppy(#1885)
import { Permission } from "../permission.js" // codepuppy(#1886): App tools/call reuses the original MCP permission path
import type { McpSkill } from "@opencode/util/codepuppy-skill-consent" // codepuppy(#1885)
import { emitMcpRuntimeEvent, publishMcpRuntime, type McpAppModelContext, type McpUiResourceRead } from "@opencode/util/codepuppy-mcp-runtime" // codepuppy(#1886)
import { isRecord } from "@opencode/util/record" // codepuppy(#1886)
// codepuppy(#1563, #1564, #1565, ADR-041) ── Code Puppy's startup rules, named causes, bundled declarations, refused name collisions.
import { readFileSync } from "node:fs"
import { withFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { bundledFirstPartyManifest, declaredFirstPartyTools, listedFirstPartyTools, listsDeclaration, sameTool, type DeclaredTool } from "./codepuppy-first-party-mcp.js"
import { Tool as ToolSchema } from "@opencode/schema/tool" // codepuppy(#1775): the App call's preparation id
import { connectorLocalLaunch } from "./codepuppy-local-launch.js" // codepuppy(#1760)
import { publishedConnectorLaunchHost } from "@opencode/util/codepuppy-connector-launch"
import type { PinnedFilesCallPreparation } from "@opencode/util/codepuppy-connector-launch"
import { LOCAL_RESTART_LIMIT, reconnectDelay, type StartFailure } from "./codepuppy-startup.js"
import { recordStepUpScope, withStepUpScope } from "./codepuppy-step-up.js" // codepuppy(I-01)
import { listedSkills, listingKey, rememberedListings, startsOnFirstUse, type RememberedListing } from "./codepuppy-first-use.js" // codepuppy(#2000 F9)
import { packageRuntime, registerPackageMcpRuntime } from "@opencode/plugin/codepuppy-package-runtime" // codepuppy(S-07)
import { SessionEvent } from "../session/event.js"
import { effectiveName, normalizedName } from "../tool/runtime.js"
// codepuppy ── end

export const ServerName = Schema.String.pipe(Schema.brand("MCP.ServerName"))
export type ServerName = typeof ServerName.Type
export const PromptsChanged = ephemeral({ type: "mcp.prompts.changed", schema: { server: Schema.String } })
export const ResourceChanged = ephemeral({
  type: "mcp.resource.changed",
  schema: { serverKey: Schema.String, server: Schema.String, uri: Schema.String, revision: Schema.Number },
})

export const Status = Mcp.Status
export type Status = Mcp.Status
export type ServerInfo = Mcp.Server

export interface ServerInstructions {
  readonly server: ServerName
  readonly instructions: string
}

/** Checked MCP tool definition tagged with the server that owns it. */
export type Tool = McpClient.Tool & { readonly server: ServerName; readonly codemode?: boolean }
export type ToolResultContent = McpClient.CallToolContent
export type ToolResult = McpClient.CallToolResult
export type Prompt = McpClient.Prompt & { readonly server: ServerName }
export type PromptResult = McpClient.GetPromptResult
export type CompletionRef = McpClient.CompletionRef
export type CompletionOutput = McpClient.CompleteResult
export type ResourceWatchHandle = McpResources.ResourceWatchHandle
export type ResourceWatchSnapshot = McpResources.ResourceWatchSnapshot

export const Resource = Mcp.Resource
export type Resource = Mcp.Resource
export const ResourceTemplate = Mcp.ResourceTemplate
export type ResourceTemplate = Mcp.ResourceTemplate
export const ResourceCatalog = Mcp.ResourceCatalog
export type ResourceCatalog = Mcp.ResourceCatalog
export const ResourceContent = Mcp.ResourceContent
export type ResourceContent = Mcp.ResourceContent

export class NotFoundError extends Schema.TaggedError<NotFoundError>()("MCP.NotFoundError", {
  server: ServerName,
}) {
  override get message() {
    return `MCP server not found: ${this.server}`
  }
}

export class ToolCallError extends Schema.TaggedError<ToolCallError>()("MCP.ToolCallError", {
  server: ServerName,
  tool: Schema.String,
  message: Schema.String,
}) {}

const unavailable = (server: ServerName, status: Status) => {
  switch (status.status) {
    case "failed":
      return `MCP server "${server}" is not connected: ${status.error}. Reconnect it from /mcps.`
    case "needs_auth":
      return `MCP server "${server}" needs authentication: ${status.error}. Sign in from /mcps.`
    case "disabled":
      return `MCP server "${server}" is disabled.`
    default:
      return `MCP server "${server}" is not connected.`
  }
}

type ServerEntry = {
  readonly config: Mcp.ServerConfig
  status: Status
  readonly startup: Latch.Latch
  // The connection attempt in flight: when it began and a latch that opens once it settles.
  attempt?: { readonly started: number; readonly settled: Latch.Latch }
  readonly connection: McpConnection.Connection
  readonly resourceWatches: McpResources.ResourceWatchHub
  // The connection's tool list tagged for this server, rebuilt only when the connection lists again.
  tagged?: { readonly source: ReadonlyArray<McpClient.Tool>; readonly tools: ReadonlyArray<Tool> }
  // Set when a remote server is registered as an OAuth integration; the credential lives in the global store.
  integrationID?: Integration.ID
  registration?: State.Registration
  // codepuppy(#1563): why the last attempt failed, and consecutive failures for the background reconnect backoff.
  cause?: StartFailure
  failures?: number
  // codepuppy(I-02): times a local process exited on its own since the user last (re)connected it.
  exits?: number
  // codepuppy(#1563 AC3, review R1 #6): bumped on every settled attempt; a reconnect timer runs only for its own.
  generation?: number
  // codepuppy(#1565): the bundled declaration offered while the server starts, until a connection contradicts it.
  readonly declared?: ReadonlyArray<DeclaredTool>
  refuted?: boolean
  declaredTools?: ReadonlyArray<Tool>
  // codepuppy(#1690): the initial start, which holds the server lock through its handshake.
  starting?: Fiber.Fiber<void>
  reconnect?: Fiber.Fiber<void>
  // codepuppy(I-01): the scope a 403 insufficient_scope asked for; the next login requests it (codepuppy-step-up.ts).
  stepUpScope?: string
  // codepuppy(#2000 F9): a local process that waits for its first use (codepuppy-first-use.ts); `demanded` once a use asked for it.
  firstUse?: boolean
  demanded?: boolean
  remembered?: RememberedListing
  // codepuppy(DESIGN-connector-local-reach §4.4): whether the app endpoints this local server was last launched with are still the
  // app's endpoints now (the sidecar host's `bridgeCurrent`); absent without a launch host.
  bridgeCurrent?: () => Promise<boolean>
}

// A client-hosted MCP server attached over a connection the client opened. Internal: never listed,
// never reconciled against config, and removed entirely once its scope or connection closes.
// Connections attached under one name stack; the most recent live one serves the name's tools.
type AttachedEntry = {
  readonly scope: Scope.Closeable
  readonly client: McpClient.Connection
  tools: ReadonlyArray<Tool>
}

// How long a model call may wait for a server that is still connecting, counted from when it began.
const STARTUP_GRACE_MS = 2_000

// Bounds re-listing the tools of an attached connection that takes over the top of its stack.
const FALLBACK_LIST_TIMEOUT = "5 seconds"

// Unattributed discovery and ambiguous shared-stdio requests retain the native Location form.
const GLOBAL_ELICITATION_SESSION_ID = "global"
const URL_ELICITATION_FIELD_KEY = "elicitation"

const changes = { tools: McpEvent.ToolsChanged, resources: McpEvent.ResourcesChanged, prompts: PromptsChanged }

type Data = {
  servers: Map<ServerName, Types.DeepMutable<Mcp.ServerConfig>>
  removed: Set<ServerName>
}

export type Editor = {
  list: () => readonly [ServerName, Types.DeepMutable<Mcp.ServerConfig>][]
  get: (server: ServerName | string) => Types.DeepMutable<Mcp.ServerConfig> | undefined
  set: (server: ServerName | string, config: Mcp.ServerConfig) => void
  update: (server: ServerName | string, update: (config: Types.DeepMutable<Mcp.ServerConfig>) => void) => void
  remove: (server: ServerName | string) => void
}

const cloneConfig = (config: Mcp.ServerConfig) => structuredClone(config) as Types.DeepMutable<Mcp.ServerConfig>

export interface Interface extends State.Transformable<Editor> {
  readonly servers: () => Effect.Effect<ServerInfo[]>
  readonly add: (server: ServerName | string, config: Mcp.ServerConfig) => Effect.Effect<void>
  readonly connect: (server: ServerName | string) => Effect.Effect<void, NotFoundError>
  readonly disconnect: (server: ServerName | string) => Effect.Effect<void, NotFoundError>
  readonly remove: (server: ServerName | string) => Effect.Effect<void, NotFoundError>
  /**
   * Attaches a client-hosted MCP server for the lifetime of the calling scope. Its tools are named after
   * `name` like any server's. Attaching a name again stacks the new connection on top: it serves the
   * name until it closes, then the most recent remaining connection takes over.
   */
  readonly attach: (name: string, transport: Transport) => Effect.Effect<void, McpClient.ConnectError, Scope.Scope>
  readonly tools: () => Effect.Effect<Tool[]>
  /**
   * Waits for servers that are still connecting, each until it settles or until its startup grace
   * window ends. Servers past their window never wait.
   */
  readonly awaitStartup: () => Effect.Effect<void>
  readonly callTool: (input: {
    readonly server: ServerName | string
    readonly name: string
    readonly args?: Record<string, unknown>
    readonly sessionID?: Session.ID
    /** codepuppy(#1885): the tool call a background task is filed under (TaskOwner), fixed when the task is created. */
    readonly owner?: { readonly messageID: string; readonly toolCallID: string }
  }, progress?: (update: ToolCallProgress) => Promise<void>, preparation?: PinnedFilesCallPreparation) => Effect.Effect<ToolResult, NotFoundError | ToolCallError> // codepuppy(#1775, #1760): callbacks stay outside request data
  readonly instructions: () => Effect.Effect<ServerInstructions[]>
  readonly prompts: () => Effect.Effect<Prompt[]>
  readonly prompt: (input: {
    readonly server: ServerName | string
    readonly name: string
    readonly args?: Record<string, string>
  }) => Effect.Effect<PromptResult | undefined, NotFoundError>
  readonly resourceCatalog: () => Effect.Effect<ResourceCatalog>
  readonly resources: (input: { readonly server: ServerName | string }) => Effect.Effect<ResourceCatalog, Error>
  readonly readResource: (input: {
    readonly server: ServerName | string
    readonly uri: string
  }) => Effect.Effect<ResourceContent | undefined, Error>
  // codepuppy(#1885): optional on Interface so upstream test/fixture/mcp.ts stays untouched; always provided by Mcp.layer().
  readonly complete?: (
    input: {
      readonly server: ServerName | string
      readonly ref: CompletionRef
      readonly argument: { readonly name: string; readonly value: string }
      readonly context?: { readonly arguments?: Record<string, string> }
    },
    signal?: AbortSignal,
  ) => Effect.Effect<CompletionOutput | undefined, Error>
  readonly watchResource?: (
    input: {
      readonly server: ServerName | string
      readonly uri: string
    },
    signal?: AbortSignal,
  ) => Effect.Effect<ResourceWatchHandle, Error>
  /** codepuppy(#1885): background MCP tasks of this Location (cards read, answer and cancel them here). */
  readonly tasks?: McpTasks.McpTaskTracker
}

export class Service extends Context.Service<Service, Interface>()("@opencode/MCP") {}

export const complete = (
  input: Parameters<NonNullable<Interface["complete"]>>[0],
  signal?: AbortSignal,
): Effect.Effect<CompletionOutput | undefined, Error, Service> =>
  Effect.flatMap(Service, (mcp) => (mcp.complete ? mcp.complete(input, signal) : Effect.succeed(undefined)))

export const watchResource = (
  input: Parameters<NonNullable<Interface["watchResource"]>>[0],
  signal?: AbortSignal,
): Effect.Effect<ResourceWatchHandle, Error, Service> =>
  Effect.flatMap(Service, (mcp) =>
    mcp.watchResource
      ? mcp.watchResource(input, signal)
      : Effect.fail(new Error("MCP resource subscriptions are unavailable on this service")),
  )

export const Options = Schema.Struct({
  clientInfo: Schema.optional(
    Schema.Struct({
      name: Schema.String,
      version: Schema.String,
    }),
  ),
})
export type Options = typeof Options.Type

export const layer = (options?: Options) =>
  Layer.effect(
    Service,
    Effect.gen(function* () {
      const location = yield* Location.Service
      const environment = yield* Environment.Service
      const bus = yield* Bus.Service
      const forms = yield* Form.Service
      const integration = yield* Integration.Service
      const credentials = yield* Credential.Service
      const fetch = yield* FetchHttpClient.Fetch
      const pool = yield* McpPool.Service
      // codepuppy(#1886): present wherever `node` builds this layer (Permission.node is a dep); without it App calls are refused.
      const permission = Option.getOrUndefined(yield* Effect.serviceOption(Permission.Service))
      const root = yield* Effect.scope
      const fork = yield* FiberSet.makeRuntime<never, void, never>()
      // Server scopes close in parallel on shutdown, so one slow server's stop grace does not delay
      // the rest past a service restart's kill deadline and leave them orphaned.
      const servers = yield* Scope.fork(root, "parallel")
      // Connection callbacks run here. Created after `servers`, so the layer scope closes this set first
      // (finalizers run in reverse): in-flight callbacks are interrupted and later ones never start, so
      // connections closing with the Location publish nothing. Clients re-fetch on MCP events, which
      // would boot the Location straight back up.
      const callbacks = yield* FiberSet.makeRuntime<never, void, never>()
      // codepuppy(#2000 F9): what each local server listed the last time it ran, shared by every Location of the engine.
      const engineState = Option.getOrUndefined(yield* Effect.serviceOption(Global.Service))?.state
      const listings = rememberedListings(engineState && path.join(engineState, "mcp-listings.json"))

      const entries = new Map<ServerName, ServerEntry>()
      const sessionConnections = new Map<string, Map<ServerName, { entry: ServerEntry; connection: McpConnection.Connection; failure?: McpConnection.Failure }>>()
      const sessionLocks = KeyedMutex.makeUnsafe<string>()
      const sessionKey = (sessionID: string, server: ServerName) => JSON.stringify([sessionID, server])
      const releaseSession = (sessionID: string) => Effect.gen(function* () {
        const connections = sessionConnections.get(sessionID)
        if (!connections) return
        sessionConnections.delete(sessionID)
        yield* Effect.forEach(connections, ([server, owned]) => owned.connection.stop.pipe(sessionLocks.withLock(sessionKey(sessionID, server))), { discard: true })
      })
      const runSessionRelease = yield* Effect.context<never>()
      const runPromise = Effect.runPromiseWith(runSessionRelease)
      const sessionRuntime = registerPackageMcpRuntime(location, { releaseSession: sessionID => runPromise(releaseSession(sessionID)) })
      yield* Effect.addFinalizer(() => Effect.sync(() => sessionRuntime.dispose()))
      yield* Effect.addFinalizer(() =>
        Effect.forEach(
          Array.from(entries.values()),
          (entry) => Effect.tryPromise(() => entry.resourceWatches.dispose()).pipe(Effect.ignore),
          { concurrency: "unbounded", discard: true },
        ),
      )
      // Session IDs own these connections, even when another Location removes that Session.
      fork(bus.subscribe([SessionEvent.Archived, SessionEvent.Deleted]).pipe(
        Stream.runForEach(event => releaseSession(event.data.sessionID)),
        Effect.updateContext((context: Context.Context<never>) => context.pipe(Context.omit(Location.Service))),
      ))
      const releaseEntrySessions = (entry: ServerEntry) => Effect.gen(function* () {
        for (const [sessionID, connections] of sessionConnections) {
          for (const [server, owned] of connections) {
            if (owned.entry !== entry) continue
            connections.delete(server)
            if (!connections.size) sessionConnections.delete(sessionID)
            yield* owned.connection.stop.pipe(sessionLocks.withLock(sessionKey(sessionID, server)))
          }
        }
      })
      const attached = new Map<ServerName, AttachedEntry[]>()
      // Serializes lifecycle operations per server. Anything taking this lock from a connection
      // callback must stay forked: lifecycle operations close scopes while holding it, firing onClose.
      const locks = KeyedMutex.makeUnsafe<ServerName>()
      // Runs a requested lifecycle operation to the end even if its caller is interrupted, such as by a
      // client dropping the HTTP request. Stopped halfway, a server stays "pending" after a cancelled
      // connect, or "connected" with no connection after a cancelled disconnect. Location shutdown
      // still interrupts it.
      const transition = <E>(effect: Effect.Effect<void, E>) =>
        Effect.forkIn(effect, root, { startImmediately: true }).pipe(Effect.flatMap(Fiber.join))
      // Attached connections lock separately so a configured server of the same name never contends.
      const attachedLocks = KeyedMutex.makeUnsafe<ServerName>()
      // Legacy era only: pending URL-mode elicitation forms, settled by notifications/elicitation/complete.
      const urlElicitations = new Map<string, Form.ID>()

      // Register every remote server as an OAuth integration so credentials live in the global store
      // rather than in committed config. Servers that connect anonymously simply never use the method.
      const register = Effect.fnUntraced(function* (name: ServerName, entry: ServerEntry) {
        if (entry.config.type !== "remote" || entry.config.oauth === false) return
        const remote = entry.config
        // Key identity on name + url, not url alone: two configs for the same url under different names are
        // distinct logical servers that may hold different accounts, so they must not share a credential row.
        const suffix =
          "mcp_" +
          createHash("sha1")
            .update(name + "\u0000" + remote.url)
            .digest("hex")
            .slice(0, 16)
        const integrationID = Integration.ID.make(suffix)
        entry.integrationID = integrationID
        const methodID = Integration.MethodID.make(suffix)
        // Each registration gets its own child scope so disposal detaches it from the root scope
        // entirely; registering directly on root would accumulate a dead finalizer per replaced or
        // removed server for the lifetime of the layer.
        const scope = yield* Scope.fork(root)
        entry.registration = { dispose: Scope.close(scope, Exit.void) }
        yield* integration
          .transform((editor) => {
            editor.update(integrationID, (ref) => {
              ref.name = name
              ref.metadata = { source: "mcp" }
            })
            editor.method.update({
              integrationID,
              method: { id: methodID, type: "oauth", label: name },
              authorize: () =>
                Effect.gen(function* () {
                  const { McpOAuth } = yield* Effect.promise(() => import("./oauth.js"))
                  // codepuppy(I-01): a login after a step-up challenge asks for the scope the challenge needed.
                  return yield* McpOAuth.authorize({ name, config: withStepUpScope(remote, entry.stepUpScope), integrationID, methodID }).pipe(
                    Effect.provideService(Credential.Service, credentials),
                    Effect.provideService(FetchHttpClient.Fetch, pluginMcpFetch(name, remote.url, fetch)),
                  )
                }),
            })
          })
          .pipe(Scope.provide(scope))
      })
      // codepuppy(I-01) ── a connected server that a request found unauthorized: stopped and shown as needs_auth.
      const needsAuth = (name: ServerName, entry: ServerEntry, error: string) =>
        Effect.gen(function* () {
          if (entries.get(name) !== entry || entry.status.status !== "connected") return
          entry.resourceWatches.detach()
          yield* releaseEntrySessions(entry)
          yield* entry.connection.stop
          entry.status = { status: "needs_auth", error }
          entry.generation = (entry.generation ?? 0) + 1
          yield* bus.publish(McpEvent.StatusChanged, { server: name })
        }).pipe(locks.withLock(name))
      // codepuppy(I-01) ── end
      const requireServer = Effect.fnUntraced(function* (name: ServerName) {
        const entry = entries.get(name)
        if (!entry) return yield* new NotFoundError({ server: name })
        return entry
      })
      // codepuppy(DESIGN-connector-local-reach §4.4) ── an app bridge that changed (the app reopened, the bridge restarted, the app
      // opened after the connector started) restarts its connector in place, under the server lock and with the same steps as
      // a credential switch; never through replaceServer, which takes that lock itself. Concurrent uses restart it once.
      const bridgeChanged = (entry: ServerEntry) =>
        entry.bridgeCurrent
          ? Effect.tryPromise(entry.bridgeCurrent).pipe(Effect.map((current) => !current), Effect.orElseSucceed(() => false))
          : Effect.succeed(false)
      const refreshBridge = Effect.fnUntraced(function* (name: ServerName, entry: ServerEntry) {
        yield* interruptReconnect(entry)
        if (entry.starting) yield* Fiber.interrupt(entry.starting)
        yield* Effect.gen(function* () {
          if (entries.get(name) !== entry || entry.status.status === "disabled") return
          if (!(yield* bridgeChanged(entry))) return
          yield* Effect.logInfo("mcp.bridge-changed", { server: name })
          entry.resourceWatches.detach()
          yield* releaseEntrySessions(entry)
          entry.exits = 0 // not the connector's own exit
          yield* entry.connection.stop
          yield* entry.connection.start
        }).pipe(locks.withLock(name))
      })
      // codepuppy ── end
      const connected = Effect.fnUntraced(function* (name: ServerName) {
        yield* requireServer(name)
        const entry = yield* claim(name) // codepuppy(#2000 F9, item 21)
        if (!entry) return yield* new NotFoundError({ server: name })
        if (!waitsForFirstUse(entry) && (yield* bridgeChanged(entry))) yield* refreshBridge(name, entry) // codepuppy(DESIGN-connector-local-reach §4.4)
        yield* entry.startup.await
        return { entry, client: entry.connection.client }
      })

      // The credential one start connects with: the integration's latest, or none. Read it once per start and
      // pass the result along, so anything keyed on it and the provider it builds agree on the account.
      const selectCredential = (entry: ServerEntry) =>
        entry.config.type === "remote" && entry.integrationID
          ? credentials.list(entry.integrationID).pipe(Effect.map((rows) => rows.at(-1)))
          : Effect.succeed(undefined)

      const connectProvider = Effect.fnUntraced(function* (
        name: ServerName,
        entry: ServerEntry,
        credential: Credential.Info | undefined,
      ) {
        if (entry.config.type !== "remote" || !entry.integrationID) return undefined
        const { McpOAuth } = yield* Effect.promise(() => import("./oauth.js"))
        const provider = yield* McpOAuth.connectProvider({ config: entry.config, credential }).pipe(
          Effect.provideService(Credential.Service, credentials),
          Effect.provideService(FetchHttpClient.Fetch, pluginMcpFetch(name, entry.config.url, fetch)),
        )
        // codepuppy(I-01): remember the scope a step-up challenge asked this connection to authorize.
        return recordStepUpScope(provider, (scope) => {
          entry.stepUpScope = computeScopeUnion(entry.stepUpScope, scope)
        })
      })

      const elicitationSession = (owner: McpClient.ElicitationOwner | undefined) => owner && "sessionID" in owner ? owner.sessionID : GLOBAL_ELICITATION_SESSION_ID
      const nativeElicitation: McpClient.ElicitationHandler = {
        create: (input: {
          readonly server: string
          readonly params: McpClient.ElicitationParams
          readonly signal: AbortSignal
          readonly owner?: McpClient.ElicitationOwner
        }) =>
          Effect.gen(function* () {
            if (input.params.mode === "url") {
              const formID = Form.ID.create()
              // Legacy only: 2026-07-28 has no elicitationId and no completion notification, so the form
              // settles when the user confirms and the SDK retries the tool call itself.
              const elicitationID = input.params.elicitationId
              const key = elicitationID === undefined ? undefined : JSON.stringify([input.server, elicitationSession(input.owner), elicitationID])
              if (key) urlElicitations.set(key, formID)
              return yield* forms
                .ask({
                  id: formID,
                  sessionID: elicitationSession(input.owner),
                  title: `${input.server} is requesting input`,
                  metadata: {
                    kind: "mcp-elicitation",
                    server: input.server,
                    ...(elicitationID === undefined ? {} : { elicitationID }),
                    message: input.params.message,
                  },
                  fields: [{ key: URL_ELICITATION_FIELD_KEY, type: "external", url: input.params.url }],
                })
                .pipe(
                  Effect.raceFirst(waitForAbort(input.signal)),
                  Effect.ensuring(Effect.sync(() => key && urlElicitations.delete(key))),
                  Effect.map(
                    (state): McpClient.ElicitationResult => ({
                      action: state.status === "answered" ? "accept" : unanswered(state),
                    }),
                  ),
                )
            }
            const params = input.params
            const [field, ...fields] = Object.entries(params.requestedSchema.properties).map(([key, property]) =>
              toElicitationField(key, property, params.requestedSchema.required?.includes(key) === true),
            )
            if (!field) return { action: "accept" as const, content: {} }
            return yield* forms
              .ask({
                sessionID: elicitationSession(input.owner),
                title: `${input.server} is requesting input`,
                metadata: { kind: "mcp-elicitation", server: input.server, message: params.message },
                fields: [field, ...fields],
              })
              .pipe(
                Effect.raceFirst(waitForAbort(input.signal)),
                Effect.map((state): McpClient.ElicitationResult => {
                  if (state.status !== "answered") return { action: unanswered(state) }
                  return {
                    action: "accept",
                    content: Object.fromEntries(
                      Object.entries(state.answer).map(
                        ([key, value]): [string, NonNullable<McpClient.ElicitationResult["content"]>[string]] =>
                          typeof value === "object" ? [key, Array.from(value)] : [key, value],
                      ),
                    ),
                  }
                }),
              )
          }).pipe(
            // A shared connection runs its handlers outside this Location; forms must still belong to it.
            Effect.provideService(Location.Service, location),
          ),
        complete: (input) =>
          Effect.gen(function* () {
            const formID = urlElicitations.get(JSON.stringify([input.server, elicitationSession(input.owner), input.elicitationID]))
            if (!formID) return
            yield* forms.reply({ id: formID, answer: { [URL_ELICITATION_FIELD_KEY]: true } }).pipe(Effect.ignore)
          }),
      }

      const elicitation: McpClient.ElicitationHandler = {
        complete: nativeElicitation.complete,
        create: input => Effect.gen(function* () {
          const runtime = packageRuntime(location)
          if (!runtime?.hasElicitationHandlers(input.server)) return yield* nativeElicitation.create(input)
          if (input.owner && "ambiguous" in input.owner) {
            yield* Effect.logWarning("runtime-failed: ambiguous MCP elicitation ownership", { server: input.server, hook: "Elicitation/ElicitationResult" })
            return yield* nativeElicitation.create(input)
          }
          if (!input.owner || !("sessionID" in input.owner)) return yield* nativeElicitation.create(input)
          const occurrence = {
            sessionID: input.owner.sessionID, occurrenceId: crypto.randomUUID(), server: input.server,
            message: input.params.message, mode: input.params.mode ?? "form",
            ...(input.params.mode === "url" ? { url: input.params.url, ...(input.params.elicitationId === undefined ? {} : { elicitationId: input.params.elicitationId }) } : { requestedSchema: Schema.decodeUnknownSync(Schema.Json)(input.params.requestedSchema) }),
          }
          const { ElicitResultSchema } = yield* Effect.promise(() => import("@modelcontextprotocol/core"))
          const answer = (value: unknown) => {
            const parsed = ElicitResultSchema.safeParse(value)
            if (!parsed.success) throw Error("runtime-failed: invalid package MCP elicitation answer")
            return parsed.data
          }
          const before = yield* Effect.tryPromise(() => runtime.beforeElicitation(occurrence))
          if (before.handled) return yield* Effect.try(() => answer(before.answer))
          const response = yield* nativeElicitation.create(input)
          if (input.params.mode !== "url" && Object.keys(input.params.requestedSchema.properties).length === 0) return response
          const after = yield* Effect.tryPromise(() => runtime.afterElicitationResult({ ...occurrence, answer: response }))
          return yield* Effect.try(() => answer(after))
        }),
      }

      // codepuppy(#1885) ── MCP Tasks (DESIGN-mcp-2026-extensions §4.4): a tools/call the server took as a background task
      // returns its receipt at once. The tracker follows the task on the connection that created it, routes its input
      // requests through the elicitation entry above with the owner fixed at creation, and records the first terminal
      // status on the session as a durable synthetic message (no new event definition, ADR-054).
      // Where each task is followed: the connection that created it, and how that server recovers a login.
      type TaskRoute = { readonly client: () => McpClient.Connection | undefined; readonly needsAuth: (message: string) => Effect.Effect<void> }
      const taskRoutes = new Map<string, TaskRoute>()
      const taskKey = (owner: Pick<McpTasks.TaskOwner, "serverKey" | "taskId">) => JSON.stringify([owner.serverKey, owner.taskId])
      // A task restored after a restart is followed on its configured server once that server's identity is the same.
      const verifiedKeys = new WeakMap<ServerEntry, string>()
      const restoredRoute = (tracking: McpTasks.TaskTracking): TaskRoute | undefined => {
        const name = ServerName.make(tracking.presentation.serverName)
        const entry = entries.get(name)
        if (!entry) return undefined
        const key = verifiedKeys.get(entry)
        if (key === undefined) {
          void runPromise(skillServerKey(entry)).then((value) => verifiedKeys.set(entry, value), () => undefined)
          return undefined
        }
        if (key !== tracking.owner.serverKey) return undefined
        return { client: () => entry.connection.client, needsAuth: (message) => transition(needsAuth(name, entry, message)) }
      }
      const routeOf = (tracking: McpTasks.TaskTracking) => taskRoutes.get(taskKey(tracking.owner)) ?? restoredRoute(tracking)
      // Sessions whose turn is running: a terminal event waits for the turn to end so its history stays fixed.
      const runningSessions = new Set<string>()
      const taskStore: McpTasks.TaskStore | undefined = Option.match(yield* Effect.serviceOption(Global.Service), {
        onNone: () => undefined,
        onSome: (global) => {
          const file = path.join(global.state, "mcp-tasks", `${createHash("sha256").update(location.directory).digest("hex").slice(0, 32)}.json`)
          return {
            load: () => fsp.readFile(file, "utf8").then((text) => JSON.parse(text) as McpTasks.TaskRecord[], () => []),
            save: async (records) => {
              await fsp.mkdir(path.dirname(file), { recursive: true })
              const temporary = `${file}.${process.pid}.tmp`
              await fsp.writeFile(temporary, JSON.stringify(records), { mode: 0o600 })
              await fsp.rename(temporary, file)
            },
          }
        },
      })
      const tasks = McpTasks.makeTracker({
        wire: (tracking) => {
          const client = routeOf(tracking)?.client()
          return client?.supportsTasks ? client.tasks : undefined
        },
        elicit: async ({ server, params, owner, signal }) => {
          const { parseElicitationParams } = await import("./client.js")
          const parsed = parseElicitationParams(params)
          if (!parsed.success) throw new McpTasks.InputProtocolError(`The server sent an invalid input request: ${parsed.error.message}`)
          return runPromise(elicitation.create({ server, params: parsed.data, signal, owner: { sessionID: owner.sessionID as Session.ID } }))
        },
        finished: (event, presentation) =>
          runPromise(
            bus.publish(SessionEvent.Synthetic, {
              sessionID: event.owner.sessionID as Session.ID,
              text: McpTasks.finishedText(event, presentation.serverName),
              description: "MCP background task finished",
              metadata: { codepuppyMcpTaskFinished: event },
            }).pipe(Effect.asVoid),
          ),
        busy: (sessionID) => runningSessions.has(sessionID),
        // codepuppy(#1886): every card-visible change reaches the desktop's tool card through the runtime bridge.
        changed: (tracking) => emitMcpRuntimeEvent({ type: "mcp.task.changed", directory: location.directory, task: McpTasks.viewOf(tracking) }),
        needsAuth: (tracking, message) => {
          const route = routeOf(tracking)
          if (route) void runPromise(route.needsAuth(message).pipe(Effect.ignore))
        },
        ...(taskStore ? { store: taskStore } : {}),
      })
      yield* Effect.addFinalizer(() => Effect.sync(() => tasks.close()))
      fork(
        bus
          .subscribe([
            SessionEvent.Execution.Started,
            SessionEvent.Execution.Succeeded,
            SessionEvent.Execution.Failed,
            SessionEvent.Execution.Interrupted,
          ])
          .pipe(
            Stream.runForEach((event) => {
              const sessionID = event.data.sessionID
              if (event.type === SessionEvent.Execution.Started.type) return Effect.sync(() => runningSessions.add(sessionID))
              runningSessions.delete(sessionID)
              return Effect.promise(() => tasks.flush(sessionID))
            }),
            Effect.updateContext((context: Context.Context<never>) => context.pipe(Context.omit(Location.Service))),
          ),
      )
      fork(Effect.promise(() => tasks.restore()))
      const taskReceipt = (
        input: { readonly server: ServerName; readonly tool: string; readonly sessionID?: Session.ID; readonly owner?: { readonly messageID: string; readonly toolCallID: string } },
        result: ToolResult,
        serverKey: Effect.Effect<string>,
        client: () => McpClient.Connection | undefined,
        needsAuth: (message: string) => Effect.Effect<void>,
      ) =>
        Effect.gen(function* () {
          const task = result.task
          if (!task) return result
          if (!input.sessionID)
            return yield* new ToolCallError({
              server: input.server,
              tool: input.tool,
              message: `MCP tool "${input.tool}" on server "${input.server}" started background task ${task.taskId}, which can only be followed from a session.`,
            })
          const owner: McpTasks.TaskOwner = {
            serverKey: yield* serverKey,
            taskId: task.taskId,
            sessionID: input.sessionID,
            messageID: input.owner?.messageID ?? "",
            toolCallID: input.owner?.toolCallID ?? "",
          }
          taskRoutes.set(taskKey(owner), { client, needsAuth })
          yield* Effect.promise(() => tasks.track(owner, task, { title: input.tool, serverName: input.server }))
          const receipt: ToolResult = {
            isError: false,
            content: [
              {
                type: "text",
                text: `MCP tool "${input.tool}" on server "${input.server}" started background task ${task.taskId} (status: ${task.status}). It keeps running after this call; its result is added to this conversation when it ends. Do not call the tool again for the same work.`,
              },
            ],
          }
          return receipt
        })
      // codepuppy ── end

      const sessionConnection = (sessionID: Session.ID, server: ServerName, entry: ServerEntry) => {
        const connections = sessionConnections.get(sessionID) ?? new Map<ServerName, { entry: ServerEntry; connection: McpConnection.Connection; failure?: McpConnection.Failure }>()
        sessionConnections.set(sessionID, connections)
        return Effect.gen(function* () {
          if (sessionConnections.get(sessionID) !== connections || entries.get(server) !== entry) return yield* Effect.fail(new Error("MCP session ended before its connection was ready"))
          const current = connections.get(server)
          if (current) {
            if (!current.connection.client) yield* current.connection.start
            return current.connection
          }
          const owned: { entry: ServerEntry; connection: McpConnection.Connection; failure?: McpConnection.Failure } = {
            entry,
            connection: McpConnection.make({
              name: server,
              config: entry.config.pool && entry.config.protocol === undefined ? { ...entry.config, protocol: "auto" } : entry.config,
              directory: location.directory, clientInfo: options?.clientInfo,
              authProvider: Effect.suspend(() => selectCredential(entry).pipe(Effect.flatMap(credential => connectProvider(server, entry, credential)))),
              elicitation: {
                create: input => elicitation.create({ ...input, owner: { sessionID } }),
                complete: input => elicitation.complete({ ...input, owner: { sessionID } }),
              },
              environment, fetch, scope: servers,
              lock: sessionLocks.withLock(sessionKey(sessionID, server)), callbacks, fork,
              events: {
                connecting: Effect.void, connected: Effect.void, settled: Effect.void,
                changed: () => Effect.void,
                failed: failure => Effect.sync(() => { owned.failure = failure }),
                closed: () => owned.connection.stop,
              },
            }),
          }
          connections.set(server, owned)
          yield* owned.connection.start
          if (sessionConnections.get(sessionID) !== connections) {
            yield* owned.connection.stop
            return yield* Effect.fail(new Error("MCP session ended before its connection was ready"))
          }
          if (!owned.connection.client) return yield* Effect.fail(new Error(owned.failure?.status === "failed" ? owned.failure.error : "MCP session connection needs authentication"))
          return owned.connection
        }).pipe(sessionLocks.withLock(sessionKey(sessionID, server)))
      }

      // codepuppy(#1563 AC3) ── a failed remote server reconnects in the background: 30 s, doubling, capped at 10 min.
      // Runs only if the entry is still the live one and still failed when its turn comes.
      const interruptReconnect = Effect.fnUntraced(function* (entry: ServerEntry) {
        const reconnect = entry.reconnect
        entry.reconnect = undefined
        // A failed reconnect schedules its successor inline; it must finish rather than interrupt itself.
        if (reconnect && reconnect.id !== (yield* Effect.withFiber(Effect.succeed)).id)
          yield* Fiber.interrupt(reconnect)
      })
      const scheduleReconnect = Effect.fnUntraced(function* (name: ServerName, entry: ServerEntry) {
        yield* interruptReconnect(entry)
        entry.failures = (entry.failures ?? 0) + 1
        const generation = entry.generation
        entry.reconnect = fork(
          Effect.sleep(reconnectDelay(entry.config.type === "local" && entry.exits ? entry.exits : entry.failures)).pipe(
            Effect.andThen(
              Effect.gen(function* () {
                if (entries.get(name) !== entry || entry.status.status !== "failed" || entry.config.disabled) return
                // A later attempt (a manual reconnect, a credential switch) settled since: its own outcome decides.
                if (entry.generation !== generation || !entry.cause?.reconnect) return
                yield* entry.connection.stop
                yield* entry.connection.start
              }).pipe(locks.withLock(name)),
            ),
          ),
        )
      })
      // codepuppy ── end

      const makeEntry = (name: ServerName, source: Mcp.ServerConfig, started: number): ServerEntry => {
        // codepuppy(#2000 F2): the entry owns its definition. A transform that edits after it returned (an async plugin
        // callback) reaches only the rebuilt state, never the running server's copy, so the next rebuild does not read the
        // running server as changed and restart it.
        const config = cloneConfig(source) as Mcp.ServerConfig
        // codepuppy(#1565, #1760) ── one verified declaration feeds both the eager tool list and the trusted launch context.
        // codepuppy(#2000 item 21): the declaration file is decoded once per file version, not for every entry built.
        const bootstrap = tryCodePuppyBootstrap()
        const firstParty = declaredFirstPartyTools(name, config, bootstrap?.paths.officeMcpManifest, readFileSync, documentPythonEnvironmentFor(location), bootstrap?.launchers, bundledFirstPartyManifest)
        // codepuppy(#2000 F9): a third-party local server is offered from the listing it gave when it last ran here.
        const listing = listingKey(name, config, location.directory)
        const remembered = listings?.get(listing)
        const declared = listedFirstPartyTools(firstParty) ?? remembered?.tools
        // Local servers run on this Location's execution plane, so only Locations on the host share them.
        const pooled =
          config.pool === true &&
          config.protocol !== "legacy" &&
          (config.type === "remote" || location.workspaceID === undefined)
        const share = (input: McpConnection.Input) =>
          pool.connection({
            ...input,
            select: Effect.gen(function* () {
              if (input.config.type === "remote") {
                const credential = yield* selectCredential(entry)
                return {
                  key: McpPool.key({ ...input, credential: credential?.id }),
                  authProvider: connectProvider(name, entry, credential),
                }
              }
              // Resolved exactly as the spawn resolves it, `~` included, so the key matches where the server runs.
              const { McpStdio } = yield* Effect.promise(() => import("./stdio.js"))
              return {
                key: McpPool.key({ ...input, cwd: McpStdio.resolveCwd(input.directory, input.config.cwd) }),
                authProvider: input.authProvider,
              }
            }),
          })
        const toWatchHubClient = (client: McpClient.Connection): McpResources.WatchHubClient => ({
          supportsResourceSubscriptions: client.supportsResourceSubscriptions,
          subscribeResource: (uri, signal) => runPromise(client.subscribeResource({ uri }, signal)),
          subscribeResources: (uris, signal) => runPromise(client.subscribeResources({ uris }, signal)),
          onResourceUpdated: client.onResourceUpdated,
          onResourceSubscriptionReopened: client.onResourceSubscriptionReopened,
        })
        const resourceWatches = McpResources.makeWatchHub({
          server: name,
          readResource: (uri) =>
            runPromise(
              Effect.suspend(() => {
                const client = entry.connection.client
                if (!client) return Effect.succeed(undefined)
                return entry.connection
                  .recovering(client, (connection) => connection.readResource({ uri, refresh: true }))
                  .pipe(Effect.map((result) => (result ? toResourceContent(name, uri, result) : undefined)))
              }),
            ),
          onChanged: ({ uri, revision }) => {
            callbacks(bus.publish(ResourceChanged, { serverKey: name, server: name, uri, revision }))
          },
          onRefreshError: ({ uri, error }) => {
            callbacks(Effect.logWarning("failed to refresh subscribed MCP resource", { server: name, uri, error }))
          },
        })
        const firstUse = startsOnFirstUse(config, declared) // codepuppy(#2000 F9)
        const localLaunch = connectorLocalLaunch({ config, directory: location.directory, bootstrap, declared: firstParty, host: publishedConnectorLaunchHost }) // codepuppy(#1760)
        const bridgeCurrent = localLaunch?.host.bridgeCurrent?.bind(localLaunch.host)
        const entry: ServerEntry = {
          ...(bridgeCurrent ? { bridgeCurrent: () => bridgeCurrent({ directory: location.directory, server: name }) } : {}), // codepuppy(DESIGN-connector-local-reach §4.4)
          config,
          declared, // codepuppy(#1565, #2000 F9)
          firstUse,
          ...(firstUse && remembered ? { remembered } : {}),
          status: { status: "pending" },
          startup: Latch.makeUnsafe(),
          // codepuppy(#2000 F9): a server waiting for its first use has no attempt, so no model call waits for it.
          attempt: firstUse ? undefined : { started, settled: Latch.makeUnsafe() },
          resourceWatches,
          connection: (pooled ? share : McpConnection.make)({
            name,
            // Pooling offers 2026-07-28, the only revision a connection can be shared on.
            config: config.pool && config.protocol === undefined ? { ...config, protocol: "auto" } : config,
            directory: location.directory,
            clientInfo: options?.clientInfo,
            authProvider: Effect.suspend(() =>
              selectCredential(entry).pipe(Effect.flatMap((credential) => connectProvider(name, entry, credential))),
            ),
            elicitation,
            environment,
            fetch,
            scope: servers,
            lock: locks.withLock(name),
            callbacks,
            fork,
            localLaunch, // codepuppy(#1760)
            events: {
              connecting: Effect.gen(function* () {
                // A server still pending from creation keeps the window that started with its entry.
                if (!entry.attempt || entry.status.status !== "pending")
                  entry.attempt = { started: yield* Clock.currentTimeMillis, settled: Latch.makeUnsafe() }
                // Announce the handshake so connect() and credential reconnects don't show a stale
                // disabled/failed status for the duration of the connection attempt.
                entry.status = { status: "pending" }
                yield* bus.publish(McpEvent.StatusChanged, { server: name })
              }),
              connected: Effect.gen(function* () {
                entry.status = { status: "connected" }
                // codepuppy(#1563 AC3, #1565): a success resets the backoff; a listing other than the declaration refutes it.
                entry.generation = (entry.generation ?? 0) + 1
                entry.failures = 0
                entry.cause = undefined
                if (entry.declared && !entry.refuted && !listsDeclaration(entry.declared, entry.connection.tools ?? []))
                  entry.refuted = true
                const live = entry.connection.client
                if (live) {
                  yield* Effect.tryPromise(() => entry.resourceWatches.attach(toWatchHubClient(live))).pipe(Effect.ignore)
                }
                // codepuppy(#2000 F9): remember what it serves so the next folder that opens offers it without starting the server
                // (prompts are remembered when they load, at `changed`).
                if (live && rememberable()) callbacks(rememberCatalogs(live))
                yield* Effect.logInfo("mcp connected", { server: name, tools: entry.connection.tools?.length })
                // Announce every list a consumer may read, since each reads them only on these events. A
                // connection another Location already holds has loaded its prompts, and no later change
                // would tell this one; prompts still loading read empty now and announce themselves later.
                yield* bus.publish(McpEvent.ToolsChanged, { server: name })
                yield* bus.publish(McpEvent.ResourcesChanged, { server: name })
                yield* bus.publish(PromptsChanged, { server: name })
                yield* bus.publish(McpEvent.StatusChanged, { server: name })
              }),
              failed: (failure, _answered, cause) =>
                Effect.gen(function* () {
                  const offered = waitsForFirstUse(entry) // codepuppy(#2000 F9): it was offering what it listed last time
                  // codepuppy(#1564): the failed status carries the named cause the desktop reads back (parseFailureCode).
                  entry.status =
                    failure.status === "failed" && cause ? { ...failure, error: withFailureCode(cause.code, failure.error) } : failure
                  entry.cause = cause // codepuppy(#1563)
                  entry.generation = (entry.generation ?? 0) + 1 // codepuppy(review R1 #6)
                  yield* Effect.logWarning("mcp connect failed", { server: name, status: entry.status, code: cause?.code })
                  yield* bus.publish(McpEvent.StatusChanged, { server: name })
                  if (offered) yield* announceLists(name) // codepuppy(#2000 F9): those lists leave with its failed start
                  if (failure.status === "failed" && cause?.reconnect) yield* scheduleReconnect(name, entry) // codepuppy(#1563)
                }),
              // Every start runs under the server lock, so the attempt read here is the one it began.
              settled: Effect.suspend(() => {
                const attempt = entry.attempt
                entry.attempt = undefined
                return (attempt ? attempt.settled.open : Effect.void).pipe(Effect.ensuring(entry.startup.open))
              }),
              closed: (reason) =>
                Effect.gen(function* () {
                  // codepuppy(#1563, #1564, I-02): a remote connection that drops reconnects in the background; a local process
                  // that exits is restarted the same way at most LOCAL_RESTART_LIMIT times until the user reconnects it.
                  // The failed status carries that cause for the desktop.
                  const local = entry.config.type !== "remote"
                  if (local) entry.exits = (entry.exits ?? 0) + 1
                  entry.cause = { code: local ? "spawn_failed" : "transport", reconnect: !local || (entry.exits ?? 0) <= LOCAL_RESTART_LIMIT }
                  entry.generation = (entry.generation ?? 0) + 1 // codepuppy(review R1 #6)
                  entry.status = { status: "failed", error: withFailureCode(entry.cause.code, reason) }
                  entry.resourceWatches.detach()
                  yield* entry.connection.stop
                  yield* bus.publish(McpEvent.StatusChanged, { server: name })
                  if (entry.cause.reconnect) yield* scheduleReconnect(name, entry)
                }),
              changed: (kind) =>
                Effect.andThen(
                  // codepuppy(#2000 F9): a refreshed list joins what is remembered of this server.
                  Effect.suspend(() => {
                    const live = entry.connection.client
                    if (!live || !rememberable()) return Effect.void
                    if (kind === "resources") return Effect.sync(() => callbacks(rememberCatalogs(live)))
                    const listed = { tools: entry.connection.tools as never, ...(kind === "prompts" ? { prompts: entry.connection.prompts as never } : {}) }
                    return Effect.sync(() => callbacks(remember(listed)))
                  }),
                  bus.publish(changes[kind], { server: name }),
                ),
            },
          }),
        }
        // codepuppy(#2000 F9): a third-party local server's listing is remembered once its tools are listed (none is a listing
        // too): its tools, instructions, prompts, resources and resource templates, skills; a failed read keeps what was
        // remembered of that part. The write waits for the cross-process lock, so it runs beside the event, not in it.
        const rememberable = () => config.type === "local" && !firstParty && entry.connection.tools !== undefined
        const remember = (listed: Partial<RememberedListing>) =>
          Effect.promise(() => listings?.merge(listing, listed) ?? Promise.resolve()).pipe(Effect.andThen(learned))
        // codepuppy(#2000 item 21): a server never seen running started only so its listing becomes known. Once that listing is
        // saved whole and nothing has used it, it stops and waits for its first use like any learned server.
        const learned = Effect.suspend(() =>
          entry.firstUse || entry.demanded || entries.get(name) !== entry || entry.status.status !== "connected" || !listings?.get(listing)
            ? Effect.void
            : retireLearned(name, entry),
        )
        const rememberCatalogs = (live: McpClient.Connection) =>
          Effect.all(
            {
              catalog: entry.connection.catalog(live).pipe(Effect.orElseSucceed(() => undefined)),
              skills: live.supportsSkills ? listedSkills(live).pipe(Effect.orElseSucceed(() => undefined)) : Effect.succeed([]),
            },
            { concurrency: "unbounded" },
          ).pipe(
            Effect.flatMap(({ catalog, skills }) =>
              remember({
                tools: entry.connection.tools as never,
                instructions: live.instructions,
                ...(catalog ? { resources: catalog.resources as never, templates: catalog.templates as never } : {}),
                ...(skills ? { skills } : {}),
              }),
            ),
          )
        return entry
      }

      // codepuppy(#2000 F9): until a server waiting for its first use runs, what it served last time stands in for its lists.
      const waiting = (entry: ServerEntry) => (!entry.connection.client && entry.status.status === "pending" ? entry.remembered : undefined)
      // codepuppy(#2000 F9): such a server has no connection to announce its lists, and every reader (the tool registry, the prompt
      // commands, resource catalogs, the desktop) reads them only on these events. A waiting server follows a started one's event
      // lifecycle: its lists are announced when it is registered (with its status, as `connecting` announces a started one's) and
      // again when it leaves without having started — disconnected, replaced, removed — as `stop` announces a running one's.
      const waitsForFirstUse = (entry: ServerEntry) => entry.firstUse === true && !entry.connection.client && entry.status.status === "pending"
      const announceLists = (name: ServerName) =>
        Effect.all(
          [
            bus.publish(McpEvent.ToolsChanged, { server: name }),
            bus.publish(McpEvent.ResourcesChanged, { server: name }),
            bus.publish(PromptsChanged, { server: name }),
          ],
          { discard: true },
        )
      const announceWaiting = (name: ServerName) =>
        Effect.andThen(announceLists(name), bus.publish(McpEvent.StatusChanged, { server: name }))

      // codepuppy(#1565) ── while a first-party server starts, its bundled declaration stands in for its listing.
      const declaredFor = (name: ServerName, entry: ServerEntry): ReadonlyArray<Tool> => {
        if (!entry.declared || entry.refuted || entry.status.status !== "pending") return []
        entry.declaredTools ??= entry.declared.map((tool): Tool => ({ ...tool, server: name, codemode: entry.config.codemode }))
        return entry.declaredTools
      }
      // codepuppy(ADR-041) ── two MCP tools that would share an effective name are both refused, never last-wins.
      const refuseCollisions = (tools: ReadonlyArray<Tool>) => {
        const key = (tool: Tool) => effectiveName({ name: tool.name, options: { namespace: normalizedName({ name: tool.server }) } })
        const groups = Map.groupBy(tools, key)
        const refused = [...groups].filter(([, group]) => group.length > 1)
        for (const [alias, group] of refused)
          fork(Effect.logError("mcp tool name collision refused", { alias, tools: group.map((tool) => `${tool.server}/${tool.name}`) }))
        return refused.length === 0 ? [...tools] : tools.filter((tool) => (groups.get(key(tool))?.length ?? 0) === 1)
      }
      // codepuppy ── end

      // MCP.tools() runs every step and the tool registry compares tools by identity, so tag the
      // connection's list once per listing instead of on every read.
      const serverTools = (name: ServerName, entry: ServerEntry) => {
        const source = entry.connection.tools
        if (!source) return declaredFor(name, entry) // codepuppy(#1565)
        if (entry.tagged?.source !== source)
          entry.tagged = {
            source,
            tools: source.map(
              (tool): Tool => ({
                ...tool,
                server: name,
                codemode: entry.config.codemode,
              }),
            ),
          }
        return entry.tagged.tools
      }

      // codepuppy(#2000 F9): the resources and templates a server waiting for its first use served last time.
      const rememberedCatalog = (name: ServerName, entry: ServerEntry) => {
        const remembered = waiting(entry)
        if (!remembered) return undefined
        return toCatalog(name, { resources: (remembered.resources ?? []) as never, templates: (remembered.templates ?? []) as never })
      }
      const toCatalog = (name: ServerName, catalog: McpConnection.Catalog) =>
        ResourceCatalog.make({
          resources: catalog.resources.map((resource) =>
            Resource.make({
              server: name,
              name: resource.name,
              uri: resource.uri,
              description: resource.description,
              mimeType: resource.mimeType,
            }),
          ),
          templates: catalog.templates.map((template) =>
            ResourceTemplate.make({
              server: name,
              name: template.name,
              uriTemplate: template.uriTemplate,
              description: template.description,
              mimeType: template.mimeType,
            }),
          ),
        })

      // codepuppy(#1886): assigned once the runtime bridge is published; a closed connection closes its App views (§5.3).
      let serverClosed: (entry: ServerEntry) => Effect.Effect<void> = () => Effect.void
      const disposeServer = Effect.fnUntraced(function* (entry: ServerEntry) {
        yield* interruptReconnect(entry)
        yield* Effect.tryPromise(() => entry.resourceWatches.dispose()).pipe(Effect.ignore)
        yield* releaseEntrySessions(entry)
        yield* entry.connection.stop
        if (entry.registration) yield* entry.registration.dispose
        yield* serverClosed(entry)
      })

      // codepuppy(#2000 F9) ── the first use of a server waiting for it starts it, in the same shape as the initial start;
      // the caller then waits for that attempt (callTool on `attempt.settled`, other reads on `startup`).
      const firstUse = Effect.fnUntraced(function* (name: ServerName, entry: ServerEntry) {
        if (!entry.firstUse || entry.demanded || entries.get(name) !== entry) return
        entry.demanded = true
        const attempt = (entry.attempt ??= { started: yield* Clock.currentTimeMillis, settled: Latch.makeUnsafe() })
        yield* Effect.logInfo("mcp.first-use", { server: name })
        entry.starting = fork(
          Effect.gen(function* () {
            // connect() or disconnect() may have settled the server while this start waited for the lock.
            if (entry.status.status !== "pending") return
            yield* entry.connection.start
          }).pipe(locks.withLock(name), Effect.ensuring(Effect.andThen(attempt.settled.open, entry.startup.open))),
        )
      })
      // codepuppy(#2000 item 21): a use claims its server. One that started on its own (to learn its listing) and is not used yet is
      // re-read and marked used under its lock — the lock a retirement holds until its waiting replacement is registered — so a use
      // and a retirement exclude each other: the use either keeps the running server or starts its replacement.
      const claim = Effect.fnUntraced(function* (name: ServerName) {
        const seen = entries.get(name)
        const entry =
          !seen || seen.firstUse || seen.demanded
            ? seen
            : yield* Effect.sync(() => {
                const current = entries.get(name)
                if (current && !current.firstUse) current.demanded = true
                return current
              }).pipe(locks.withLock(name))
        if (entry) yield* firstUse(name, entry)
        return entry
      })
      // codepuppy ── end

      // codepuppy(#1963): DESIGN-v033 §4.9.2 —— release and register synchronously, handshake in the background in the same
      // shape as the initial start, so reconcile (and the plugin activation batch that awaits its notification) never
      // waits for one server's handshake. Returns whether a start was forked.
      const replaceServer = Effect.fnUntraced(function* (name: ServerName, serverConfig: Mcp.ServerConfig) {
        const previous = entries.get(name)
        const previousWaited = previous !== undefined && waitsForFirstUse(previous) // codepuppy(#2000 F9)
        if (previous) yield* disposeServer(previous)
        const entry = makeEntry(name, serverConfig, yield* Clock.currentTimeMillis)
        entries.set(name, entry)
        let forked = false
        yield* Effect.gen(function* () {
          yield* register(name, entry)
          if (serverConfig.disabled) {
            entry.status = { status: "disabled" }
            yield* bus.publish(McpEvent.StatusChanged, { server: name })
            if (previousWaited) yield* announceLists(name) // codepuppy(#2000 F9): the lists it was offering leave with it
            return
          }
          // codepuppy(#2000 F9): its first use starts it; readers then wait for that start, not for this replacement. Its known
          // lists are announced now; a waiting one it replaces takes its lists with it.
          if (entry.firstUse) return yield* announceWaiting(name)
          if (previousWaited) yield* announceLists(name)
          entry.starting = fork(
            Effect.gen(function* () {
              // connect() or disconnect() may have settled the server while this start waited for the lock.
              if (entry.status.status !== "pending") return
              yield* entry.connection.start
            }).pipe(locks.withLock(name), Effect.ensuring(entry.startup.open)),
          )
          forked = true
        }).pipe(
          // Settle startup even when registration fails or replacement is interrupted, so readers cannot hang.
          // codepuppy(#2000 F9): a server waiting for its first use settles it when that use starts it.
          Effect.ensuring(Effect.suspend(() => (forked || entry.firstUse ? Effect.void : entry.startup.open))),
        )
        return forked
      })

      const removeServer = Effect.fnUntraced(function* (name: ServerName, entry: ServerEntry) {
        const waited = waitsForFirstUse(entry) // codepuppy(#2000 F9)
        yield* disposeServer(entry)
        // Credentials are keyed by name + URL and intentionally survive removal for a later re-add.
        entries.delete(name)
        yield* bus.publish(McpEvent.StatusChanged, { server: name })
        if (waited) yield* announceLists(name) // codepuppy(#2000 F9)
      })

      const toAttachedTools = (server: ServerName, tools: ReadonlyArray<McpClient.Tool>) =>
        tools.map((tool): Tool => ({ ...tool, server }))

      const detach = Effect.fnUntraced(function* (name: ServerName, entry: AttachedEntry) {
        const stack = attached.get(name) ?? []
        if (!stack.includes(entry)) return
        const remaining = stack.filter((item) => item !== entry)
        const next = remaining.at(-1)
        if (!next) {
          attached.delete(name)
          yield* Scope.close(entry.scope, Exit.void)
          return yield* bus.publish(McpEvent.ToolsChanged, { server: name })
        }
        // Unlocked reads must never pick a closing connection, so update the stack before closing it.
        attached.set(name, remaining)
        yield* Scope.close(entry.scope, Exit.void)
        // Closing an idle connection changes nothing visible.
        if (stack.at(-1) !== entry) return
        // Idle connections ignore tool list changes, so the one taking over lists its tools again. A short
        // timeout keeps a half-open connection from holding the lock; it then keeps its stored tools.
        const previous = next.tools
        yield* next.client.tools().pipe(
          Effect.timeout(FALLBACK_LIST_TIMEOUT),
          Effect.map((tools) => {
            next.tools = toAttachedTools(name, tools)
          }),
          Effect.ignore,
        )
        // Readers may have seen the stored tools in the meantime, so compare against both.
        if (!isDeepStrictEqual(entry.tools, next.tools) || !isDeepStrictEqual(previous, next.tools))
          yield* bus.publish(McpEvent.ToolsChanged, { server: name })
      })

      // The handshake runs interruptibly and outside the lock, so a stalled client never blocks detach or
      // fallback for its name; the lock only guards adding the finished connection to the stack.
      const attach = Effect.fnUntraced(function* (name: ServerName, transport: Transport) {
        const { McpClient } = yield* Effect.promise(() => import("./client.js"))
        const scope = yield* Effect.acquireRelease(Scope.fork(root), (scope) => Scope.close(scope, Exit.void))
        // The client registers its own close only once initialized; closing the scope mid-handshake (caller
        // interruption or Location shutdown) must still close the transport right away.
        yield* Scope.addFinalizer(scope, Effect.promise(() => transport.close()).pipe(Effect.ignore))
        let closed = false
        const result = yield* McpClient.connect({
          server: name,
          config: { type: "attached", transport },
          directory: location.directory,
          elicitation,
          clientInfo: options?.clientInfo,
        }).pipe(
          Effect.tap((connection) =>
            Effect.sync(() =>
              connection.onClose(() => {
                closed = true
              }),
            ),
          ),
          Effect.flatMap((connection) => connection.tools().pipe(Effect.map((tools) => ({ connection, tools })))),
          Effect.provideService(Environment.Service, environment),
          Scope.provide(scope),
          Effect.onError(() => Scope.close(scope, Exit.void)),
          Effect.mapError((error) =>
            error instanceof McpClient.ConnectError
              ? error
              : new McpClient.ConnectError({ server: name, message: error.message }),
          ),
        )
        const register = Effect.gen(function* () {
          if (closed) {
            yield* Scope.close(scope, Exit.void)
            return yield* new McpClient.ConnectError({ server: name, message: "Connection closed" })
          }
          const entry: AttachedEntry = { scope, client: result.connection, tools: toAttachedTools(name, result.tools) }
          attached.set(name, [...(attached.get(name) ?? []), entry])
          const locked = <E>(effect: Effect.Effect<void, E>) =>
            fork(effect.pipe(attachedLocks.withLock(name), Effect.ignore))
          result.connection.onClose(() => locked(detach(name, entry)))
          // Bounded like fallback so a connection that stalls after announcing a change cannot hold the lock.
          const refresh = result.connection.tools().pipe(
            Effect.timeout(FALLBACK_LIST_TIMEOUT),
            Effect.map((tools) => {
              entry.tools = toAttachedTools(name, tools)
            }),
            Effect.andThen(bus.publish(McpEvent.ToolsChanged, { server: name })),
          )
          result.connection.onToolsChanged(() =>
            locked(Effect.suspend(() => (attached.get(name)?.at(-1) === entry ? refresh : Effect.void))),
          )
          yield* Effect.logInfo("mcp client attached", { server: name, tools: entry.tools.length })
          yield* bus.publish(McpEvent.ToolsChanged, { server: name })
          return entry
        })
        yield* Effect.acquireRelease(register.pipe(attachedLocks.withLock(name)), (entry) =>
          detach(name, entry).pipe(attachedLocks.withLock(name)),
        )
      })

      let booted = false
      const overrides = new Map<ServerName, Mcp.ServerConfig | false>()
      const reconcileLock = Semaphore.makeUnsafe(1)
      // codepuppy(#2000 item 21): the learned server's process stops and a server waiting for its first use takes its place, built
      // from the listing just saved. Same locks, in the same order, as a reconcile replacement; a use, a reconnect or a replacement
      // that came first keeps it.
      const retireLearned = (name: ServerName, entry: ServerEntry) =>
        reconcileLock.withPermit(
          Effect.gen(function* () {
            if (entries.get(name) !== entry || entry.demanded || entry.firstUse || entry.status.status !== "connected") return
            yield* Effect.logInfo("mcp.first-use.learned", { server: name })
            // codepuppy(alpha-work#366 T19): the waiting server stands in before the process is stopped, not after: a turn prepared
            // while the process ends is offered the same lists. A use of it waits for this lock, so it starts after that end.
            entries.set(name, makeEntry(name, entry.config, yield* Clock.currentTimeMillis))
            yield* disposeServer(entry)
            yield* announceWaiting(name)
          }).pipe(locks.withLock(name)),
        )
      // codepuppy(#1963): DESIGN-v033 §4.9.3 —— which server changed and whether its start was forked; names only.
      const noteReconcile = (server: ServerName, change: "boot" | "changed" | "added" | "removed", inActivation: boolean, startForked: boolean) =>
        Effect.logInfo("mcp.reconcile", { server, change, inActivation, startForked })
      const reconcile = Effect.fnUntraced(function* (inActivation: boolean) {
        const servers = state.get().servers
        // S-07: package toggles may withdraw a handler while the server definition stays identical.
        for (const connections of sessionConnections.values()) {
          for (const [name, owned] of connections) {
            if (packageRuntime(location)?.hasElicitationHandlers(name)) continue
            yield* releaseEntrySessions(owned.entry)
          }
        }
        if (!booted) {
          booted = true
          const started = yield* Clock.currentTimeMillis
          for (const [name, server] of servers) {
            entries.set(name, makeEntry(name, server, started))
          }
          yield* Effect.forEach(entries, ([name, entry]) => register(name, entry), { discard: true })

          // Initial connections stay asynchronous so one slow server does not block Location startup.
          for (const [name, entry] of entries) {
            yield* noteReconcile(name, "boot", inActivation, !entry.config.disabled && !entry.firstUse)
            if (entry.config.disabled) {
              entry.status = { status: "disabled" }
              entry.startup.openUnsafe()
              yield* bus.publish(McpEvent.StatusChanged, { server: name })
              continue
            }
            // codepuppy(#2000 F9): its first use starts it; its known lists are announced now.
            if (entry.firstUse) {
              yield* announceWaiting(name)
              continue
            }
            entry.starting = fork( // codepuppy(#1690)
              Effect.gen(function* () {
                // connect() or disconnect() may have settled the server while this startup waited to run.
                if (entry.status.status !== "pending") return yield* entry.startup.open
                yield* entry.connection.start
                // codepuppy(#1690): settle readers even when removal interrupts it before it reached the start.
              }).pipe(locks.withLock(name), Effect.ensuring(entry.startup.open)),
            )
          }
          return
        }

        for (const [name, entry] of entries) {
          const updated = servers.get(name)
          if (isDeepStrictEqual(entry.config, updated)) continue
          // codepuppy(#1690): a start still in its handshake would hold the lock until the startup timeout (30 s by
          // default), so removal on Location shutdown waited it out. Interrupt it first: the client closes the transport
          // on the way out (stdin, grace, SIGTERM, SIGKILL) and the removal below closes the attempt's scope.
          yield* interruptReconnect(entry)
          if (entry.starting) yield* Fiber.interrupt(entry.starting)
          if (!updated) {
            yield* removeServer(name, entry).pipe(locks.withLock(name))
            yield* noteReconcile(name, "removed", inActivation, false)
            continue
          }
          yield* noteReconcile(name, "changed", inActivation, yield* replaceServer(name, updated).pipe(locks.withLock(name)))
        }
        for (const [name, updated] of servers) {
          if (!entries.has(name)) yield* noteReconcile(name, "added", inActivation, yield* replaceServer(name, updated).pipe(locks.withLock(name)))
        }
      })

      // Bring a server online (or back to needs_auth) when its integration's credential changes, so an
      // OAuth login takes effect without a restart. Only fires for the integrations we registered.
      const reconnect = (integrationID: Integration.ID) =>
        Effect.gen(function* () {
          const match = Array.from(entries).find(([, entry]) => entry.integrationID === integrationID)
          if (!match) return
          const name = match[0]
          yield* interruptReconnect(match[1])
          yield* Effect.gen(function* () {
            // add() or remove() may have replaced or deleted the entry while we waited for the lock.
            const entry = entries.get(name)
            if (!entry || entry.integrationID !== integrationID) return
            if (entry.status.status === "disabled") return
            entry.resourceWatches.detach()
            yield* releaseEntrySessions(entry)
            yield* entry.connection.stop
            yield* entry.connection.start
          }).pipe(locks.withLock(name))
        })
      fork(
        bus
          .subscribe(Credential.Event.Switched)
          .pipe(Stream.runForEach((event) => Effect.sync(() => fork(reconnect(event.data.integrationID))))),
      )
      const state: State.Interface<Data, Editor> = State.create<Data, Editor>({
        name: "mcp",
        initial: () => ({
          servers: new Map(
            Array.from(overrides).flatMap(([name, config]) =>
              config === false ? [] : [[name, cloneConfig(config)] as const],
            ),
          ),
          removed: new Set(Array.from(overrides).flatMap(([name, config]) => (config === false ? [name] : []))),
        }),
        editor: (editor) => ({
          list: () => Array.from(editor.servers),
          get: (server) => editor.servers.get(ServerName.make(server)),
          set: (server, serverConfig) => {
            const name = ServerName.make(server)
            if (editor.removed.has(name)) return
            editor.servers.set(name, cloneConfig(serverConfig))
          },
          update: (server, update) => {
            const current = editor.servers.get(ServerName.make(server))
            if (!current) return
            update(current)
          },
          remove: (server) => editor.servers.delete(ServerName.make(server)),
        }),
        // codepuppy(#1963): the notification runs in the batching fiber, so the plugin activation marker is readable here.
        notify: () =>
          Effect.flatMap(InActivation, (inActivation) =>
            State.reconcile(root, fork, () => reconcileLock.withPermit(reconcile(inActivation))),
          ),
      })

      // codepuppy(#1885): Skills over MCP. Directories hold metadata only and honour the server's ttlMs.
      const skillDirectories = new WeakMap<McpClient.Connection, { readonly expires: number; readonly skills: McpSkill[] }>()
      const listSkills = Effect.fnUntraced(function* (client: McpClient.Connection) {
        const cached = skillDirectories.get(client)
        if (cached && cached.expires > Date.now()) return cached.skills
        const skills: McpSkill[] = []
        let cursor: string | undefined
        let ttlMs = Number.MAX_SAFE_INTEGER
        do {
          const page = yield* client.listSkills({ cursor })
          skills.push(...page.skills)
          ttlMs = Math.min(ttlMs, page.ttlMs)
          cursor = page.nextCursor
        } while (cursor !== undefined)
        skillDirectories.set(client, { expires: Date.now() + ttlMs, skills })
        return skills
      })
      const skillServerKey = Effect.fnUntraced(function* (entry: ServerEntry) {
        if (entry.config.type !== "remote")
          return McpSkills.serverKey(["local", entry.config.command, entry.config.cwd ?? null, location.directory])
        const credential = yield* selectCredential(entry).pipe(Effect.orElseSucceed(() => undefined))
        return McpSkills.serverKey(["remote", entry.config.url, credential?.id ?? null])
      })
      const skillTarget = (server: string) =>
        connected(ServerName.make(server)).pipe(
          Effect.mapError((error) => new Error(error.message)),
          Effect.flatMap((target) =>
            target.client?.supportsSkills
              ? Effect.succeed({ ...target, client: target.client })
              : Effect.fail(new Error(unavailable(ServerName.make(server), target.entry.status))),
          ),
        )
      const remoteSkills = McpSkills.makeRemote({
        scope: { kind: "project", projectKey: location.project.canonical },
        catalogs: () =>
          Effect.forEach(
            Array.from(entries),
            ([name, entry]) => {
              const client = entry.connection.client
              // codepuppy(#2000 F9): a server waiting for its first use lists the skills it served last time.
              const remembered = client ? undefined : waiting(entry)?.skills
              if (remembered?.length)
                return skillServerKey(entry).pipe(
                  Effect.map((serverKey) => [{ server: name, serverKey, skills: [...remembered] }]),
                  Effect.orElseSucceed(() => []),
                )
              if (!client?.supportsSkills) return Effect.succeed([])
              return Effect.all({ skills: listSkills(client), serverKey: skillServerKey(entry) }).pipe(
                Effect.map(({ skills, serverKey }) => [{ server: name, serverKey, skills }]),
                Effect.orElseSucceed(() => []),
              )
            },
            { concurrency: "unbounded" },
          ).pipe(Effect.map((catalogs) => catalogs.flat())),
        getSkill: (server, uri) =>
          skillTarget(server).pipe(
            Effect.flatMap((target) =>
              target.entry.connection.recovering(target.client, (connection) => connection.getSkill({ uri })),
            ),
            Effect.map((result) => result.skill),
          ),
        read: (server, uri) =>
          skillTarget(server).pipe(
            Effect.flatMap((target) =>
              target.entry.connection.recovering(target.client, (connection) => connection.readResource({ uri, refresh: true })),
            ),
            Effect.map((result) => {
              const part = result?.contents.find((item) => item.uri === uri) ?? result?.contents[0]
              return part && McpSkills.contentBytes(part)
            }),
          ),
      })
      const skillRegistry = yield* Effect.serviceOption(Skill.Service)
      if (Option.isSome(skillRegistry)) yield* skillRegistry.value.bindRemote(remoteSkills)

      const service = Service.of({
        transform: state.transform,
        reload: state.reload,
        servers: Effect.fn("MCP.servers")(function* () {
          return Array.from(entries)
            .toSorted(([a], [b]) => a.localeCompare(b))
            .map(
              ([name, entry]): ServerInfo => ({
                name,
                // codepuppy(#2000 F9): a server waiting for (or starting on) its first use reads as ready until a start fails.
                status: entry.firstUse && entry.status.status === "pending" ? { status: "connected" } : entry.status,
                title: entry.connection.client?.title,
                integrationID: entry.integrationID,
              }),
            )
        }),
        add: Effect.fn("MCP.add")(function* (server, config) {
          const name = ServerName.make(server)
          // codepuppy(#2000 F3): the same definition again changes nothing, so it rebuilds nothing (the desktop re-adds on every convergence).
          if (isDeepStrictEqual(overrides.get(name), config)) return
          overrides.set(name, config)
          yield* state.reload()
        }),
        connect: Effect.fn("MCP.connect")(function* (server) {
          const name = ServerName.make(server)
          const current = yield* requireServer(name)
          yield* interruptReconnect(current)
          // codepuppy(#1963): a start still in its handshake holds the server lock; interrupt it first (same order as the
          // reconcile removal) so connect neither waits out its timeout nor races a second handshake. A finished start is
          // a no-op to interrupt.
          if (current.starting) yield* Fiber.interrupt(current.starting)
          yield* transition(
            Effect.gen(function* () {
              const entry = yield* requireServer(name)
              entry.demanded = true // codepuppy(#2000 F9): an explicit connect is a use
              entry.resourceWatches.detach()
              yield* releaseEntrySessions(entry)
              entry.exits = 0 // codepuppy(I-02): the user's reconnect renews the local restart allowance
              yield* entry.connection.stop
              yield* entry.connection.start
            }).pipe(locks.withLock(name)),
          )
        }),
        disconnect: Effect.fn("MCP.disconnect")(function* (server) {
          const name = ServerName.make(server)
          const current = yield* requireServer(name)
          yield* interruptReconnect(current)
          // codepuppy(#1963): same order as connect — a start still in its handshake holds the server lock; interrupt it
          // first so disconnect does not wait out the start's timeout.
          if (current.starting) yield* Fiber.interrupt(current.starting)
          yield* transition(
            Effect.gen(function* () {
              const entry = yield* requireServer(name)
              const waited = waitsForFirstUse(entry) // codepuppy(#2000 F9)
              entry.demanded = false // An explicit disconnect releases this connector's idle first-use claim.
              entry.resourceWatches.detach()
              yield* releaseEntrySessions(entry)
              yield* entry.connection.stop
              entry.status = { status: "disabled" }
              if (waited) yield* announceLists(name) // codepuppy(#2000 F9): its known lists leave with it
              // codepuppy(I-01): explicit disconnect logs this MCP account out; ordinary transport teardown does not.
              entry.stepUpScope = undefined
              const credential = yield* selectCredential(entry)
              if (entry.config.type === "remote" && credential?.value.type === "oauth") {
                const { McpOAuth } = yield* Effect.promise(() => import("./oauth.js"))
                yield* McpOAuth.revoke({ name, config: entry.config, credential: credential.value }).pipe(
                  Effect.provideService(FetchHttpClient.Fetch, pluginMcpFetch(name, entry.config.url, fetch)),
                )
                yield* credentials.remove(credential.id)
              }
              yield* bus.publish(McpEvent.StatusChanged, { server: name })
            }).pipe(locks.withLock(name)),
          )
        }),
        remove: Effect.fn("MCP.remove")(function* (server) {
          const name = ServerName.make(server)
          yield* requireServer(name)
          overrides.set(name, false)
          yield* state.reload()
        }),
        attach: Effect.fn("MCP.attach")(function* (client, transport) {
          yield* attach(ServerName.make(client), transport)
        }),
        // Reads report what is connected now; servers still starting contribute once they publish a change.
        tools: Effect.fn("MCP.tools")(function* () {
          // codepuppy(DESIGN-connector-local-reach §4.4): a failed local connector whose app bridge has since changed (opened after
          // the connector failed) restarts in the background; its tools arrive with the change it publishes.
          for (const [name, entry] of entries)
            if (entry.status.status === "failed" && entry.bridgeCurrent)
              fork(Effect.gen(function* () {
                if (yield* bridgeChanged(entry)) yield* refreshBridge(name, entry)
              }))
          const clients = Array.from(attached.values()).flatMap((stack) => stack.at(-1)?.tools ?? [])
          // Match callTool: an attached client's tool shadows a configured server's tool of the same name.
          const shadowed = new Set(clients.map((tool) => `${tool.server}\0${tool.name}`))
          return refuseCollisions([
            ...Array.from(entries)
              .flatMap(([name, entry]) => serverTools(name, entry))
              .filter((tool) => !shadowed.has(`${tool.server}\0${tool.name}`)),
            ...clients,
          ]).toSorted((a, b) => a.server.localeCompare(b.server) || a.name.localeCompare(b.name)) // codepuppy(ADR-041)
        }),
        awaitStartup: Effect.fn("MCP.awaitStartup")(function* () {
          const now = yield* Clock.currentTimeMillis
          yield* Effect.all(
            Array.from(entries.values()).flatMap((entry) => {
              if (entry.status.status !== "pending" || !entry.attempt) return []
              const remaining = entry.attempt.started + STARTUP_GRACE_MS - now
              return remaining > 0 ? [entry.attempt.settled.await.pipe(Effect.raceFirst(Effect.sleep(remaining)))] : []
            }),
            { concurrency: "unbounded", discard: true },
          )
        }),
        callTool: Effect.fn("MCP.callTool")(function* (input, progress, preparation) {
          const server = ServerName.make(input.server)
          const call = (connection: McpClient.Connection) =>
            connection.callTool({ name: input.name, args: input.args, sessionID: input.sessionID, preparation }, progress) // codepuppy(#1775, #1760, I-02)
          const failed = (owner: string) =>
            Effect.mapError(
              (error: Error) =>
                new ToolCallError({
                  server,
                  tool: input.name,
                  message: `MCP tool "${input.name}" on ${owner} "${server}" failed: ${error.message}`,
                }),
            )
          // An attached client owns the tools it lists, even when a configured server shares its name, and
          // owns its name outright when no configured server has it.
          const client = attached.get(server)?.at(-1)
          const receiptInput = { server, tool: input.name, ...(input.sessionID ? { sessionID: input.sessionID } : {}), ...(input.owner ? { owner: input.owner } : {}) } // codepuppy(#1885)
          if (client && (client.tools.some((tool) => tool.name === input.name) || !entries.has(server)))
            return yield* call(client.client).pipe(
              failed("client"),
              Effect.flatMap((result) => taskReceipt(receiptInput, result, Effect.succeed(McpSkills.serverKey(["attached", server])), () => client.client, () => Effect.void)), // codepuppy(#1885)
            )
          // codepuppy(#1565): a call planned against the bundled declaration waits for this server's own attempt, and
          // runs only if the connection lists the declared definition; otherwise it fails and the declaration is dropped.
          const planned = yield* claim(server) // codepuppy(#2000 F9, item 21)
          const declared =
            planned && !planned.refuted && planned.status.status === "pending"
              ? planned.declared?.find((tool) => tool.name === input.name)
              : undefined
          if (declared && planned?.attempt) yield* planned.attempt.settled.await
          const target = yield* connected(server)
          if (!target.client)
            return yield* new ToolCallError({
              server,
              tool: input.name,
              message: unavailable(server, target.entry.status),
            })
          if (declared) {
            const live = target.entry.connection.tools?.find((tool) => tool.name === input.name)
            if (!live || !sameTool(declared, live)) {
              target.entry.refuted = true
              yield* bus.publish(McpEvent.ToolsChanged, { server })
              return yield* new ToolCallError({
                server,
                tool: input.name,
                message: `MCP tool "${input.name}" on server "${server}" changed after it was offered from the bundled declaration; it was not run. Use the tool as the server now lists it.`,
              })
            }
          }
          // codepuppy(S-07): only a matching handler makes a remote transport Session-owned.
          const connection = input.sessionID && target.entry.config.type === "remote" && packageRuntime(location)?.hasElicitationHandlers(server)
            ? yield* sessionConnection(input.sessionID, server, target.entry).pipe(failed("server"))
            : target.entry.connection
          const activeClient = connection.client
          if (!activeClient) return yield* new ToolCallError({ server, tool: input.name, message: "MCP session connection is unavailable" })
          // codepuppy(#1563 AC6) ── the retry after a recovered session (a new server generation) is sent only if the
          // server still lists the definition the first send went out under; otherwise nothing more is sent.
          const basis = target.entry.connection.tools?.find((tool) => tool.name === input.name)
          const changed = new Error(
            `MCP tool "${input.name}" on server "${server}" changed after this request was prepared; it was not run. Use the tool as the server now lists it.`,
          )
          let sends = 0
          if (connection !== target.entry.connection && basis) {
            const owned = connection.tools?.find(tool => tool.name === input.name)
            if (!owned || !sameTool(basis, owned)) return yield* new ToolCallError({ server, tool: input.name, message: changed.message })
          }
          const send = (currentClient: McpClient.Connection) =>
            Effect.suspend(() => {
              sends += 1
              if (sends === 1 || !basis) return call(currentClient)
              const live = connection.tools?.find((tool) => tool.name === input.name)
              return live && sameTool(basis, live) ? call(currentClient) : Effect.fail(changed)
            })
          // codepuppy(#1885): a background task follows the connection that created it (a session-owned one when it was).
          const follow = connection === target.entry.connection ? () => target.entry.connection.client : () => connection.client
          return yield* connection.recovering(activeClient, send).pipe(
            // codepuppy(I-01): the server wants a login again (a step-up challenge, or a token it no longer accepts). The
            // connection cannot sign in on its own, so the server shows needs_auth until the user does.
            Effect.tapError((error) =>
              // The client module is loaded lazily, so match the tagged error by tag rather than class.
              "_tag" in error && error._tag === "MCP.NeedsAuthError" ? transition(needsAuth(server, target.entry, error.message)) : Effect.void,
            ),
            Effect.mapError((error: Error) =>
              error === changed ? new ToolCallError({ server, tool: input.name, message: changed.message }) : error,
            ),
            Effect.catchIf(
              (error): error is Error => !(error instanceof ToolCallError),
              (error) => failed("server")(Effect.fail(error)),
            ),
            Effect.flatMap((result) => taskReceipt(receiptInput, result, skillServerKey(target.entry), follow, (message) => transition(needsAuth(server, target.entry, message)))), // codepuppy(#1885)
          )
          // codepuppy ── end
        }),
        instructions: Effect.fn("MCP.instructions")(function* () {
          return Array.from(entries)
            .flatMap(([server, entry]) => {
              const instructions = entry.connection.client?.instructions ?? waiting(entry)?.instructions // codepuppy(#2000 F9)
              if (!instructions) return []
              return [{ server, instructions }]
            })
            .toSorted((a, b) => a.server.localeCompare(b.server))
        }),
        prompts: Effect.fn("MCP.prompts")(function* () {
          return Array.from(entries)
            .flatMap(([server, entry]) =>
              (entry.connection.prompts ?? waiting(entry)?.prompts ?? []).map((prompt): Prompt => ({ ...(prompt as McpClient.Prompt), server })), // codepuppy(#2000 F9)
            )
            .toSorted((a, b) => a.server.localeCompare(b.server) || a.name.localeCompare(b.name))
        }),
        prompt: Effect.fn("MCP.prompt")(function* (input) {
          const target = yield* connected(ServerName.make(input.server))
          if (!target.client) return undefined
          return yield* target.entry.connection
            .recovering(target.client, (connection) => connection.prompt({ name: input.name, args: input.args }))
            .pipe(Effect.orElseSucceed(() => undefined))
        }),
        resourceCatalog: Effect.fn("MCP.resourceCatalog")(function* () {
          const empty = ResourceCatalog.make({ resources: [], templates: [] })
          const catalogs = yield* Effect.forEach(
            Array.from(entries),
            ([name, entry]) =>
              entry.connection.client
                ? entry.connection.catalog(entry.connection.client).pipe(
                    Effect.map((catalog) => toCatalog(name, catalog)),
                    Effect.orElseSucceed(() => empty),
                  )
                : Effect.succeed(rememberedCatalog(name, entry) ?? empty), // codepuppy(#2000 F9)
            { concurrency: "unbounded" },
          )
          return mergeCatalogs(catalogs)
        }),
        resources: Effect.fn("MCP.resources")(function* (input) {
          const name = ServerName.make(input.server)
          const target = yield* connected(name)
          if (!target.client) return ResourceCatalog.make({ resources: [], templates: [] })
          return mergeCatalogs([toCatalog(name, yield* target.entry.connection.catalog(target.client))])
        }),
        readResource: Effect.fn("MCP.readResource")(function* (input) {
          const name = ServerName.make(input.server)
          const target = yield* connected(name)
          if (!target.client) return undefined
          const result = yield* target.entry.connection.recovering(target.client, (connection) =>
            connection.readResource({ uri: input.uri }),
          )
          if (!result) return undefined
          return toResourceContent(name, input.uri, result)
        }),
        tasks, // codepuppy(#1885)
        complete: Effect.fn("MCP.complete")(function* (input, signal) {
          const name = ServerName.make(input.server)
          const target = yield* connected(name)
          if (!target.client) return undefined
          return yield* target.entry.connection.recovering(target.client, (connection) =>
            connection.complete({ ref: input.ref, argument: input.argument, context: input.context }, signal),
          )
        }),
        watchResource: Effect.fn("MCP.watchResource")(function* (input, signal) {
          const name = ServerName.make(input.server)
          const target = yield* connected(name)
          if (!target.client) return yield* Effect.fail(new Error(unavailable(name, target.entry.status)))
          return yield* Effect.tryPromise({
            try: () => target.entry.resourceWatches.watch(input.uri, signal),
            catch: (error) => (error instanceof Error ? error : new Error(String(error))),
          })
        }),
      })

      // codepuppy(#1886) ── the desktop host's view of this Location's MCP (task cards, App views, dynamic skill preview),
      // relayed by the sidecar over its parentPort (orchestrator ruling #1886 r2 Option B: no new upstream route or event).
      // Every call is bound to a server this Location owns, found by the same serverKey the skill and task code mint.
      const serverByKey = Effect.fnUntraced(function* (serverKey: string) {
        for (const [name, entry] of entries) if ((yield* skillServerKey(entry)) === serverKey) return { name, entry }
        return undefined
      })
      const keyed = <A>(serverKey: string, use: (name: ServerName) => Effect.Effect<A, unknown>) =>
        serverByKey(serverKey).pipe(
          Effect.flatMap((found) => (found ? use(found.name) : Effect.fail(new Error("This MCP server is no longer connected.")))),
        )
      // codepuppy(#2000 F9): before its first start, a waiting server's tools are the remembered or declared ones.
      const knownTools = (entry: ServerEntry) => entry.connection.tools ?? (entry.declared as ReadonlyArray<McpClient.Tool> | undefined)
      const listedTool = (entry: ServerEntry, name: string) => knownTools(entry)?.find((tool) => tool.name === name)
      const uiMeta = (meta: unknown) =>
        isRecord(meta) && isRecord(meta["ui"]) ? (meta["ui"] as { resourceUri?: unknown; visibility?: unknown; csp?: unknown }) : undefined
      // codepuppy(#1886) ── §4.5 `ui/update-model-context`: each view's latest context, per session. It is untrusted data for
      // the session's next user turn only: recorded as background context when that turn is enqueued, never as an
      // instruction and never starting a turn by itself.
      const viewContexts = new Map<string, Map<string, McpAppModelContext>>()
      yield* bus.subscribe(SessionEvent.InboxEnqueued).pipe(
        Stream.runForEach((event) => {
          const views = event.data.item.type === "user" ? viewContexts.get(event.data.sessionID) : undefined
          if (!views) return Effect.void
          viewContexts.delete(event.data.sessionID)
          return bus
            .publish(SessionEvent.Synthetic, {
              sessionID: event.data.sessionID,
              text: McpTasks.appContextText([...views.values()]),
              description: "MCP App view context",
              metadata: { codepuppyMcpAppContext: { viewIds: [...views.keys()] } },
            })
            .pipe(Effect.ignore)
        }),
        Effect.forkScoped({ startImmediately: true }),
      )
      const authorizeApp = (input: Parameters<NonNullable<typeof permission>["assert"]>[0]) =>
        permission ? permission.assert(input).pipe(Effect.mapError(() => new McpAppDeniedError())) : Effect.fail(new McpAppDeniedError())
      serverClosed = (entry) =>
        skillServerKey(entry).pipe(
          Effect.map((serverKey) => emitMcpRuntimeEvent({ type: "mcp.server.closed", directory: location.directory, serverKey })),
          Effect.ignore,
        )
      // codepuppy ── end
      const unpublishRuntime = publishMcpRuntime({
        directory: location.directory,
        tasks: {
          list: (sessionID) => tasks.list({ sessionID }).then((items) => items.map(McpTasks.viewOf)),
          cancel: (owner) => tasks.cancel(owner),
        },
        apps: {
          toolView: (server, tool) =>
            runPromise(
              Effect.gen(function* () {
                const entry = entries.get(ServerName.make(server))
                const resourceUri = entry && uiMeta(listedTool(entry, tool)?._meta)?.resourceUri
                if (!entry || typeof resourceUri !== "string" || !resourceUri.startsWith("ui://")) return undefined
                return { serverKey: yield* skillServerKey(entry), resourceUri: resourceUri as `ui://${string}` }
              }),
            ),
          toolIcons: (server) => {
            const icons: Record<string, readonly unknown[]> = {}
            const entry = entries.get(ServerName.make(server))
            for (const tool of (entry && knownTools(entry)) ?? []) if (tool.icons?.length) icons[tool.name] = tool.icons // codepuppy(#2000 F9)
            return Promise.resolve(icons)
          },
          resource: (serverKey, uri) =>
            runPromise(
              keyed(serverKey, (name) =>
                Effect.gen(function* () {
                  const target = yield* connected(name)
                  if (!target.client) return undefined
                  const client = target.client
                  const result = yield* target.entry.connection.recovering(client, (connection) => connection.readResource({ uri }))
                  const part = result?.contents.find((item) => item.uri === uri)
                  if (!part || part.mimeType !== "text/html;profile=mcp-app") return undefined
                  const listed = yield* target.entry.connection.catalog(client).pipe(Effect.orElseSucceed(() => undefined))
                  const resource = listed?.resources.find((item) => item.uri === uri)
                  const title = resource?.title ?? resource?.name
                  const csp = uiMeta(part._meta)?.csp
                  const read: McpUiResourceRead = {
                    html: new TextDecoder().decode(McpSkills.contentBytes(part).bytes),
                    serverName: name,
                    ...(title ? { title } : {}),
                    ...(isRecord(csp) ? { csp } : {}),
                  }
                  return read
                }),
              ),
            ),
          toolVisibility: (serverKey, name) =>
            runPromise(
              serverByKey(serverKey).pipe(
                Effect.map((found) => {
                  const tool = found && listedTool(found.entry, name)
                  if (!tool) return undefined
                  const visibility = uiMeta(tool._meta)?.visibility
                  // Absent means both, per the Apps specification.
                  if (!Array.isArray(visibility)) return ["model", "app"] as const
                  return visibility.filter((item): item is "model" | "app" => item === "model" || item === "app")
                }),
              ),
            ),
          // §4.5: an App call is bound to its view's server and goes through the same permission path as the model's call
          // of that tool, in the view's session; a denial never reaches the server.
          callTool: (owner, name, args, signal) => {
            // codepuppy(#1775) ── DESIGN-v033-plugins-preview-office §4.8: the App call carries its view's session and a trusted
            // preparation of its own; there is no Tool.Context to report progress to, and cancellation is the bridge's signal.
            const appCallID = ToolSchema.CallID.make("mcp-app:" + owner.toolCallID + ":" + randomUUID())
            return runPromise(
              keyed(owner.serverKey, (server) =>
                authorizeApp({
                  sessionID: owner.sessionID as Session.ID,
                  action: effectiveName({ name, options: { namespace: normalizedName({ name: server }) } }),
                  resources: ["*"],
                  save: ["*"],
                  metadata: { input: args, codepuppyMcpApp: { toolCallID: owner.toolCallID } },
                }).pipe(
                  Effect.andThen(
                    service.callTool({ server, name, args, sessionID: owner.sessionID as Session.ID }, undefined, { callID: appCallID, report: async () => {} }),
                  ),
                ),
              ),
              { signal },
            )
          },
          readResource: (serverKey, uri, signal) =>
            runPromise(
              keyed(serverKey, (server) =>
                service.readResource({ server, uri }).pipe(
                  Effect.map((content) => ({
                    contents: (content?.contents ?? []).map((part) =>
                      part.type === "text"
                        ? { uri: part.uri, text: part.text, ...(part.mimeType ? { mimeType: part.mimeType } : {}) }
                        : { uri: part.uri, blob: part.blob, ...(part.mimeType ? { mimeType: part.mimeType } : {}) },
                    ),
                  })),
                ),
              ),
              { signal },
            ),
        },
        // §4.5: the latest context of each view replaces the earlier one and is consumed by the session's next user turn.
        modelContext: (owner, context) => {
          const views = viewContexts.get(owner.sessionID) ?? new Map<string, McpAppModelContext>()
          if (context) views.set(owner.viewId, context)
          else views.delete(owner.viewId)
          if (views.size) viewContexts.set(owner.sessionID, views)
          else viewContexts.delete(owner.sessionID)
          return Promise.resolve()
        },
        skills: {
          readRoot: (ref) =>
            ref.scope.kind !== "project" || ref.scope.projectKey !== location.project.canonical
              ? Promise.resolve(undefined)
              : runPromise(
                  keyed(ref.serverKey, (name) =>
                    Effect.gen(function* () {
                      const target = yield* connected(name)
                      if (!target.client) return undefined
                      const result = yield* target.entry.connection.recovering(target.client, (connection) =>
                        connection.readResource({ uri: ref.uri, refresh: true }),
                      )
                      const part = result?.contents.find((item) => item.uri === ref.uri)
                      return part && McpSkills.contentBytes(part).bytes
                    }),
                  ),
                ),
        },
      })
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          unpublishRuntime()
          viewContexts.clear()
          // §5.3: a disposed Location closes every App view bound to it.
          emitMcpRuntimeEvent({ type: "mcp.location.closed", directory: location.directory })
        }),
      )
      // codepuppy ── end
      return service
    }),
  )

function toResourceContent(server: ServerName, uri: string, result: McpClient.ReadResourceResult) {
  return ResourceContent.make({
    server,
    uri,
    contents: result.contents.map((part) =>
      "text" in part
        ? { type: "text", uri: part.uri, text: part.text, mimeType: part.mimeType }
        : { type: "blob", uri: part.uri, blob: part.blob, mimeType: part.mimeType },
    ),
  })
}

function mergeCatalogs(catalogs: ReadonlyArray<ResourceCatalog>) {
  return ResourceCatalog.make({
    resources: catalogs
      .flatMap((catalog) => catalog.resources)
      .toSorted(
        (a, b) => a.server.localeCompare(b.server) || a.name.localeCompare(b.name) || a.uri.localeCompare(b.uri),
      ),
    templates: catalogs
      .flatMap((catalog) => catalog.templates)
      .toSorted(
        (a, b) =>
          a.server.localeCompare(b.server) ||
          a.name.localeCompare(b.name) ||
          a.uriTemplate.localeCompare(b.uriTemplate),
      ),
  })
}

export function configured(options?: Options) {
  return makeLocationNode({
    service: Service,
    layer: layer(options),
    deps: [
      Location.node,
      Environment.node,
      Bus.node,
      Form.node,
      Integration.node,
      Credential.node,
      httpFetch,
      McpPool.node,
      Skill.node, // codepuppy(#1885): remote skills bind into the skill registry
      Global.node, // codepuppy(#1885): background task records live under the engine state dir
      Permission.node, // codepuppy(#1886): App tools/call reuses the MCP permission path
    ],
  })
}

export const node = configured()

/** codepuppy(#1886): the permission path refused an App's tools/call; nothing was sent to the server. */
class McpAppDeniedError extends Error {
  constructor() {
    super("denied")
  }
}

// Schema `optional` strips undefined-valued properties on encode, so fields can assign
// optional properties directly instead of conditionally spreading them.
function toElicitationField(key: string, property: ElicitationProperty, required: boolean): Form.Field {
  // Some servers emit machine titles like "string with format email"; prefer description/key over those.
  const machineTitle = /^(boolean|string|number|integer|array|object)(\s+with\b.*|\s+in\b.*)?$/i
  const title =
    property.title && !machineTitle.test(property.title.trim()) ? property.title : (property.description ?? key)
  const base = {
    key,
    title,
    description: property.description === title ? undefined : property.description,
    required: required || undefined,
  }
  switch (property.type) {
    case "boolean":
      return { ...base, type: "boolean", default: property.default }
    case "number":
    case "integer":
      return {
        ...base,
        type: property.type,
        minimum: property.minimum,
        maximum: property.maximum,
        default: property.default,
      }
    case "array":
      return {
        ...base,
        type: "multiselect",
        options:
          "anyOf" in property.items
            ? property.items.anyOf.map((option) => ({ value: option.const, label: option.title }))
            : property.items.enum.map((value) => ({ value, label: value })),
        custom: false,
        minItems: property.minItems,
        maxItems: property.maxItems,
        default: property.default,
      }
    case "string": {
      const options =
        "oneOf" in property
          ? property.oneOf.map((option) => ({ value: option.const, label: option.title }))
          : "enum" in property
            ? property.enum.map((value, index) => ({
                value,
                label: ("enumNames" in property ? property.enumNames?.[index] : undefined) ?? value,
              }))
            : undefined
      return {
        ...base,
        type: "string",
        format: "format" in property ? property.format : undefined,
        minLength: "minLength" in property ? property.minLength : undefined,
        maxLength: "maxLength" in property ? property.maxLength : undefined,
        pattern: property.pattern,
        default: property.default,
        options,
        custom: options ? false : undefined,
      }
    }
  }
}

type ElicitationProperty = McpClient.ElicitationFormParams["requestedSchema"]["properties"][string]

// codepuppy(I-01): a cancel that tells the server why it was not answered is the user's explicit refusal (MCP `decline`);
// a bare cancel is a dismissal or a server that gave up (MCP `cancel`).
function unanswered(state: Form.TerminalState): "decline" | "cancel" {
  return state.status === "cancelled" && state.message !== undefined ? "decline" : "cancel"
}
