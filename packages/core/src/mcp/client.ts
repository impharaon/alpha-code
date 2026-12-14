import { withCallProgress } from "./codepuppy-video-progress.js" // codepuppy(#1775, I-02)
import type { ToolCallProgress } from "@opencode/schema/codepuppy-video-progress"
import {
  connectorLaunchHost,
  isConnectorLaunchFailure,
  type ManagedFirstPartyBinding,
  type DeclaredFirstParty,
  type PinnedFilesCallPreparation,
  type PreparedLaunch,
} from "@opencode/util/codepuppy-connector-launch"
import { registerPinnedFilesHandler } from "./codepuppy-pinned-files.js"
export * as McpClient from "./client.js"

import { readCodePuppyCredential } from "@opencode/util/codepuppy-credentials" // codepuppy(#1562, I-20)
import { pathToFileURL } from "node:url"
import {
  CLIENT_CAPABILITIES_META_KEY,
  Client,
  ProtocolError,
  SdkError,
  SdkErrorCode,
  SdkHttpError,
  StreamableHTTPClientTransport,
  SSEClientTransport, // codepuppy(#1776, S-12)
  UnauthorizedError,
  UnsupportedProtocolVersionError,
  type CallToolRequestOptions,
  type CallToolResult as SdkCallToolResult,
  type ClientOptions,
  type CompleteResult,
  type ElicitRequestURLParams,
  type ElicitResult,
  type GetPromptResult,
  type Implementation,
  type OAuthClientProvider,
  type Prompt,
  type PromptReference,
  type ReadResourceResult,
  type Request,
  type RequestMethod,
  type RequestOptions,
  type Resource,
  type ResourceTemplateReference,
  type ResourceTemplateType,
  type ResultTypeMap,
  type StandardSchemaV1,
  type Transport,
  type VersionNegotiationOptions,
} from "@modelcontextprotocol/client"
import { Cause, Clock, Duration, Effect, Exit, PlatformError, Schedule, Schema } from "effect"
import {
  CompleteRequestParamsSchema,
  CompleteResultSchema,
  ElicitRequestFormParamsSchema,
  ElicitRequestURLParamsSchema,
  ElicitResultSchema,
  PrimitiveSchemaDefinitionSchema,
} from "@modelcontextprotocol/core"
import z from "zod"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Environment } from "../environment/index.js"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import type { Session } from "@opencode/schema/session"
import { isRecord } from "@opencode/util/record"
import { McpResources } from "./resources.js"
import { McpSkills } from "./skills.js"
import { McpTasks } from "./tasks.js"
import { McpStdio } from "./stdio.js"
import { McpSocketClient } from "./socket-client.js"
import { classifyStartFailure } from "./codepuppy-startup.js" // codepuppy(#1563)
import { isCodepuppyFailureCode, parseFailureCode, withFailureCode, EGRESS_DIAL_FAILURE_STATUS, PLUGIN_MCP_SERVICE_UNAVAILABLE } from "@opencode/schema/codepuppy-net-failure" // codepuppy(#1564)
import { governedCredentialFetch, isGovernedMcpEntry } from "@opencode/plugin/alpha-cloud-authority" // codepuppy(#1562)
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap" // codepuppy(#1562, #1698)

const DEFAULT_STARTUP_TIMEOUT = 30_000
const DEFAULT_CATALOG_TIMEOUT = 30_000
const DEFAULT_EXECUTION_TIMEOUT = 12 * 60 * 60 * 1_000 // 12 hours
const ATTACHED_EXECUTION_TIMEOUT = 10 * 60 * 1_000 // 10 minutes
const TERMINATE_TIMEOUT = 1_000
// SEP-2243 HeaderMismatch; the SDK does not export the constant.
const HEADER_MISMATCH = -32020
const toError = (error: unknown) => (error instanceof Error ? error : new Error(String(error)))

// HTTP statuses and network error codes live on error properties and are lost once flattened to a message.
const describe = (error: unknown) => {
  if (!(error instanceof Error)) return String(error)
  const detail =
    error instanceof SdkHttpError
      ? `HTTP ${error.status}`
      : !(error instanceof SdkError) && "code" in error && typeof error.code === "string"
        ? error.code
        : undefined
  return detail && !error.message.includes(detail) ? `${error.message} (${detail})` : error.message
}

// codepuppy(#1645) ── what logs and a failed status may say about a failure (v1 kept the typed code only): an HTTP
// failure is its status, a local server that exited is its exit, never the remote body or the server's stderr tail
// (packages/core/src/mcp/stdio.ts appends it). Errors the client wrapped keep the SDK error as their cause.
const STDIO_EXIT = /^MCP server process exited(?: with code -?\d+)?/
function pluginProxyDialFailure(error: unknown) {
  if (!(error instanceof SdkHttpError) || error.status !== EGRESS_DIAL_FAILURE_STATUS.tcp || typeof error.data.text !== "string") return
  const failure = parseFailureCode(error.data.text)
  if (failure?.code === "tcp" && failure.text.startsWith(PLUGIN_MCP_SERVICE_UNAVAILABLE + ": ")) return { code: failure.code, text: PLUGIN_MCP_SERVICE_UNAVAILABLE }
}

export function safeDescription(error: unknown): string {
  const source =
    error instanceof Error && !(error instanceof SdkError) && !(error instanceof SdkHttpError) && error.cause instanceof Error
      ? error.cause
      : error
  const proxyFailure = pluginProxyDialFailure(source)
  if (proxyFailure) return proxyFailure.text
  if (source instanceof SdkHttpError) return `HTTP ${source.status}`
  const exit = source instanceof Error ? STDIO_EXIT.exec(source.message) : null
  if (exit) return exit[0]
  return describe(source)
}
// codepuppy(#1645) ── end

// Overloaded or restarting servers and dropped connections usually recover within a second.
// Fetch reports network failures as a TypeError carrying a system error code.
// 501 means the server will never support the request.
const isTransient = (error: unknown) =>
  error instanceof SdkHttpError
    ? error.status === 408 || error.status === 429 || (error.status >= 500 && error.status !== 501)
    : error instanceof TypeError && "code" in error

export type { CompleteResult, GetPromptResult, Prompt, PromptReference, ReadResourceResult, Resource, ResourceTemplateReference }
export type ResourceTemplate = ResourceTemplateType
export type CompletionRef = PromptReference | ResourceTemplateReference
export interface CompletionInput {
  readonly ref: CompletionRef
  readonly argument: { readonly name: string; readonly value: string }
  readonly context?: { readonly arguments?: Record<string, string> }
}
export type ResourceSubscriptionHandle = McpResources.ResourceSubscriptionHandle
export type ResourceSubscriptionBatch = McpResources.ResourceSubscriptionBatch

/** A listed tool, keeping the server's fields, each only when it has the right type. `icons` stay raw: only the desktop
 * host's safe-icon entry (resolveMcpIcons, design §4.6) ever turns them into something displayable. */
export interface Tool {
  readonly name: string
  readonly title?: string
  readonly description?: string
  readonly inputSchema: {
    readonly type: "object"
    readonly properties?: Record<string, unknown>
    readonly required?: string[]
    readonly [key: string]: unknown
  }
  readonly outputSchema?: Record<string, unknown>
  readonly annotations?: Record<string, unknown>
  readonly execution?: Record<string, unknown>
  readonly _meta?: Record<string, unknown>
  readonly icons?: readonly unknown[] // codepuppy(#1886)
}

export class NeedsAuthError extends Schema.TaggedError<NeedsAuthError>()("MCP.NeedsAuthError", {
  server: Schema.String,
  message: Schema.String,
}) {}

export class ConnectError extends Schema.TaggedError<ConnectError>()("MCP.ConnectError", {
  server: Schema.String,
  message: Schema.String,
  /** The server was reached but refused or broke the handshake, so different connect options might succeed. */
  answered: Schema.optional(Schema.Boolean),
  // codepuppy(#1563): the named cause (codepuppy-startup.ts) and whether a background reconnect may change it.
  code: Schema.optional(Schema.declare(isCodepuppyFailureCode)),
  reconnect: Schema.optional(Schema.Boolean),
  failure: Schema.optional(Schema.declare(isConnectorLaunchFailure)),
}) {}

/** A legacy Streamable HTTP server no longer recognizes this connection's session; the lifecycle reconnects. */
export class SessionExpiredError extends Schema.TaggedError<SessionExpiredError>()("MCP.SessionExpiredError", {
  server: Schema.String,
}) {
  override get message() {
    return `MCP server session expired: ${this.server}`
  }
}

export type CallToolContent =
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "media"; readonly data: string; readonly mimeType: string; readonly uri?: string }

export interface CallToolResult {
  readonly isError: boolean
  readonly structured?: unknown
  readonly content: ReadonlyArray<CallToolContent>
  /** codepuppy(#1885): the server took the call as a background task (`resultType:"task"`); content is empty. */
  readonly task?: McpTasks.TaskHead
}

// codepuppy(I-01): the SDK's standard string schema strips JSON Schema pattern. Its custom-handler seam preserves
// that constraint while retaining every standard field and the SDK's mode/result validation.
const elicitationFormParams = ElicitRequestFormParamsSchema.extend({
  requestedSchema: ElicitRequestFormParamsSchema.shape.requestedSchema.extend({
    properties: z.record(z.string(), PrimitiveSchemaDefinitionSchema.and(z.object({ pattern: z.string().optional() }))),
  }),
})
// The SDK's era validation requires elicitationId on legacy requests; the modern protocol removed it.
const elicitationParams = z.union([elicitationFormParams, ElicitRequestURLParamsSchema.partial({ elicitationId: true }).extend({
  url: z.url({ protocol: /^https?$/ }),
})])
export type ElicitationFormParams = z.infer<typeof elicitationFormParams>
export type ElicitationParams = z.infer<typeof elicitationParams>
/** codepuppy(#1885): a task's `input_required` elicitation goes through the same parameter checks as a live request. */
export const parseElicitationParams = (value: unknown) => elicitationParams.safeParse(value)
export type ElicitationResult = ElicitResult
export type ElicitationOwner = { readonly sessionID: Session.ID } | { readonly ambiguous: true }

export interface ElicitationHandler {
  readonly create: (input: {
    readonly server: string
    readonly params: ElicitationParams
    readonly signal: AbortSignal
    readonly owner?: ElicitationOwner
  }) => Effect.Effect<ElicitationResult, Error>
  /**
   * Legacy era only: the server announces that a URL-mode elicitation finished out of band. Removed in
   * 2026-07-28, where the client learns the outcome by retrying, but legacy servers still send it and
   * it lets the form settle without the user re-running the tool.
   */
  readonly complete: (input: {
    readonly server: string
    readonly elicitationID: ElicitRequestURLParams["elicitationId"]
    readonly owner?: ElicitationOwner
  }) => Effect.Effect<void>
}

/** For a request that can come back asking for input: tool calls, prompts and resource reads. */
export interface PerRequest {
  readonly preparation?: PinnedFilesCallPreparation
  readonly sessionID?: Session.ID
  /**
   * Answers the elicitations this request causes instead of the connection's handler, for a connection
   * that serves several callers. 2026-07-28 only.
   */
  readonly elicitation?: ElicitationHandler["create"]
}

/** Handle over a connected MCP server that keeps the SDK `Client` out of the rest of core. */
export interface Connection {
  /** True when the connection negotiated revision 2026-07-28 or later; false is the initialize handshake. */
  readonly modern: boolean
  /** The protocol revision the connection negotiated, such as "2025-11-25". */
  readonly protocolVersion: string | undefined
  /** Display title from `serverInfo.title`, when the server provides one. */
  readonly title: string | undefined
  readonly instructions: string | undefined
  readonly supportsCompletions: boolean
  readonly supportsResourceSubscriptions: boolean
  /** codepuppy(#1885): the server negotiated Skills over MCP on a modern connection. */
  readonly supportsSkills: boolean
  /** One `skills/list` page; metadata and manifests only, never skill bodies. */
  readonly listSkills: (input: { readonly cursor?: string }) => Effect.Effect<McpSkills.ListSkillsResult, Error>
  readonly getSkill: (input: { readonly uri: string }) => Effect.Effect<McpSkills.GetSkillResult, Error>
  /** codepuppy(#1885): the server negotiated MCP Tasks on a modern connection. */
  readonly supportsTasks: boolean
  readonly tasks: McpTasks.TaskWire
  readonly tools: () => Effect.Effect<Tool[], Error>
  readonly prompts: () => Effect.Effect<Prompt[], Error>
  readonly resources: () => Effect.Effect<Resource[], Error>
  readonly resourceTemplates: () => Effect.Effect<ResourceTemplateType[], Error>
  /** Resolves to undefined when the server does not advertise resources. */
  readonly readResource: (
    input: { readonly uri: string; readonly refresh?: boolean } & PerRequest,
  ) => Effect.Effect<ReadResourceResult | undefined, Error>
  /** Resolves to undefined when the server does not advertise completions. */
  readonly complete: (
    input: CompletionInput,
    signal?: AbortSignal,
  ) => Effect.Effect<CompleteResult | undefined, Error>
  readonly subscribeResource: (
    input: { readonly uri: string },
    signal?: AbortSignal,
  ) => Effect.Effect<ResourceSubscriptionHandle, Error>
  readonly subscribeResources: (
    input: { readonly uris: ReadonlyArray<string> },
    signal?: AbortSignal,
  ) => Effect.Effect<ResourceSubscriptionBatch, Error>
  readonly prompt: (
    input: {
      readonly name: string
      readonly args?: Record<string, string>
    } & PerRequest,
  ) => Effect.Effect<GetPromptResult, Error>
  readonly callTool: (
    input: {
      readonly name: string
      readonly args?: Record<string, unknown>
      readonly sessionID?: Session.ID
    } & PerRequest,
    progress?: (update: ToolCallProgress) => Promise<void>, // codepuppy(#1775, I-02): callback is not request data
  ) => Effect.Effect<CallToolResult, Error>
  readonly onClose: (callback: (reason: string) => void) => void
  readonly onSessionExpired: (callback: () => void) => void
  readonly onToolsChanged: (callback: () => void) => void
  readonly onPromptsChanged: (callback: () => void) => void
  readonly onResourcesChanged: (callback: () => void) => void
  readonly onResourceUpdated: (callback: (uri: string) => void) => () => void
  readonly onResourceSubscriptionReopened: (callback: (uris: ReadonlyArray<string>) => void) => () => void
}

/** An MCP server reached over a transport someone else already opened, such as a client socket. */
export interface Attached {
  readonly type: "attached"
  readonly transport: Transport
}

export interface ConnectOptions {
  readonly server: string
  readonly config: typeof ConfigMCP.Server.Type | Attached
  /** Resolves a relative stdio `cwd` and is the default one, and is the root `roots/list` answers with. */
  readonly directory: string
  /** Remote only. A provider with no stored token and a no-op redirect ends in UnauthorizedError → needs_auth. */
  readonly authProvider?: OAuthClientProvider
  readonly elicitation?: ElicitationHandler
  readonly clientInfo?: Implementation
  /** False declares no roots and leaves `roots/list` unanswered, for a connection no one directory owns. */
  readonly roots?: boolean
  /** Constructed from the protected declaration before inherited environment/cwd are applied. */
  readonly managedFirstParty?: { binding: ManagedFirstPartyBinding; declaration: DeclaredFirstParty }
  /** Host-private result of package preparation, completed before connection startup begins. */
  readonly prepared?: PreparedLaunch
  /** codepuppy(DESIGN-connector-local-reach §4.4): a native command's one-launch reach grant, over its configured environment. */
  readonly grantEnvironment?: Readonly<Record<string, string>>
}

/**
 * Connects an MCP server; closing the calling scope tears down the transport and any spawned process.
 * A stdio server is spawned through the location's `Environment`, so it runs wherever the location's
 * shell commands run rather than always on the host.
 */
export const connect = Effect.fnUntraced(function* (options: ConnectOptions) {
  const server = options.server
  const config = options.config
  const elicitation = options.elicitation
  // The SDK takes list-changed handlers at construction, but consumers register after connect. On a
  // modern connection the SDK opens the subscriptions/listen stream behind these itself.
  const timeout: (typeof ConfigMCP.Server.Type)["timeout"] =
    config.type === "attached" ? { execution: ATTACHED_EXECUTION_TIMEOUT } : config.timeout
  // Attached clients run ordinary SDK servers over the initialize handshake.
  const protocol = config.type === "attached" ? "legacy" : config.protocol
  const changed = { tools: () => {}, prompts: () => {}, resources: () => {} }
  const resourceUpdated = new WeakMap<Client, Set<(uri: string) => void>>()
  const pinnedClients = new WeakMap<Client, ReturnType<typeof registerPinnedFilesHandler>>()
  const listChanged = (key: keyof typeof changed) => ({
    autoRefresh: false,
    debounceMs: 0,
    onChanged: () => changed[key](),
  })

  // Requests that bring their own elicitation handler, keyed by the signal each passes to the SDK.
  const callers = new WeakMap<AbortSignal, PerRequest>()
  const inFlight = new Set<PerRequest>()
  const awaitingElicitation = new Set<PerRequest>()
  const parked = new Set<{ request: PerRequest }>()
  // Legacy reverse requests carry no call ID. Keep only one unparked session on the wire;
  // calls from that session remain parallel, and an open form gives the lease back.
  const activeLegacy = new Set<PerRequest>()
  const waitingLegacy = new Set<{ request: PerRequest; resume: () => void; cancel: (error: Error) => void }>()
  const wakeLegacy = () => {
    if (activeLegacy.size) return
    const sessionID = waitingLegacy.values().next().value?.request.sessionID
    for (const entry of waitingLegacy) if (entry.request.sessionID === sessionID) entry.resume()
  }
  const leaveLegacy = (request: PerRequest) => {
    if (activeLegacy.delete(request)) wakeLegacy()
  }
  const legacySessionGate = (request: PerRequest, signal: AbortSignal) => new Promise<void>((resolve, reject) => {
    if (signal.aborted) { reject(toAbortError(signal)); return }
    const abort = () => entry.cancel(toAbortError(signal))
    const entry = { request, resume: () => {
      signal.removeEventListener("abort", abort)
      waitingLegacy.delete(entry)
      activeLegacy.add(entry.request)
      resolve()
    }, cancel: (error: Error) => {
      signal.removeEventListener("abort", abort)
      waitingLegacy.delete(entry)
      reject(error)
      wakeLegacy()
    } }
    signal.addEventListener("abort", abort, { once: true })
    if (!activeLegacy.size || [...activeLegacy].every(call => call.sessionID === request.sessionID)) entry.resume()
    else waitingLegacy.add(entry)
  })
  const releaseRequest = (request: PerRequest) => {
    inFlight.delete(request)
    // Several calls of one session can park in a different order than they were sent.
    // Transfer a parked slot if its representative call finishes before its form does.
    const parking = [...parked].find(entry => entry.request === request)
    awaitingElicitation.delete(request)
    const replacement = parking && [...inFlight].find(call => call.sessionID === request.sessionID && !awaitingElicitation.has(call))
    if (parking && replacement) {
      parking.request = replacement
      awaitingElicitation.add(replacement)
      if (activeLegacy.delete(request)) activeLegacy.add(replacement)
      else leaveLegacy(replacement)
    }
    for (const entry of waitingLegacy) {
      if (entry.request !== request) continue
      if (replacement) entry.request = replacement
      else entry.cancel(new Error("MCP request finished"))
    }
    leaveLegacy(request)
  }
  const urlOwners = new Map<string, ElicitationOwner | undefined>()
  const claim = (signal: AbortSignal, input: PerRequest) => {
    callers.set(signal, input)
    return signal
  }

  // The SDK fails pending requests with a bare "Connection closed"; the transport error before it says why.
  let lastError: string | undefined
  const explain = (error: unknown) =>
    error instanceof SdkError && error.code === SdkErrorCode.ConnectionClosed && lastError
      ? `${describe(error)}: ${lastError}`
      : describe(error)
  // codepuppy(#1645): the same, for what reaches a log or the failed status (lastError is already body-free).
  const safeExplain = (error: unknown) =>
    error instanceof SdkError && error.code === SdkErrorCode.ConnectionClosed && lastError
      ? `${describe(error)}: ${lastError}`
      : safeDescription(error)

  // Two more attempts, 250 ms and 1 s later, while the failure is transient and the deadline has not passed.
  const retrying = <A, E, R>(what: string, effect: Effect.Effect<A, E, R>, deadline = Infinity) =>
    Effect.retry(
      effect,
      Schedule.max([Schedule.exponential("250 millis", 4), Schedule.recurs(2)]).pipe(
        Schedule.setInputType<E>(),
        Schedule.while(({ input, now, duration }) =>
          !isTransient(input) || now + Duration.toMillis(duration) >= deadline
            ? Effect.succeed(false)
            : Effect.logWarning(`retrying ${what}`, { server, error: safeDescription(input) }).pipe(Effect.as(true)), // codepuppy(#1645)
        ),
      ),
    )

  const initialize = Effect.fnUntraced(function* (transport: Transport) {
    // SDK callbacks run outside any fiber. They must run with this context so events they publish keep
    // the server's Location; clients drop unlocated `form.created` events and elicitations then hang.
    const context = yield* Effect.context()
    const runFork = Effect.runForkWith(context)
    const runPromise = Effect.runPromiseWith(context)
    // §4.10 I-03 retirement: modern connections never advertise or handle roots, sampling, or logging.
    // Single-URI roots/list is retained strictly on legacy non-shared fallback (injected only on `initialize`).
    const legacyRootsDirectory =
      options.roots !== false && (protocol === undefined || protocol === "legacy" || protocol === "auto")
        ? options.directory
        : undefined
    const client = new McpEraClient(
      // codepuppy(#1994): a hosted engine introduces itself to MCP servers as Code Puppy.
      options.clientInfo ?? { name: tryCodePuppyBootstrap() ? "Code Puppy" : "opencode", version: "unknown" },
      {
        capabilities: {
          ...(options.managedFirstParty?.declaration.recipe?.length ? { experimental: { "codepuppy/pinned-files": {} } } : {}),
          ...(elicitation ? { elicitation: { form: {}, url: {} } } : {}),
          // codepuppy(#1885): Skills over MCP is a modern-era extension; legacy `initialize` drops it below.
          extensions: { [McpSkills.EXTENSION]: {}, [McpTasks.EXTENSION]: {} },
        },
        versionNegotiation: negotiation(protocol),
        listChanged: {
          tools: listChanged("tools"),
          prompts: listChanged("prompts"),
          resources: listChanged("resources"),
        },
      },
      legacyRootsDirectory,
    )
    const updatedListeners = new Set<(uri: string) => void>()
    resourceUpdated.set(client, updatedListeners)
    client.setNotificationHandler("notifications/resources/updated", (notification) => {
      for (const listener of updatedListeners) listener(notification.params.uri)
    })
    if (options.managedFirstParty?.declaration.recipe?.length) {
      const pinned = registerPinnedFilesHandler(client, options.managedFirstParty, (input, signal, progress) => connectorLaunchHost().prepareFiles(input, signal, progress))
      pinnedClients.set(client, pinned)
      yield* Effect.addFinalizer(() => Effect.sync(() => pinned.close()))
    }
    // Background work such as the standalone SSE stream reports failures only here; aborts come from close.
    client.onerror = (error) => {
      if (error.name === "AbortError") return
      lastError = safeDescription(error) // codepuppy(#1645)
      runFork(Effect.logWarning("mcp transport error", { server, error: lastError }))
    }
    if (elicitation) {
      // A 2026-07-28 server asks for input in the result of the request that needs it. Our SDK patch puts
      // that request's options on the context (`mcpReq.origin`, see patches/@modelcontextprotocol%2Fclient),
      // so its signal finds the handler it brought. Anything else goes to the connection's handler.
      client.setRequestHandler("elicitation/create", { params: elicitationParams, result: ElicitResultSchema }, (params, ctx) => {
        const origin = (ctx.mcpReq as { readonly origin?: { readonly options?: { readonly signal?: AbortSignal } } })
          .origin?.options?.signal
        const caller = origin ? callers.get(origin) : undefined
        const unparked = [...inFlight].filter(call => !awaitingElicitation.has(call))
        const candidates = unparked.length ? unparked : [...inFlight]
        const sessions = new Set(candidates.map(call => call.sessionID))
        const owner: ElicitationOwner | undefined = caller?.sessionID
          ? { sessionID: caller.sessionID }
          : sessions.size > 1 && !sessions.has(undefined)
            ? { ambiguous: true }
            : sessions.size === 1 && !sessions.has(undefined) ? { sessionID: [...sessions][0]! } : undefined
        const owned = caller ?? (sessions.size === 1 && !sessions.has(undefined) ? candidates[0] : undefined)
        const parking = client.getProtocolEra() !== "modern" && owned ? { request: owned } : undefined
        if (parking) {
          parked.add(parking)
          awaitingElicitation.add(parking.request)
          leaveLegacy(parking.request)
        }
        const id = params.mode === "url" ? params.elicitationId : undefined
        if (id !== undefined) urlOwners.set(id, owner)
        const create = caller?.elicitation ?? elicitation.create
        return runPromise(Effect.gen(function* () {
          const result = yield* Effect.exit(create({ server, params, signal: ctx.mcpReq.signal, owner }))
          // Returning the reverse response resumes server execution, which may immediately ask again.
          if (parking && inFlight.has(parking.request) && !ctx.mcpReq.signal.aborted)
            yield* Effect.tryPromise({ try: () => legacySessionGate(parking.request, ctx.mcpReq.signal), catch: toError })
          if (Exit.isFailure(result)) return yield* Effect.failCause(result.cause)
          return result.value
        }).pipe(Effect.ensuring(Effect.sync(() => {
          if (parking) { parked.delete(parking); awaitingElicitation.delete(parking.request) }
          if (id !== undefined) urlOwners.delete(id)
        }))))
      })
      client.setNotificationHandler("notifications/elicitation/complete", (notification) =>
        runPromise(elicitation.complete({ server, elicitationID: notification.params.elicitationId, owner: urlOwners.get(notification.params.elicitationId) })),
      )
    }

    // The auto probe runs before Client owns the transport; retain a local process exit there too.
    if (config.type === "local") transport.onerror = client.onerror
    yield* Effect.tryPromise({
      try: (signal) => client.connect(transport, { timeout: timeout?.startup ?? DEFAULT_STARTUP_TIMEOUT, signal }),
      catch: (error) => error,
    }).pipe(Effect.onError(() => Effect.promise(() => transport.close()).pipe(Effect.ignore)))
    return client
  })

  // Legacy era only: the transport holds the Mcp-Session-Id the server minted, and the server answering
  // it with 404, or with the 400 a freshly restarted single-session server emits, means it no longer
  // knows this connection. Modern connections never carry a session id, so a modern 404 for an unknown
  // method is not mistaken for expiry. Other 400s pass through untouched.
  const session: { transport?: StreamableHTTPClientTransport | SSEClientTransport; expired?: () => void; reported: boolean } = {
    reported: false,
  }
  const failure = (error: unknown) => {
    // A tool call that relists first can fail with the list's already mapped expiry.
    if (error instanceof SessionExpiredError) return error
    // codepuppy(#1645): the SDK error stays the cause, so a failed listing is named with its HTTP status (startFailure).
    if (!(error instanceof SdkHttpError) || !(session.transport instanceof StreamableHTTPClientTransport) || session.transport.sessionId === undefined) return new Error(explain(error), { cause: error })
    const expired =
      error.status === 404 ||
      (error.status === 400 &&
        typeof error.data.text === "string" &&
        error.data.text.includes("Bad Request: Server not initialized"))
    if (!expired) return new Error(explain(error), { cause: error }) // codepuppy(#1645)
    if (!session.reported) {
      session.reported = true
      session.expired?.()
    }
    return new SessionExpiredError({ server })
  }

  const exit = yield* Effect.gen(function* () {
    if (config.type === "attached") return yield* initialize(config.transport)
    if (config.type === "local") {
      const prepared = options.prepared
      // codepuppy(DESIGN-connector-local-reach §4.4): main runs a container connector and proxies its stdio over this channel; the
      // two stdio accessors let the SDK's protocol probe treat it as stdio (same reason as stdio.ts).
      if (prepared?.runner === "container") {
        const channel = prepared.channel
        const socket = McpSocketClient.make({ send: (text) => channel.send(text), close: () => channel.close() })
        channel.onMessage((message) => socket.deliver(message))
        channel.onEnd(() => socket.ended())
        return yield* initialize(Object.assign(socket, { pid: null, stderr: null }))
      }
      const [command, ...args] = prepared?.command ?? config.command
      const environment = yield* Environment.Service
      const transport = yield* McpStdio.make({
        server,
        command,
        args,
        cwd: prepared?.cwd ?? McpStdio.resolveCwd(options.directory, config.cwd),
        environment: prepared?.environment ?? {
          ...(command === "opencode" ? { BUN_BE_BUN: "1" } : {}),
          ...config.environment,
          ...options.grantEnvironment,
        },
      }).pipe(
        // Stdio retains its upstream inherited-env behavior for native commands. A prepared
        // runner already has its complete controlled environment; do not resurrect removed controls.
        Effect.provideService(
          Environment.Service,
          prepared
            ? Environment.Service.of({
                ...environment,
                spawner: ChildProcessSpawner.make((child) =>
                  environment.spawner.spawn(
                    child._tag === "StandardCommand"
                      ? ChildProcess.make(child.command, child.args, { ...child.options, extendEnv: false })
                      : child,
                  ),
                ),
              })
            : environment,
        ),
      )
      return yield* initialize(transport)
    }
    const { McpOAuth } = yield* Effect.promise(() => import("./oauth.js"))
    const logged = yield* McpOAuth.loggedFetch({ server, directory: options.directory })
    // codepuppy(#1562, I-20) ── Code Puppy's governed cloud connector reads its credential on every request (v1 mcp/index.ts did the
    // same): the literal the config loader substituted is the old token after a hot renewal. I-20: the value comes from the in-process
    // credential table the main process hands over and re-pushes after a renewal, never from the file (DESIGN-stored-credentials-fence §4.4).
    // #1698: the governed definition comes from Code Puppy's published bootstrap document, not the process environment.
    const cloudMcp = tryCodePuppyBootstrap()?.cloudMcp
    const fetch = isGovernedMcpEntry(server, config, cloudMcp)
      ? governedCredentialFetch(cloudMcp, async (file) => readCodePuppyCredential(file), (input, init) => logged(input, init)) // codepuppy(I-20): the in-process table (DESIGN-stored-credentials-fence §4.4 C-b)
      : logged
    // codepuppy ── end
    // Servers that bundle their own Code Mode (Cloudflare and others) expose raw tools when asked
    // with ?codemode=false, which is what our Code Mode wants. The configured URL stays the OAuth identity.
    const url = new URL(config.url)
    const addedCodemode = config.transport !== "sse" && config.codemode !== false && !url.searchParams.has("codemode") && !rejectsUnknownQuery(url)
    if (addedCodemode) url.searchParams.set("codemode", "false")
    const open = Effect.fnUntraced(function* (url: URL) {
      // codepuppy(#1776, S-12): both SDK transports retain this instance's auth and fetch boundary.
      const transportOptions = { requestInit: config.headers ? { headers: config.headers } : undefined, authProvider: options.authProvider, fetch }
      session.transport = config.transport === "sse" ? new SSEClientTransport(url, transportOptions) : new StreamableHTTPClientTransport(url, transportOptions)
      return yield* initialize(session.transport)
    })

    // Every attempt opens a fresh transport; no retry starts once the startup timeout has passed.
    const deadline = (yield* Clock.currentTimeMillis) + (timeout?.startup ?? DEFAULT_STARTUP_TIMEOUT)
    return yield* retrying(
      "MCP connect",
      open(url).pipe(
        Effect.catch((error) => {
          if (!addedCodemode || !(error instanceof SdkHttpError) || (error.status !== 400 && error.status !== 404))
            return Effect.fail(error)
          // Servers that reject unknown query params get one retry at the configured URL.
          return open(new URL(config.url))
        }),
      ),
      deadline,
    )
  }).pipe(Effect.exit)
  if (Exit.isSuccess(exit)) {
    const client = exit.value
    const context = yield* Effect.context()
    const runFork = Effect.runForkWith(context)
    const catalog = { timeout: timeout?.catalog ?? DEFAULT_CATALOG_TIMEOUT }
    const modern = client.getProtocolEra() === "modern"
    const supportsCompletions = Boolean(client.getServerCapabilities()?.completions)
    const supportsResourceSubscriptions = client.getServerCapabilities()?.resources?.subscribe === true
    const supportsSkills = modern && isRecord(client.getServerCapabilities()?.extensions?.[McpSkills.EXTENSION])
    const supportsTasks = modern && isRecord(client.getServerCapabilities()?.extensions?.[McpTasks.EXTENSION])
    // The SDK transport derives the routing headers (Mcp-Method, and Mcp-Name from params.taskId with its own
    // encoding) from the request body for tasks/get, tasks/update and tasks/cancel; callers cannot set them.
    const taskRequest = <S extends z.ZodType>(method: string, params: Record<string, unknown> & { taskId: string }, schema: S, signal?: AbortSignal) =>
      client.request({ method, params }, schema, { ...catalog, ...(signal ? { signal } : {}) }).catch((error: unknown) => {
        // A refused credential is a login to recover, not a connection to wait out.
        if (error instanceof UnauthorizedError || (error instanceof SdkHttpError && (error.status === 401 || error.status === 403)))
          throw new McpTasks.TaskAuthError(`MCP server "${server}" needs authorization: ${error.message}`)
        throw error
      })
    const updatedListeners = resourceUpdated.get(client) ?? new Set<(uri: string) => void>()
    const reopenedListeners = new Set<(uris: ReadonlyArray<string>) => void>()
    const subscriptionChannel = McpResources.makeSubscriptionChannel({
      modern,
      supported: supportsResourceSubscriptions,
      timeoutMs: catalog.timeout,
      listen: (uris, listenOptions) =>
        client.listen(
          { resourceSubscriptions: [...uris] },
          { timeout: listenOptions.timeout, signal: listenOptions.signal },
        ),
      subscribeLegacy: (uri, subOptions) =>
        client
          .subscribeResource({ uri }, { timeout: subOptions.timeout, signal: subOptions.signal })
          .then(() => undefined),
      unsubscribeLegacy: (uri, subOptions) =>
        client.unsubscribeResource({ uri }, { timeout: subOptions.timeout }).then(() => undefined),
      onReopenRefresh: (uris) => {
        for (const listener of reopenedListeners) listener(uris)
      },
      onError: (error) => {
        runFork(Effect.logWarning("mcp resource subscription error", { server, error: safeDescription(error) }))
      },
    })
    yield* Effect.addFinalizer(() =>
      Effect.gen(function* () {
        // Close only aborts streams; the legacy session lives on until the server expires it unless
        // terminated explicitly. Terminate first: close aborts the signal the DELETE shares.
        const transport = session.transport
        // Termination failures are logged below; onerror would report them a second time.
        client.onerror = undefined
        yield* Effect.tryPromise(() => subscriptionChannel.closeAll()).pipe(Effect.ignore)
        if (transport instanceof StreamableHTTPClientTransport && transport.sessionId !== undefined && !session.reported)
          yield* Effect.tryPromise({ try: () => transport.terminateSession(), catch: toError }).pipe(
            Effect.timeoutOrElse({
              duration: TERMINATE_TIMEOUT,
              orElse: () => Effect.fail(new Error(`Timed out after ${TERMINATE_TIMEOUT}ms`)),
            }),
            Effect.tapError((error) =>
              Effect.logWarning("failed to terminate MCP session", { server, error: safeDescription(error) }), // codepuppy(#1645)
            ),
            Effect.ignore,
          )
        yield* Effect.tryPromise(() => client.close()).pipe(Effect.ignore)
      }),
    )
    const listed = new Map<string, Tool>()
    const execution = timeout?.execution ?? DEFAULT_EXECUTION_TIMEOUT
    const request = <A>(what: string, run: (signal: AbortSignal) => Promise<A>) =>
      Effect.tryPromise({ try: run, catch: failure }).pipe(
        Effect.tapError((error) => Effect.logWarning(`failed to ${what}`, { server, error: safeDescription(error) })), // codepuppy(#1645)
      )
    const withRequest = <A, E, R>(input: PerRequest, run: (request: PerRequest) => Effect.Effect<A, E, R>) =>
      Effect.acquireUseRelease(
        Effect.sync(() => ({ ...input })),
        owned => Effect.gen(function* () {
          if (!modern && elicitation && owned.sessionID !== undefined)
            yield* Effect.tryPromise({ try: signal => legacySessionGate(owned, signal), catch: failure })
          inFlight.add(owned)
          return yield* run(owned)
        }),
        owned => Effect.sync(() => releaseRequest(owned)),
      )
    // Listing is read-only, so a transient failure is safe to retry.
    const list = <A>(what: string, run: (signal: AbortSignal) => Promise<A>) =>
      retrying(what, Effect.tryPromise({ try: run, catch: (error) => error })).pipe(
        Effect.mapError(failure),
        Effect.tapError((error) => Effect.logWarning(`failed to ${what}`, { server, error: safeDescription(error) })), // codepuppy(#1645)
      )
    // The SDK answers a list for an unadvertised capability with a console.debug line plus an empty
    // result, so refreshing a tools-only server prints to stdout on every catalog load. Negotiate
    // first and leave the request unmade; the result is the same empty list without the noise.
    const advertised = (capability: "tools" | "prompts" | "resources" | "completions") =>
      Boolean(client.getServerCapabilities()?.[capability])

    // Annotated rather than `satisfies`: the inferred SDK types are cyclic, so declaration emit needs the named type.
    const connection: Connection = {
      modern,
      protocolVersion: client.getNegotiatedProtocolVersion(),
      title: client.getServerVersion()?.title?.trim() || undefined,
      instructions: client.getInstructions()?.trim() || undefined,
      supportsCompletions,
      supportsResourceSubscriptions,
      supportsSkills,
      supportsTasks,
      tasks: {
        get: (taskId, signal) => taskRequest("tasks/get", { taskId }, McpTasks.GetTaskResultSchema, signal),
        update: (taskId, inputResponses) =>
          taskRequest("tasks/update", { taskId, inputResponses }, McpTasks.TaskAckSchema).then(() => undefined),
        cancel: (taskId) => taskRequest("tasks/cancel", { taskId }, McpTasks.TaskAckSchema).then(() => undefined),
      },
      listSkills: (input) =>
        supportsSkills
          ? request("list MCP skills", (signal) =>
              client.request(
                { method: "skills/list", params: input.cursor === undefined ? {} : { cursor: input.cursor } },
                McpSkills.ListSkillsResultSchema,
                { ...catalog, signal },
              ),
            )
          : Effect.fail(new Error("MCP server does not offer skills")),
      getSkill: (input) =>
        supportsSkills
          ? request("get MCP skill", (signal) =>
              client.request({ method: "skills/get", params: { uri: input.uri } }, McpSkills.GetSkillResultSchema, {
                ...catalog,
                signal,
              }),
            )
          : Effect.fail(new Error("MCP server does not offer skills")),
      // Tool lists skip the SDK response cache: it re-stringifies every list, and on the first tools/call
      // re-parses it and compiles an output validator for every listed tool. Each call passes its own
      // checked definition instead, so only that tool's outputSchema is compiled and modern Mcp-Param-*
      // header mirroring still sees the schema. Tools are relisted on connect, list_changed and a stale
      // header declaration; the SDK cache never relisted an expired list before a call either.
      tools: () =>
        advertised("tools")
          ? list("list MCP tools", (signal) =>
              client.listTools(undefined, { ...catalog, cacheMode: "bypass", signal }),
            ).pipe(
              // Our SDK patch leaves the listed tools unchecked, so one malformed tool doesn't fail the
              // whole list; each is checked here and copied, dropping fields of the wrong type.
              Effect.flatMap((result) => {
                const skipped: Array<{ tool: unknown; reason: string }> = []
                const tools = result.tools.flatMap((tool: unknown): Tool[] => {
                  const skip = (reason: string) => {
                    skipped.push({ tool: isRecord(tool) ? tool.name : undefined, reason })
                    return []
                  }
                  if (!isRecord(tool)) return skip("not an object")
                  if (typeof tool.name !== "string" || tool.name === "") return skip("name is not a non-empty string")
                  if (!isRecord(tool.inputSchema)) return skip("inputSchema is not an object")
                  if (tool.inputSchema.type !== undefined && tool.inputSchema.type !== "object")
                    return skip('inputSchema type is not "object"')
                  const { properties, required, ...inputSchema } = tool.inputSchema
                  return [
                    {
                      name: tool.name,
                      title: typeof tool.title === "string" ? tool.title : undefined,
                      description: typeof tool.description === "string" ? tool.description : undefined,
                      // Providers that check tool parameters against the JSON Schema metaschema reject the
                      // whole request over a malformed top level. Nested property schemas are left as sent.
                      inputSchema: {
                        ...inputSchema,
                        type: "object",
                        ...(isRecord(properties) ? { properties } : {}),
                        ...(Array.isArray(required) && required.every((key): key is string => typeof key === "string")
                          ? { required }
                          : {}),
                      },
                      outputSchema: isRecord(tool.outputSchema) ? tool.outputSchema : undefined,
                      annotations: isRecord(tool.annotations) ? tool.annotations : undefined,
                      execution: isRecord(tool.execution) ? tool.execution : undefined,
                      _meta: isRecord(tool._meta) ? tool._meta : undefined,
                      icons: Array.isArray(tool.icons) ? tool.icons : undefined, // codepuppy(#1886): AC-06 / §4.6
                    },
                  ]
                })
                // codepuppy(#1775): a listing that refutes the bundled declaration is logged by tool name only.
                const refuted = pinnedClients.get(client)?.listed(tools) ?? []
                if (refuted.length > 0) runFork(Effect.logWarning("managed MCP tools differ from the bundled declaration", { server, tools: refuted }))
                listed.clear()
                for (const tool of tools) listed.set(tool.name, tool)
                return Effect.forEach(
                  skipped,
                  (entry) => Effect.logWarning("skipping invalid MCP tool", { server, ...entry }),
                  { discard: true },
                ).pipe(Effect.as(tools))
              }),
            )
          : Effect.succeed([]),
      prompts: () =>
        advertised("prompts")
          ? list("list MCP prompts", (signal) => client.listPrompts(undefined, { ...catalog, signal })).pipe(
              Effect.map((r) => r.prompts),
            )
          : Effect.succeed([]),
      resources: () =>
        advertised("resources")
          ? list("list MCP resources", (signal) => client.listResources(undefined, { ...catalog, signal })).pipe(
              Effect.map((r) => r.resources),
            )
          : Effect.succeed([]),
      resourceTemplates: () =>
        advertised("resources")
          ? list("list MCP resource templates", (signal) =>
              client.listResourceTemplates(undefined, { ...catalog, signal }),
            ).pipe(Effect.map((r) => r.resourceTemplates))
          : Effect.succeed([]),
      readResource: (input) => {
        if (!advertised("resources")) return Effect.succeed(undefined)
        return withRequest(input, owned => request("read MCP resource", (signal) =>
          client.readResource(
            { uri: input.uri },
            {
              signal: claim(signal, owned),
              timeout: execution,
              ...(input.refresh ? { cacheMode: "refresh" as const } : {}),
            },
          ),
        ))
      },
      complete: (input, callerSignal) => {
        if (!advertised("completions")) return Effect.succeed(undefined)
        const parsed = CompleteRequestParamsSchema.safeParse({
          ref: input.ref,
          argument: input.argument,
          ...(input.context ? { context: input.context } : {}),
        })
        if (!parsed.success) return Effect.fail(new Error(`Invalid MCP completion params: ${parsed.error.message}`))
        if (callerSignal?.aborted) return Effect.fail(toAbortError(callerSignal))
        return request("complete MCP argument", (effectSignal) => {
          const signal = callerSignal ? AbortSignal.any([effectSignal, callerSignal]) : effectSignal
          return client.complete(parsed.data, { ...catalog, signal }).then((result) => ({ completion: CompleteResultSchema.parse(result).completion })) // only the completion payload, not envelope _meta
        })
      },
      subscribeResource: (input, callerSignal) =>
        request("subscribe to MCP resource", (effectSignal) => {
          const signal = callerSignal ? AbortSignal.any([effectSignal, callerSignal]) : effectSignal
          return subscriptionChannel.subscribe(input.uri, signal)
        }),
      subscribeResources: (input, callerSignal) =>
        request("subscribe to MCP resources", (effectSignal) => {
          const signal = callerSignal ? AbortSignal.any([effectSignal, callerSignal]) : effectSignal
          return subscriptionChannel.subscribeMany(input.uris, signal)
        }),
      prompt: (input) => withRequest(input, owned =>
        request("get MCP prompt", (signal) =>
          client.getPrompt(
            { name: input.name, arguments: input.args ?? {} },
            { signal: claim(signal, owned), timeout: execution },
          ),
        )),
      callTool: (input, progress) => withRequest(input, owned => {
        const call = Effect.tryPromise({
          try: (signal) => {
            const run = (meta: Record<string, string | number>, callSignal: AbortSignal) => withCallProgress(callSignal, progress, (onprogress) => client.callTool(
              {
                name: input.name,
                arguments: input.args ?? {},
                _meta: { ...meta, ...(input.sessionID === undefined ? {} : { "ai.opencode/sessionID": input.sessionID }) },
              },
              {
                signal: claim(callSignal, owned),
                timeout: execution,
                // Only asks for a progress token: progress on the response stream can keep proxies from closing it.
                // The SDK timeout does not reset on progress; execution is the hard wall.
                onprogress, // codepuppy(#1775): this request's bound Tool.Context, not initialize
                // Always passed, even for a tool we haven't listed, so the SDK never falls back to listing
                // and caching the raw tools itself. Its types are narrower than what it reads (JSON values,
                // a string `$schema`); ours keep the server's values.
                toolDefinition: (listed.get(input.name) ?? {
                  name: input.name,
                  inputSchema: { type: "object" },
                }) as CallToolRequestOptions["toolDefinition"],
              },
            ))
            const pinned = pinnedClients.get(client)
            return pinned ? pinned.withCall({ preparation: input.preparation, signal, deadline: Date.now() + execution, run }) : run({}, signal)
          },
          catch: (error) => error,
        })
        // A modern server rejects headers mirrored from a stale definition before running the tool,
        // so relist and retry once with the fresh definition.
        return call.pipe(
            Effect.catchIf(
              (error) => connection.modern && error instanceof ProtocolError && error.code === HEADER_MISMATCH,
              () => connection.tools().pipe(Effect.andThen(call)),
            ),
            // codepuppy(I-01): an OAuth server that answered the call with 401, or with a 403 insufficient_scope the
            // provider could not step up (it cannot open a browser), needs a login again; the owner shows needs_auth.
            Effect.mapError((error) =>
              options.authProvider && error instanceof UnauthorizedError
                ? new NeedsAuthError({ server, message: `MCP server "${server}" needs authorization: ${error.message}` })
                : failure(error),
            ),
            Effect.tapError((error) => Effect.logWarning("failed to call MCP tool", { server, error: safeDescription(error) })), // codepuppy(#1645)
            Effect.map(toCallToolResult),
        )
      }),
      onClose: (callback) => {
        client.onclose = () => callback(lastError ? `Connection closed: ${lastError}` : "Connection closed")
      },
      onSessionExpired: (callback) => {
        session.expired = callback
      },
      onToolsChanged: (callback) => {
        changed.tools = callback
      },
      onPromptsChanged: (callback) => {
        changed.prompts = callback
      },
      onResourcesChanged: (callback) => {
        changed.resources = callback
      },
      onResourceUpdated: (callback) => {
        updatedListeners.add(callback)
        return () => {
          updatedListeners.delete(callback)
        }
      },
      onResourceSubscriptionReopened: (callback) => {
        reopenedListeners.add(callback)
        return () => {
          reopenedListeners.delete(callback)
        }
      },
    }
    return connection
  }

  const error = Cause.squash(exit.cause)
  if (error instanceof UnauthorizedError) return yield* new NeedsAuthError({ server, message: error.message })
  if (error instanceof UnsupportedProtocolVersionError)
    return yield* new ConnectError({
      server,
      message: `${error.message}; the server supports ${error.supported.join(", ")}. Set "protocol" for this server to one of those or to "legacy".`,
      code: "protocol", // codepuppy(#1563)
      reconnect: false,
    })
  return yield* new ConnectError({
    server,
    message: config.type === "local" && lastError && STDIO_EXIT.test(lastError) ? lastError : safeExplain(error), // codepuppy(#1645): body-free, it becomes the failed status
    answered: !repeats(error),
    ...startFailure(error, config.type === "local" && options.prepared ? { ...config, command: options.prepared.command } : config), // codepuppy(#1563)
  })
})

// codepuppy(#1563, #1645) ── the SDK-specific facts the Code Puppy classifier cannot see on its own. Also names a failed
// listing (connection.ts), whose SDK error arrives as the cause of the client's own Error.
export function startFailure(error: unknown, config: { readonly type: string; readonly url?: string; readonly command?: readonly string[] }) {
  const listed = !(error instanceof SdkError) && error instanceof Error && (error.cause instanceof SdkError || error.cause instanceof SdkHttpError) ? error.cause : error
  const cause = listed instanceof SdkError && listed.code === SdkErrorCode.EraNegotiationFailed && listed.cause !== undefined ? listed.cause : listed
  const proxyFailure = pluginProxyDialFailure(cause)
  return classifyStartFailure(proxyFailure ? new Error(withFailureCode(proxyFailure.code, proxyFailure.text)) : cause, config, {
    timedOut: cause instanceof SdkError && cause.code === SdkErrorCode.RequestTimeout,
    httpStatus: cause instanceof SdkHttpError ? cause.status : undefined,
  })
}
// codepuppy(#1563) ── end

// Connecting again would fail the same way: the server could not be spawned or reached, did not answer in
// time, is overloaded or down for now, or refused this client's access. A failed auto probe wraps the error it hit.
function repeats(error: unknown): boolean {
  if (error instanceof SdkError && error.code === SdkErrorCode.EraNegotiationFailed && error.cause !== undefined)
    return repeats(error.cause)
  return (
    (error instanceof SdkError && error.code === SdkErrorCode.RequestTimeout) ||
    // Refused credentials, even without OAuth: any connection with them would be refused the same way.
    (error instanceof SdkHttpError && (error.status === 401 || error.status === 403)) ||
    isTransient(error) ||
    PlatformError.isPlatformError(error)
  )
}

// These servers reject any unknown query parameter and have no Code Mode of their own, so adding
// ?codemode=false only costs a failed request before the retry at the configured URL.
function rejectsUnknownQuery(url: URL) {
  // Google Workspace MCP (gmailmcp, drivemcp, calendarmcp, ...) returns 404.
  if (url.hostname.endsWith(".googleapis.com")) return true
  // Zoho MCP gateways (zohomcp.com, zohomcp.eu, ...) return 400.
  if (/(^|\.)zohomcp\.[a-z.]+$/.test(url.hostname)) return true
  // Loopback servers run on this machine (Figma Desktop's Dev Mode MCP returns 404), so they are not hosted Code Mode servers.
  return url.hostname === "localhost" || url.hostname === "[::1]" || /^127(\.\d+){3}$/.test(url.hostname)
}

// Real connections negotiate modern first, then fall back to legacy; attached transports pin legacy.
function negotiation(protocol: ConfigMCP.Protocol | undefined): VersionNegotiationOptions | undefined {
  if (protocol === "legacy") return undefined
  if (protocol === undefined || protocol === "auto") return { mode: "auto" }
  return { mode: { pin: protocol } }
}

// codepuppy(I-02) ── a link keeps what the server said about the resource (name, type, size, description), not just its URI.
function resourceLinkText(link: { uri: string; name: string; title?: string; description?: string; mimeType?: string; size?: number }) {
  const facts = [link.mimeType, Number.isFinite(link.size) ? `${link.size} bytes` : undefined].filter(Boolean).join(", ")
  const head = `[Resource link: ${link.title || link.name} <${link.uri}>${facts ? ` (${facts})` : ""}]`
  return link.description ? `${head}\n${link.description}` : head
}
// codepuppy ── end

function toCallToolResult(result: SdkCallToolResult): CallToolResult {
  // codepuppy(#1885): the patched client decodes `resultType:"task"` into this tagged handle (never into content).
  const handle = (result as { [McpTasks.TASK_RESULT]?: unknown })[McpTasks.TASK_RESULT]
  if (handle !== undefined) {
    const task = McpTasks.TaskHeadSchema.safeParse(handle)
    // A handle the patch let through but the tracker cannot follow is a tool error the model sees, not a crash.
    if (!task.success) return { isError: true, content: [{ type: "text", text: `The server returned an invalid background task handle: ${task.error.message}` }] }
    return { isError: false, content: [], task: task.data }
  }
  return {
    isError: result.isError === true,
    structured: result.structuredContent,
    content: result.content.flatMap((part): CallToolContent[] => {
      if (part.type === "text") return [{ type: "text", text: part.text }]
      if (part.type === "image" || part.type === "audio")
        return [{ type: "media", data: part.data, mimeType: part.mimeType }]
      if (part.type === "resource_link") return [{ type: "text", text: resourceLinkText(part) }] // codepuppy(I-02)
      if (part.type === "resource") {
        const resource = part.resource
        if ("text" in resource) return [{ type: "text", text: resource.text }]
        if ("blob" in resource && resource.mimeType !== undefined)
          return [{ type: "media", data: resource.blob, mimeType: resource.mimeType, uri: resource.uri }]
        return [{ type: "text", text: resource.uri }]
      }
      return []
    }),
  }
}

function toAbortError(signal: AbortSignal): Error {
  const reason = signal.reason
  if (reason instanceof Error) return reason
  return new Error(typeof reason === "string" && reason.length > 0 ? reason : "Aborted")
}

// §4.10 I-03 retirement: modern connections never advertise or handle roots, sampling, or logging.
// Single-URI roots/list is injected only on legacy `initialize` for non-shared connections.
class McpEraClient extends Client {
  private readonly legacyRootsDirectory: string | undefined
  private legacyRootsRegistered = false

  constructor(
    clientInfo: Implementation,
    options: ClientOptions | undefined,
    legacyRootsDirectory: string | undefined,
  ) {
    super(clientInfo, options)
    this.legacyRootsDirectory = legacyRootsDirectory
  }

  protected override assertRequestHandlerCapability(method: string): void {
    if (method === "roots/list" && this.legacyRootsDirectory !== undefined) return
    super.assertRequestHandlerCapability(method)
  }

  protected override _outboundMetaEnvelope(): Readonly<Record<string, unknown>> | undefined {
    const envelope = super._outboundMetaEnvelope()
    if (!envelope) return undefined
    const capabilities = envelope[CLIENT_CAPABILITIES_META_KEY]
    if (!isRecord(capabilities)) return envelope
    if (!("roots" in capabilities) && !("sampling" in capabilities) && !("logging" in capabilities)) return envelope
    const clean = Object.fromEntries(
      Object.entries(capabilities).filter(([key]) => key !== "roots" && key !== "sampling" && key !== "logging"),
    )
    return { ...envelope, [CLIENT_CAPABILITIES_META_KEY]: clean }
  }

  override request<M extends RequestMethod>(
    request: { method: M; params?: Record<string, unknown> },
    options?: RequestOptions,
  ): Promise<ResultTypeMap[M]>
  override request<T extends StandardSchemaV1>(
    request: Request,
    resultSchema: T,
    options?: RequestOptions,
  ): Promise<StandardSchemaV1.InferOutput<T>>
  override request(
    request: { method: string; params?: Record<string, unknown> },
    resultSchemaOrOptions?: StandardSchemaV1 | RequestOptions,
    options?: RequestOptions,
  ): Promise<unknown> {
    if (request.method === "initialize" && isRecord(request.params) && isRecord(request.params.capabilities)) {
      // codepuppy(#1885): extensions are advertised on modern connections only.
      const { extensions: _extensions, ...capabilities } = request.params.capabilities
      request = { ...request, params: { ...request.params, capabilities } }
    }
    if (request.method === "initialize" && this.legacyRootsDirectory !== undefined && isRecord(request.params)) {
      if (!this.legacyRootsRegistered) {
        this.legacyRootsRegistered = true
        const uri = pathToFileURL(this.legacyRootsDirectory).href
        this.setRequestHandler("roots/list", () => ({ roots: [{ uri }] }))
      }
      const capabilities = isRecord(request.params.capabilities) ? request.params.capabilities : {}
      const next = {
        ...request,
        params: {
          ...request.params,
          capabilities: { ...capabilities, roots: {} },
        },
      }
      return this.forwardRequest(next, resultSchemaOrOptions, options)
    }
    return this.forwardRequest(request, resultSchemaOrOptions, options)
  }

  private forwardRequest(
    request: { method: string; params?: Record<string, unknown> },
    resultSchemaOrOptions?: StandardSchemaV1 | RequestOptions,
    options?: RequestOptions,
  ): Promise<unknown> {
    if (resultSchemaOrOptions && "~standard" in resultSchemaOrOptions)
      return super.request(request as Request, resultSchemaOrOptions, options)
    return super.request(
      request as { method: RequestMethod; params?: Record<string, unknown> },
      resultSchemaOrOptions,
    )
  }
}
