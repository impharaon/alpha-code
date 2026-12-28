import { withCallProgress } from "./codepuppy-video-progress.js" // codepuppy(#1775, I-02)
import type { ToolCallProgress } from "@opencode/schema/codepuppy-video-progress"
import {
  connectorLaunchHost,
  type ManagedFirstPartyBinding,
  type DeclaredFirstParty,
  type PinnedFilesCallPreparation,
  type PreparedLaunch,
  isConnectorLaunchFailure,
  type ConnectorLaunchFailure,
  type ContainerLaunch,
} from "@opencode/util/codepuppy-connector-launch"
import { registerPinnedFilesHandler } from "./codepuppy-pinned-files.js"
export * as McpClient from "./client.js"

import { readCodePuppyCredential } from "@opencode/util/codepuppy-credentials" // codepuppy(#1562, I-20)
import { pathToFileURL } from "node:url"
import {
  CLIENT_CAPABILITIES_META_KEY,
  type AuthProvider,
  Client,
  InsufficientScopeError,
  OAuthError,
  OAuthErrorCode,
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
import { SKILLS_EXTENSION_ID, SkillsClient, SkillVerificationError } from "@modelcontextprotocol/client/ext/skills"
import type { Skill as SdkSkill, SkillFile as SdkSkillFile } from "@modelcontextprotocol/client/ext/skills"
import { SkillSchema } from "@modelcontextprotocol/core/ext/skills"
import {
  Cause,
  Clock,
  Context,
  Duration,
  Effect,
  Exit,
  Option,
  PlatformError,
  Queue,
  Schedule,
  Schema,
  type Scope,
  Semaphore,
  Stream,
  type Types,
} from "effect"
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
import { Mcp } from "@opencode/schema/mcp"
import type { Session } from "@opencode/schema/session"
import { isRecord } from "@opencode/util/record"
import { McpResources } from "./resources.js"
import { McpSkills } from "./skills.js"
import { McpTasks } from "./tasks.js"
import { codecFor } from "../tool/runtime.js"
import { McpStdio } from "./stdio.js"
import { McpSocketClient } from "./socket-client.js"
import { classifyStartFailure, launchFailureCode, nameStartFailure } from "./codepuppy-startup.js" // codepuppy(#1563)
import { requestStepUp } from "./codepuppy-step-up.js" // codepuppy(I-01)
import { parseFailureCode, withFailureCode, EGRESS_DIAL_FAILURE_STATUS, PLUGIN_MCP_SERVICE_UNAVAILABLE } from "@opencode/schema/codepuppy-net-failure" // codepuppy(#1564)
import { governedCredentialFetch, isGovernedMcpEntry } from "@opencode/plugin/alpha-cloud-authority" // codepuppy(#1562)
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap" // codepuppy(#1562, #1698)
import { McpTarget } from "./target.js"
import { EventStreamRejectedError, EventStreamTerminatedError, reopen } from "./event-stream.js"
import {
  ConnectError,
  NeedsAuthError,
  ReplyLostError,
  RequestInterruptedError,
  SessionExpiredError,
  SkillMismatchError,
} from "./errors.js"

export {
  ConnectError,
  EventStreamRejectedError,
  EventStreamTerminatedError,
  NeedsAuthError,
  ReplyLostError,
  RequestInterruptedError,
  SessionExpiredError,
  SkillMismatchError,
}

const DEFAULT_STARTUP_TIMEOUT = 30_000
const DEFAULT_CATALOG_TIMEOUT = 30_000
const DEFAULT_EXECUTION_TIMEOUT = 12 * 60 * 60 * 1_000 // 12 hours
const ATTACHED_EXECUTION_TIMEOUT = 10 * 60 * 1_000 // 10 minutes
const TERMINATE_TIMEOUT = 1_000
/** How long a server has to answer the version probe before it is taken for a legacy one. */
export const ProbeTimeout = Context.Reference<number>("@opencode/McpClient/ProbeTimeout", {
  defaultValue: () => 5_000,
})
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
  if (!tryCodePuppyBootstrap()) return describe(error) // an ordinary engine says what upstream says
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

// MCP Events (SEP-3415), a beta extension on 2026-07-28. Every `notifications/events/*` names its stream by the
// JSON-RPC id of the `events/stream` request that opened it.
const EVENTS = "io.modelcontextprotocol/events"
const SUBSCRIPTION_ID = "io.modelcontextprotocol/subscriptionId"
// A stream is dead once three heartbeat intervals pass without a message: the server's grant, or the spec's
// recommended 30 seconds before the first grant arrives.
const MISSED_HEARTBEATS = 3
const UNGRANTED_SILENCE = Duration.seconds(30 * MISSED_HEARTBEATS)
const EVENT_LIST_PAGES = 100
// A watch that was down for long resumes with at most this much backlog, not everything since its cursor.
const REPLAY_LIMIT_MS = 60 * 60 * 1_000

/** Experimental: MCP Events is a beta extension; may change without compatibility guarantees. */
export const EventType = Schema.Struct({
  name: Schema.String,
  description: Schema.optional(Schema.String),
  /** Any of "poll", "push" and "webhook"; modes added later pass through. */
  delivery: Schema.NonEmptyArray(Schema.String),
  inputSchema: Schema.Record(Schema.String, Schema.Unknown),
  payloadSchema: Schema.Record(Schema.String, Schema.Unknown),
})
export type EventType = typeof EventType.Type
const EventError = Schema.Struct({
  code: Schema.Int,
  message: Schema.String,
  data: Schema.optional(Schema.Record(Schema.String, Schema.Json)),
})
export type EventError = typeof EventError.Type
// An absent cursor means null: the event type has no replay.
const Cursor = Schema.NullOr(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed(null)))
const Subscription = Schema.Struct({ [SUBSCRIPTION_ID]: Schema.Union([Schema.String, Schema.Int]) })
const Subscribed = { _meta: Subscription }
// Each event type is decoded on its own, so one malformed type doesn't hide the rest.
const EventList = Schema.toStandardSchemaV1(
  Schema.Struct({ events: Schema.Array(Schema.Unknown), nextCursor: Schema.optional(Schema.String) }),
)
const decodeEventType = Schema.decodeUnknownOption(EventType)
const ISO_8601 =
  /^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])T([01]\d|2[0-3]):[0-5]\d(:[0-5]\d(\.\d+)?)?(Z|[+-](0\d|1[0-4]):[0-5]\d)$/
const AnyValue = Schema.toStandardSchemaV1(Schema.Unknown)
const ActiveNotification = Schema.toStandardSchemaV1(
  Schema.Struct({
    cursor: Cursor,
    truncated: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
    heartbeatMs: Schema.Int.check(Schema.isGreaterThan(0)),
    ...Subscribed,
  }),
)
const EventNotification = Schema.toStandardSchemaV1(
  Schema.Struct({
    eventId: Schema.String,
    name: Schema.String,
    timestamp: Schema.String.check(Schema.isPattern(ISO_8601)),
    data: Schema.Record(Schema.String, Schema.Json),
    cursor: Cursor,
    ...Subscribed,
  }),
)
const HeartbeatNotification = Schema.toStandardSchemaV1(Schema.Struct({ cursor: Cursor, ...Subscribed }))
const ErrorNotification = Schema.toStandardSchemaV1(Schema.Struct({ error: EventError, ...Subscribed }))

/**
 * One message on an event stream. Persist the latest non-null `cursor` to resume from it.
 * Experimental: MCP Events is a beta extension; may change without compatibility guarantees.
 */
export type EventMessage =
  /** The stream is live. Sent first, and again with `truncated` when the server skipped events it could not replay. */
  | { readonly type: "active"; readonly cursor: string | null; readonly truncated: boolean }
  | {
      readonly type: "event"
      readonly eventId: string
      readonly name: string
      readonly timestamp: string
      readonly data: { readonly [key: string]: Schema.Json }
      readonly cursor: string | null
    }
  /** Nothing matched; the server has checked up to `cursor`. */
  | { readonly type: "heartbeat"; readonly cursor: string | null }
  /** A recoverable failure, such as one failed upstream fetch; the stream stays open. */
  | { readonly type: "error"; readonly error: EventError }

// JSON-RPC errors that mean an `events/stream` request can never succeed as sent: unknown method, bad arguments, and
// the events extension's NotFound, Forbidden and Unsupported.
const EVENT_STREAM_REJECTED = new Set([-32601, -32602, -32023, -32024, -32026])

export type { CompleteResult, GetPromptResult, Prompt, PromptReference, ReadResourceResult, Resource, ResourceTemplateReference }
/** Experimental: MCP Skills is a beta extension; may change without compatibility guarantees. */
export type Skill = SdkSkill
export type SkillFile = SdkSkillFile
export type ResourceTemplate = ResourceTemplateType
export type CompletionRef = PromptReference | ResourceTemplateReference
export interface CompletionInput {
  readonly ref: CompletionRef
  readonly argument: { readonly name: string; readonly value: string }
  readonly context?: { readonly arguments?: Record<string, string> }
}
export type ResourceSubscriptionHandle = McpResources.ResourceSubscriptionHandle
export type ResourceSubscriptionBatch = McpResources.ResourceSubscriptionBatch

/** Skill entries saved from an earlier listing, keeping those that still match the SDK's skill entry schema. */
export const decodeSkills = (entries: ReadonlyArray<unknown>): ReadonlyArray<Skill> =>
  entries.flatMap((entry) => {
    const parsed = SkillSchema.safeParse(entry)
    return parsed.success ? [parsed.data] : []
  })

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

export type CallToolContent =
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "media"; readonly data: string; readonly mimeType: string; readonly uri?: string }

export interface CallToolResult {
  readonly isError: boolean
  readonly structured?: unknown
  readonly content: ReadonlyArray<CallToolContent>
  /** codepuppy(#1885): the server took the call as a background task (`resultType:"task"`); content is empty. */
  readonly task?: McpTasks.TaskHead
  /** The content blocks as the server sent them, for MCP App views; `content` is what the model gets. */
  readonly blocks: ReadonlyArray<Record<string, unknown>>
  readonly meta?: Record<string, unknown>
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
  /** MCP Events, when the connection declared them and negotiated 2026-07-28 with a server that offers them. Experimental; see `Events`. */
  readonly events: Events | undefined
  /** MCP Skills, when the server offers them with resources. Experimental; see `Skills`. */
  readonly skills: Skills | undefined
  readonly onClose: (callback: (reason: string) => void) => void
  readonly onSessionExpired: (callback: () => void) => void
  readonly onToolsChanged: (callback: () => void) => void
  readonly onPromptsChanged: (callback: () => void) => void
  readonly onResourcesChanged: (callback: () => void) => void
  readonly onResourceUpdated: (callback: (uri: string) => void) => () => void
  readonly onResourceSubscriptionReopened: (callback: (uris: ReadonlyArray<string>) => void) => () => void
}

/** Experimental: MCP Events is a beta extension; may change without compatibility guarantees. */
export interface Events {
  /** Every event type the server offers (`events/list`), leaving out those whose schemas can't be used. */
  readonly list: () => Effect.Effect<ReadonlyArray<EventType>, Error>
  /**
   * Fails with EventStreamRejectedError when an event type is unknown, offers no push delivery, or doesn't accept
   * these arguments. `stream` runs the same check before opening.
   */
  readonly check: (input: {
    readonly name: string
    readonly arguments?: Record<string, unknown>
  }) => Effect.Effect<void, Error>
  /**
   * Push delivery (`events/stream`) from `cursor`, or from now. Ends when the server closes the stream. Fails with
   * EventStreamRejectedError when the server refuses the subscription, EventStreamTerminatedError when it ends it,
   * and with another error when the stream breaks or misses three heartbeats, after which it can be opened again
   * from the last cursor. Interrupting it cancels it. Events whose name or data don't match the event type are dropped.
   */
  readonly stream: (input: {
    readonly name: string
    readonly arguments?: Record<string, unknown>
    readonly cursor?: string | null
    /** Replays nothing older than this, even from an older cursor. Defaults to an hour when resuming from a cursor. */
    readonly maxAgeMs?: number
  }) => Stream.Stream<EventMessage, Error>
}

/** Experimental: MCP Skills is a beta extension; may change without compatibility guarantees. */
export interface Skills {
  /** Every valid skill the server lists (`skills/list`); invalid entries are logged and skipped. No file is read. */
  readonly list: () => Effect.Effect<ReadonlyArray<Skill>, Error>
  /**
   * Reads one file of a listed skill, its `SKILL.md` when `ref` is omitted, and verifies its size, digest and, for
   * `SKILL.md`, frontmatter against the entry.
   */
  readonly read: (skill: Skill, ref?: string) => Effect.Effect<SkillFile, SkillMismatchError | Error>
  /** One skill by its `SKILL.md` URI, listed or not (`skills/get`). No file is read. */
  readonly get: (uri: string) => Effect.Effect<Skill, Error>
}

/** An MCP server reached over a transport someone else already opened, such as a client socket. */
export interface Attached {
  readonly type: "attached"
  readonly transport: Transport
  /** Defaults to "legacy": attached clients run ordinary SDK servers over the initialize handshake. */
  readonly protocol?: ConfigMCP.Protocol
}

export interface ConnectOptions {
  readonly server: string
  readonly target: McpTarget.Target | Attached
  /** Resolves a relative stdio `cwd` and is the default one, and is the root `roots/list` answers with. */
  readonly directory: string
  /** Remote only. A 401 the provider cannot recover from ends in UnauthorizedError → needs_auth. */
  readonly authProvider?: AuthProvider
  readonly elicitation?: ElicitationHandler
  readonly clientInfo?: Implementation
  /** False declares no roots and leaves `roots/list` unanswered, for a connection no one directory owns. */
  readonly roots?: boolean
  /** Constructed from the protected declaration before inherited environment/cwd are applied. */
  readonly managedFirstParty?: { binding: ManagedFirstPartyBinding; declaration: DeclaredFirstParty }
  /** Host-private result of package preparation, completed before connection startup begins. */
  readonly prepared?: PreparedLaunch
  /** codepuppy(DESIGN-connector-local-reach §4.4): ends the container of `prepared` and runs another one like it. */
  readonly containAgain?: Effect.Effect<ContainerLaunch, ConnectorLaunchFailure, Scope.Scope>
  /** codepuppy(DESIGN-connector-local-reach §4.4): a native command's one-launch reach grant, over its configured environment. */
  readonly grantEnvironment?: Readonly<Record<string, string>>
  /** Experimental: declares MCP Events, a beta extension, and exposes `Connection.events` for a 2026-07-28 server that offers them. */
  readonly events?: boolean
  /** Experimental: declares MCP Skills, a beta extension, and exposes `Connection.skills` for a server that offers them. */
  readonly skills?: boolean
  /** Experimental: declares MCP Apps, so servers attach their interactive views to the tools they list. */
  readonly apps?: boolean
}

/**
 * Connects an MCP server; closing the calling scope tears down the transport and any spawned process.
 * A stdio server is spawned through the location's `Environment`, so it runs wherever the location's
 * shell commands run rather than always on the host.
 */
export const connect = Effect.fnUntraced(function* (options: ConnectOptions) {
  // codepuppy: Code Puppy's connection rules (#1885, #1886, #1994, I-01, I-03) hold in a hosted engine; an ordinary one behaves
  // as upstream.
  const hosted = tryCodePuppyBootstrap() !== undefined
  const server = options.server
  const target = options.target
  const elicitation = options.elicitation
  // The SDK takes list-changed handlers at construction, but consumers register after connect. On a
  // modern connection the SDK opens the subscriptions/listen stream behind these itself.
  const timeout: (typeof ConfigMCP.Server.Type)["timeout"] =
    target.type === "attached" ? { execution: ATTACHED_EXECUTION_TIMEOUT } : target.config.timeout
  const protocol = target.type === "attached" ? (target.protocol ?? "legacy") : (target.config.protocol ?? "auto")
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

  // Open event streams, by the JSON-RPC id of their `events/stream` request. Every message pulses `heard` for the
  // watchdog, which fails the stream once `silence` passes without one.
  type OpenStream = {
    queue: Queue.Queue<EventMessage, Error | Cause.Done>
    heard: Queue.Queue<void>
    silence: Duration.Duration
  }
  const streams = new Map<string, OpenStream>()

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

  const initialize = Effect.fnUntraced(function* (
    transport: Transport,
    protocol: ConfigMCP.Protocol,
    startup = timeout?.startup ?? DEFAULT_STARTUP_TIMEOUT,
  ) {
    // SDK callbacks run outside any fiber. They must run with this context so events they publish keep
    // the server's Location; clients drop unlocated `form.created` events and elicitations then hang.
    const context = yield* Effect.context()
    const runFork = Effect.runForkWith(context)
    const runPromise = Effect.runPromiseWith(context)
    // §4.10 I-03 retirement: modern connections never advertise or handle roots, sampling, or logging.
    // Single-URI roots/list is retained strictly on legacy non-shared fallback (injected only on `initialize`).
    const legacyRootsDirectory =
      options.roots !== false && (protocol === "legacy" || protocol === "auto") ? options.directory : undefined
    const extensions = {
      // codepuppy(#1885): Skills over MCP and Tasks are modern-era extensions; legacy `initialize` drops them below.
      ...(hosted ? { [McpSkills.EXTENSION]: {}, [McpTasks.EXTENSION]: {} } : options.skills ? { [SKILLS_EXTENSION_ID]: {} } : {}),
      ...(options.events ? { [EVENTS]: {} } : {}),
      ...(options.apps ? { [Mcp.APP_EXTENSION]: { mimeTypes: [Mcp.APP_MIME] } } : {}),
    }
    // codepuppy(#1994): a hosted engine introduces itself to MCP servers as Code Puppy.
    const clientInfo = options.clientInfo ?? { name: hosted ? "Code Puppy" : "opencode", version: "unknown" }
    const clientOptions: ClientOptions = {
      capabilities: {
        ...(options.managedFirstParty?.declaration.recipe?.length ? { experimental: { "codepuppy/pinned-files": {} } } : {}),
        ...(elicitation ? { elicitation: { form: {}, url: {} } } : {}),
        // Legacy era only: roots are deprecated as of 2026-07-28 and modern servers cannot request them.
        // Some legacy servers refuse to run without one (https://github.com/anomalyco/opencode/issues/2308).
        ...(hosted || options.roots === false ? {} : { roots: {} }),
        ...(Object.keys(extensions).length > 0 ? { extensions } : {}),
      },
      versionNegotiation: negotiation(
        protocol,
        Math.min(yield* ProbeTimeout, timeout?.startup ?? DEFAULT_STARTUP_TIMEOUT),
      ),
      listChanged: {
        tools: listChanged("tools"),
        prompts: listChanged("prompts"),
        resources: listChanged("resources"),
      },
    }
    const client = hosted
      ? new McpEraClient(clientInfo, clientOptions, legacyRootsDirectory)
      : new Client(clientInfo, clientOptions)
    if (!hosted && options.roots !== false)
      client.setRequestHandler("roots/list", () => ({ roots: [{ uri: pathToFileURL(options.directory).href }] }))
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
      if (error.message.startsWith("Received a response for an unknown message ID:")) {
        runFork(Effect.logDebug("unmatched MCP response", { server }))
        return
      }
      lastError = safeDescription(error) // codepuppy(#1645)
      runFork(Effect.logWarning("mcp transport error", { server, error: lastError }))
    }
    if (options.events) {
      const opened = (meta: typeof Subscription.Type) => streams.get(String(meta[SUBSCRIPTION_ID]))
      const deliver = (meta: typeof Subscription.Type, message: EventMessage) => {
        const open = opened(meta)
        if (!open) return
        Queue.offerUnsafe(open.heard, undefined)
        Queue.offerUnsafe(open.queue, message)
      }
      client.setNotificationHandler("notifications/events/active", { params: ActiveNotification }, (params) => {
        const { _meta, heartbeatMs, ...active } = params
        // The server's grant is authoritative, and it comes with every `active`.
        const open = opened(_meta)
        if (open) open.silence = Duration.millis(heartbeatMs * MISSED_HEARTBEATS)
        deliver(_meta, { type: "active", ...active })
      })
      client.setNotificationHandler(
        "notifications/events/event",
        { params: EventNotification },
        ({ _meta, ...event }) => deliver(_meta, { type: "event", ...event }),
      )
      client.setNotificationHandler("notifications/events/heartbeat", { params: HeartbeatNotification }, (params) =>
        deliver(params._meta, { type: "heartbeat", cursor: params.cursor }),
      )
      client.setNotificationHandler("notifications/events/error", { params: ErrorNotification }, (params) =>
        deliver(params._meta, { type: "error", error: params.error }),
      )
      client.setNotificationHandler("notifications/events/terminated", { params: ErrorNotification }, (params) => {
        const open = opened(params._meta)
        if (open)
          Queue.failCauseUnsafe(open.queue, Cause.fail(new EventStreamTerminatedError({ server, ...params.error })))
      })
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
    if (target.type === "local") transport.onerror = client.onerror
    // codepuppy(#1563): a package runner's first start downloads before it answers anything. The probe used to wait the whole
    // startup timeout and `initialize` another one; the shorter probe hands what it no longer waits to `initialize`, in place.
    const handshake = hosted && target.type === "local" && protocol === "auto" ? 2 * startup - Math.min(yield* ProbeTimeout, startup) : startup
    yield* Effect.tryPromise({
      try: (signal) => client.connect(transport, { timeout: handshake, signal }),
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
    if (error instanceof SessionExpiredError || error instanceof RequestInterruptedError) return error
    // The server refused the credential even after a refresh, or there is none it would take: only a new login helps.
    // A 403 for more scope is left to fail the one request: servers ask for it per tool, and a new login asks for the
    // scope of the first challenge, so ending the connection would only take the server's other tools down with it.
    if (
      error instanceof UnauthorizedError ||
      // codepuppy(#1563): a server with no provider has no login to ask for; the request alone fails.
      (options.authProvider && error instanceof SdkHttpError && error.code === SdkErrorCode.ClientHttpAuthentication)
    )
      return new NeedsAuthError({ server, message: describe(error) })
    // Our SDK patch fails a request whose response stream ended once nothing is left to resume it from.
    if (error instanceof SdkError && error.code === SdkErrorCode.ResponseStreamEnded)
      return new ReplyLostError({ server })
    // Reconnecting after an expiry closes this client, aborting any other calls still in flight on it.
    if (session.reported && error instanceof SdkError && error.code === SdkErrorCode.ConnectionClosed)
      return new RequestInterruptedError({ server })
    // codepuppy(#1645): the SDK error stays the cause, so a failed listing is named with its HTTP status (startFailure).
    if (
      !(error instanceof SdkHttpError) ||
      !(session.transport instanceof StreamableHTTPClientTransport) ||
      session.transport.sessionId === undefined
    )
      return new Error(explain(error), { cause: error })
    const body = typeof error.data.text === "string" ? error.data.text : ""
    // Some servers answer a method they don't implement with a 404 that carries a JSON-RPC method-not-found error.
    const expired =
      (error.status === 404 && Option.isNone(decodeMethodNotFound(body))) ||
      (error.status === 400 &&
        (body.includes("Bad Request: Server not initialized") || body.includes("No valid session ID provided")))
    if (!expired) return new Error(explain(error), { cause: error }) // codepuppy(#1645)
    if (!session.reported) {
      session.reported = true
      session.expired?.()
    }
    return new SessionExpiredError({ server })
  }

  const exit = yield* Effect.gen(function* () {
    if (target.type === "attached") return yield* initialize(target.transport, protocol)
    if (target.type === "local") {
      const prepared = options.prepared
      // Some legacy servers exit on the auto probe's unknown request (Python SDK 1.3 does), so respawn for initialize.
      // A shared connection (no roots) can't be legacy, so the pool opens its own private one instead.
      const endedAtProbe = (error: unknown) =>
        protocol === "auto" &&
        options.roots !== false &&
        error instanceof SdkError &&
        (error.code === SdkErrorCode.ConnectionClosed || error.code === SdkErrorCode.EraNegotiationFailed)
      // codepuppy(DESIGN-connector-local-reach §4.4): main runs a container connector and proxies its stdio over this channel; the
      // two stdio accessors let the SDK's protocol probe treat it as stdio (same reason as stdio.ts).
      if (prepared?.runner === "container") {
        const run = ({ channel }: ContainerLaunch, protocol: ConfigMCP.Protocol) => {
          let closing = false
          const close = () => {
            closing = true
            channel.close()
          }
          const socket = McpSocketClient.make({ send: (text) => channel.send(text), close })
          channel.onMessage((message) => socket.deliver(message))
          channel.onEnd(({ exitCode, stderrTail }) => {
            // An end nobody asked for says how, in the words of stdio.ts for a process of this computer.
            const exited = exitCode === undefined ? "MCP server process exited" : `MCP server process exited with code ${exitCode}`
            const output = stderrTail.trim()
            if (!closing) socket.onerror?.(new Error(output ? `${exited}: ${output}` : exited))
            socket.ended()
          })
          return initialize(Object.assign(socket, { pid: null, stderr: null }), protocol)
        }
        return yield* run(prepared, protocol).pipe(
          Effect.catchIf(
            (error) => options.containAgain !== undefined && endedAtProbe(error),
            () => options.containAgain!.pipe(Effect.flatMap((next) => run(next, "legacy"))),
          ),
        )
      }
      const [command, ...args] = prepared?.command ?? [target.command, ...target.args]
      const environment = yield* Environment.Service
      const spawn = (protocol: ConfigMCP.Protocol) =>
        McpStdio.make({
          server,
          command: command!,
          args,
          cwd: prepared?.cwd ?? McpStdio.resolveCwd(options.directory, target.config.cwd),
          environment: prepared?.environment ?? {
            ...(command === "opencode" ? { BUN_BE_BUN: "1" } : {}),
            ...target.config.environment,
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
          Effect.flatMap((transport) => initialize(transport, protocol)),
        )
      return yield* spawn(protocol).pipe(Effect.catchIf(endedAtProbe, () => spawn("legacy")))
    }
    const { McpOAuth } = yield* Effect.promise(() => import("./oauth.js"))
    const logged = yield* McpOAuth.loggedFetch({ server, directory: options.directory })
    // codepuppy(#1562, I-20) ── Code Puppy's governed cloud connector reads its credential on every request (v1 mcp/index.ts did the
    // same): the literal the config loader substituted is the old token after a hot renewal. I-20: the value comes from the in-process
    // credential table the main process hands over and re-pushes after a renewal, never from the file (DESIGN-stored-credentials-fence §4.4).
    // #1698: the governed definition comes from Code Puppy's published bootstrap document, not the process environment.
    const cloudMcp = tryCodePuppyBootstrap()?.cloudMcp
    const fetch = isGovernedMcpEntry(server, target.config, cloudMcp)
      ? governedCredentialFetch(cloudMcp, async (file) => readCodePuppyCredential(file), (input, init) => logged(input, init)) // codepuppy(I-20): the in-process table (DESIGN-stored-credentials-fence §4.4 C-b)
      : logged
    // codepuppy ── end
    // codepuppy(#1776, S-12): an SSE server is dialed at its configured URL.
    const dialed =
      Mcp.transportOf(target.config) === "sse" ? undefined : McpTarget.dialUrl(target.url, target.config.codemode)
    const open = Effect.fnUntraced(function* (url: URL, protocol: ConfigMCP.Protocol, startup?: number) {
      // codepuppy(#1776, S-12): both SDK transports retain this instance's auth and fetch boundary.
      const transportOptions = {
        requestInit: target.config.headers ? { headers: target.config.headers } : undefined,
        authProvider: options.authProvider,
        fetch,
      }
      session.transport =
        Mcp.transportOf(target.config) === "sse"
          ? new SSEClientTransport(url, transportOptions)
          : new StreamableHTTPClientTransport(url, transportOptions)
      return yield* initialize(session.transport, protocol, startup)
    })
    // Every attempt opens a fresh transport; no retry starts once the startup timeout has passed.
    const deadline = (yield* Clock.currentTimeMillis) + (timeout?.startup ?? DEFAULT_STARTUP_TIMEOUT)
    // Over HTTP the SDK treats an unanswered auto probe as an outage and a 5xx answer as a failed connect, but slow
    // legacy servers may still initialize within what is left of the startup timeout, and many (Spring AI among
    // them) answer the unknown server/discover with a 500.
    const negotiate = (url: URL) =>
      open(url, protocol).pipe(
        Effect.catchIf(
          (error) =>
            protocol === "auto" &&
            error instanceof SdkError &&
            (error.code === SdkErrorCode.RequestTimeout ||
              (error instanceof SdkHttpError && error.code === SdkErrorCode.EraNegotiationFailed)),
          (error) =>
            Clock.currentTimeMillis.pipe(
              Effect.flatMap((now) => (now < deadline ? open(url, "legacy", deadline - now) : Effect.fail(error))),
            ),
        ),
      )

    return yield* retrying(
      "MCP connect",
      negotiate(dialed ?? target.url).pipe(
        Effect.catch((error) => {
          if (!dialed || !(error instanceof SdkHttpError) || (error.status !== 400 && error.status !== 404))
            return Effect.fail(error)
          // Servers that reject unknown query params get one retry at the configured URL.
          return negotiate(target.url)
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
        // On disconnect the SDK detaches the transport, then calls onclose before rejecting pending requests.
        // Their errors still need the cause, so clear it only when we initiate shutdown.
        if (client.transport !== undefined) lastError = undefined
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
    // Catalog listings and resource reads are safe to retry after transient failures.
    const read = <A>(what: string, run: (signal: AbortSignal) => Promise<A>) =>
      retrying(what, Effect.tryPromise({ try: run, catch: (error) => error })).pipe(
        Effect.mapError(failure),
        Effect.tapError((error) => Effect.logWarning(`failed to ${what}`, { server, error: safeDescription(error) })), // codepuppy(#1645)
      )
    // The SDK answers a list for an unadvertised capability with a console.debug line plus an empty
    // result, so refreshing a tools-only server prints to stdout on every catalog load. Negotiate
    // first and leave the request unmade; the result is the same empty list without the noise.
    const advertised = (capability: "tools" | "prompts" | "resources" | "completions") =>
      Boolean(client.getServerCapabilities()?.[capability])
    // Each listed event type with its `x-mcp-header` annotations, mirrored as `Mcp-Param-*` headers on its stream,
    // and checks for its arguments and data. One refresh runs at a time and swaps in a complete map, so a stream never
    // reads a half-built one.
    type Known = {
      readonly type: EventType
      readonly headers: ReadonlyArray<HeaderParam>
      readonly arguments: (value: unknown) => boolean
      readonly data: (value: unknown) => boolean
    }
    let eventTypes = new Map<string, Known>()
    const refresh = yield* Semaphore.make(1)
    const listEvents = Effect.fnUntraced(function* () {
      const events: unknown[] = []
      let cursor: string | undefined
      for (let page = 0; page < EVENT_LIST_PAGES; page++) {
        const result = yield* read("list MCP events", (signal) =>
          client.request({ method: "events/list", params: cursor === undefined ? {} : { cursor } }, EventList, {
            ...catalog,
            signal,
          }),
        )
        events.push(...result.events)
        cursor = result.nextCursor
        if (cursor === undefined) break
      }
      if (cursor !== undefined)
        yield* Effect.logWarning("MCP event list has more pages than read", { server, pages: EVENT_LIST_PAGES })
      const known = new Map<string, Known>()
      for (const raw of events) {
        const decoded = decodeEventType(raw)
        if (Option.isNone(decoded)) {
          yield* Effect.logWarning("skipping malformed MCP event type", {
            server,
            event: isRecord(raw) ? raw.name : undefined,
          })
          continue
        }
        const event = decoded.value
        const params = headerParams(event.inputSchema)
        if (typeof params === "string") {
          yield* Effect.logWarning("skipping MCP event type with an invalid x-mcp-header", {
            server,
            event: event.name,
            reason: params,
          })
          continue
        }
        const args = matcher(event.inputSchema)
        const data = matcher(event.payloadSchema)
        if (!args || !data) {
          yield* Effect.logWarning("skipping MCP event type with a schema that can't be checked", {
            server,
            event: event.name,
          })
          continue
        }
        known.set(event.name, { type: event, headers: params, arguments: args, data })
      }
      eventTypes = known
      return Array.from(known.values(), (entry) => entry.type)
    }, refresh.withPermit)
    const checkEvent: Events["check"] = Effect.fnUntraced(function* (input) {
      if (!eventTypes.has(input.name)) yield* listEvents()
      const known = eventTypes.get(input.name)
      const reject = (code: number, message: string) => new EventStreamRejectedError({ server, code, message })
      if (!known?.type.delivery.includes("push"))
        return yield* reject(-32023, `No push event type ${input.name} on MCP server ${server}`)
      if (!known.arguments(input.arguments ?? {}))
        return yield* reject(-32602, `Arguments for ${input.name} do not match its inputSchema`)
    })
    // MCP Skills (SEP-2640), a beta extension, serves skill files as resources.
    const skills =
      options.skills && advertised("resources") ? new SkillsClient(client, { skipInvalid: true }) : undefined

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
      // Events are defined for 2026-07-28 only.
      events:
        options.events && client.getProtocolEra() === "modern" && client.getServerCapabilities()?.extensions?.[EVENTS]
          ? {
              list: listEvents,
              check: checkEvent,
              stream: (input) =>
                Stream.callback<EventMessage, Error>((queue) =>
                  Effect.gen(function* () {
                    const stream: OpenStream = {
                      queue,
                      heard: yield* Queue.sliding<void>(1),
                      silence: UNGRANTED_SILENCE,
                    }
                    yield* Effect.addFinalizer(() =>
                      Effect.sync(() => {
                        for (const [id, open] of streams) if (open === stream) streams.delete(id)
                      }),
                    )
                    // Heartbeats, not a request timeout, tell a quiet stream from a dead one. Each message restarts
                    // the deadline, using the grant it may have just changed.
                    yield* Effect.suspend(() => Queue.take(stream.heard).pipe(Effect.timeout(stream.silence))).pipe(
                      Effect.forever,
                      Effect.catch(() =>
                        Queue.fail(queue, new Error(`MCP server ${server} stopped sending event stream heartbeats`)),
                      ),
                      Effect.forkScoped,
                    )
                    const params =
                      typeof input.cursor === "string" && input.maxAgeMs === undefined
                        ? { ...input, maxAgeMs: REPLAY_LIMIT_MS }
                        : input
                    // Interrupting the request cancels the stream; the server closing it resolves the request.
                    const request = Effect.tryPromise({
                      try: (signal) =>
                        client.request({ method: "events/stream", params }, AnyValue, {
                          signal,
                          headers: paramHeaders(eventTypes.get(input.name)?.headers ?? [], input.arguments),
                          timeout: Infinity,
                          // Routes the stream's notifications, which can arrive before the request settles.
                          onRequestId: (id) => streams.set(String(id), stream),
                        }),
                      catch: (error) => error,
                    })
                    // A modern server rejects headers mirrored from a stale or unlisted event type before opening
                    // the stream, so relist and retry once with the fresh schema.
                    yield* checkEvent(input).pipe(
                      Effect.andThen(
                        request.pipe(
                          Effect.catchIf(
                            (error) => error instanceof ProtocolError && error.code === HEADER_MISMATCH,
                            () => listEvents().pipe(Effect.andThen(request)),
                          ),
                        ),
                      ),
                      Effect.mapError((error) =>
                        error instanceof EventStreamRejectedError
                          ? error
                          : error instanceof ProtocolError && EVENT_STREAM_REJECTED.has(error.code)
                            ? new EventStreamRejectedError({ server, code: error.code, message: error.message })
                            : failure(error),
                      ),
                      Effect.tapError((error) =>
                        Effect.logWarning("failed to stream MCP events", { server, error: safeDescription(error) }),
                      ),
                      Effect.matchEffect({
                        onFailure: (error) => Queue.fail(queue, error),
                        onSuccess: () => Queue.end(queue),
                      }),
                      Effect.forkScoped,
                    )
                  }),
                ).pipe(
                  Stream.filterEffect((message) =>
                    message.type !== "event" ||
                    (message.name === input.name && eventTypes.get(input.name)?.data(message.data) === true)
                      ? Effect.succeed(true)
                      : Effect.logWarning("dropping an MCP event that doesn't match its event type", {
                          server,
                          event: input.name,
                          eventId: message.eventId,
                        }).pipe(Effect.as(false)),
                  ),
                ),
            }
          : undefined,
      skills: skills?.supported
        ? {
            list: () =>
              read("list MCP skills", (signal) => skills.list({}, { ...catalog, signal })).pipe(
                Effect.tap((result) =>
                  Effect.forEach(
                    result.invalid,
                    (entry) =>
                      Effect.logWarning("skipping invalid MCP skill", { server, uri: entry.uri, reason: entry.reason }),
                    { discard: true },
                  ),
                ),
                Effect.map((result) => result.skills),
              ),
            read: (skill, ref) =>
              Effect.tryPromise({
                try: (signal) => skills.read(skill, ref, { signal, timeout: execution }),
                catch: (error) =>
                  error instanceof SkillVerificationError
                    ? new SkillMismatchError({ uri: error.uri, check: error.reason, message: error.message })
                    : failure(error),
              }).pipe(
                Effect.tapError((error) =>
                  Effect.logWarning("failed to read MCP skill file", { server, error: safeDescription(error) }),
                ),
              ),
            get: (uri) =>
              request("get MCP skill", (signal) => skills.get(uri, { signal, timeout: execution })).pipe(
                Effect.map((result) => result.skill),
              ),
          }
        : undefined,
      // Tool lists skip the SDK response cache: it re-stringifies every list, and on the first tools/call
      // re-parses it and compiles an output validator for every listed tool. Each call passes its own
      // checked definition instead, so modern Mcp-Param-* header mirroring still sees the input schema.
      // Tools are relisted on connect, list_changed and a stale header declaration; the SDK cache never
      // relisted an expired list before a call either.
      tools: () =>
        advertised("tools")
          ? read("list MCP tools", (signal) =>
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
                  // Match McpResilience.Saved's key order so switching to live tools preserves the prompt prefix.
                  // Providers reject malformed top-level fields. Leave nested schemas as sent.
                  const { type: _type, properties, required, ...rest } = tool.inputSchema
                  const schema: Types.Mutable<Tool["inputSchema"]> = { type: "object" }
                  if (isRecord(properties)) schema.properties = properties
                  if (Array.isArray(required) && required.every((key): key is string => typeof key === "string"))
                    schema.required = required
                  return [
                    {
                      name: tool.name,
                      title: typeof tool.title === "string" ? tool.title : undefined,
                      description: typeof tool.description === "string" ? tool.description : undefined,
                      inputSchema: { ...schema, ...rest },
                      outputSchema: isRecord(tool.outputSchema) ? tool.outputSchema : undefined,
                      annotations: isRecord(tool.annotations) ? tool.annotations : undefined,
                      execution: isRecord(tool.execution) ? tool.execution : undefined,
                      _meta: isRecord(tool._meta) ? tool._meta : undefined,
                      icons: hosted && Array.isArray(tool.icons) ? tool.icons : undefined, // codepuppy(#1886): AC-06 / §4.6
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
          ? read("list MCP prompts", (signal) => client.listPrompts(undefined, { ...catalog, signal })).pipe(
              Effect.map((r) => r.prompts),
            )
          : Effect.succeed([]),
      resources: () =>
        advertised("resources")
          ? read("list MCP resources", (signal) => client.listResources(undefined, { ...catalog, signal })).pipe(
              Effect.map((r) => r.resources),
            )
          : Effect.succeed([]),
      resourceTemplates: () =>
        advertised("resources")
          ? read("list MCP resource templates", (signal) =>
              client.listResourceTemplates(undefined, { ...catalog, signal }),
            ).pipe(Effect.map((r) => r.resourceTemplates))
          : Effect.succeed([]),
      readResource: (input) => {
        if (!advertised("resources")) return Effect.succeed(undefined)
        return withRequest(input, owned => read("read MCP resource", (signal) =>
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
                // a string `$schema`); ours keep the server's values. Leaving out `outputSchema` skips the
                // SDK's output check: servers return results that miss or break their own schema (Zoom
                // answers a 204 with nothing), and failing the call would report a completed action as failed.
                toolDefinition: {
                  ...(listed.get(input.name) ?? { name: input.name, inputSchema: { type: "object" } }),
                  outputSchema: undefined,
                } as CallToolRequestOptions["toolDefinition"],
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
            // codepuppy(I-01): an OAuth server that answered the call with 401, or with a 403 insufficient_scope (the
            // provider cannot open a browser to step up), needs a login again; the owner shows needs_auth.
            Effect.mapError((error) =>
              options.authProvider && error instanceof UnauthorizedError
                ? new NeedsAuthError({ server, message: `MCP server "${server}" needs authorization: ${error.message}` })
                : hosted && error instanceof InsufficientScopeError && requestStepUp(options.authProvider, error.requiredScope)
                  ? new NeedsAuthError({ server, message: `MCP server "${server}" needs authorization for a wider scope` })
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
    // On a modern connection list changes arrive on the `subscriptions/listen` stream the SDK opened during connect,
    // which it never reopens. Held for the connection's life like the event list listen below: a listen the server
    // ends or drops, or that failed to open, is reopened after the same backoff, then each list is relisted to catch
    // changes missed while it was closed. A refusal is not retried.
    const kinds = (["tools", "prompts", "resources"] as const).filter(
      (kind) => client.getServerCapabilities()?.[kind]?.listChanged,
    )
    if (connection.modern && kinds.length > 0) {
      const opened = { subscription: client.autoOpenedSubscription }
      yield* Effect.acquireRelease(
        Effect.suspend(() => {
          const subscription = opened.subscription
          opened.subscription = undefined
          if (subscription) return Effect.succeed(subscription)
          return Effect.tryPromise({
            try: (signal) =>
              client.listen(Object.fromEntries(kinds.map((kind) => [`${kind}ListChanged`, true])), {
                timeout: catalog.timeout,
                signal,
              }),
            catch: (error) => error,
          }).pipe(Effect.tap(() => Effect.sync(() => kinds.forEach((kind) => changed[kind]()))))
        }),
        (subscription) => Effect.sync(() => void subscription.close().catch(() => {})),
        { interruptible: true },
      ).pipe(
        Effect.flatMap((subscription) => Effect.promise(() => subscription.closed)),
        Effect.scoped,
        Effect.andThen(Effect.fail(new Error("the server closed the listen stream"))),
        Effect.tapError((error) =>
          Effect.logWarning("MCP list change listener stopped", { server, error: safeDescription(error) }),
        ),
        Effect.retry(
          reopen.pipe(
            Schedule.setInputType<unknown>(),
            Schedule.while(({ input }) => !(input instanceof ProtocolError)),
          ),
        ),
        Effect.ignore,
        Effect.forkScoped,
      )
    }
    // A server whose event types change at runtime says so on a `subscriptions/listen` stream; relisting keeps each
    // type's mirrored headers current. Open streams keep running.
    const settings = client.getServerCapabilities()?.extensions?.[EVENTS]
    if (connection.events && isRecord(settings) && settings.listChanged === true) {
      // One scoped worker relists; changes that arrive while it runs collapse into one more relist.
      const changed = yield* Queue.sliding<void>(1)
      client.setNotificationHandler("notifications/events/list_changed", { params: AnyValue }, () => {
        Queue.offerUnsafe(changed, undefined)
      })
      yield* Queue.take(changed).pipe(Effect.andThen(listEvents()), Effect.ignore, Effect.forever, Effect.forkScoped)
      // The SDK's filter type predates Events; it sends the filter as given.
      const filter: Record<string, boolean> = { eventsListChanged: true }
      // Held for the connection's life: a listen the server ends or drops is reopened after a capped, jittered delay,
      // then relisted to catch changes missed while it was closed. A refusal is not retried. Closing never waits on
      // the server: opening aborts, and the cancellation is sent without waiting.
      yield* Effect.acquireRelease(
        Effect.tryPromise({
          try: (signal) => client.listen(filter, { timeout: catalog.timeout, signal }),
          catch: (error) => error,
        }),
        (subscription) => Effect.sync(() => void subscription.close().catch(() => {})),
        // Opening waits for the server's ack; without this, closing the connection would wait for it too.
        { interruptible: true },
      ).pipe(
        Effect.tap(() => Queue.offer(changed, undefined)),
        Effect.flatMap((subscription) => Effect.promise(() => subscription.closed)),
        Effect.scoped,
        Effect.andThen(Effect.fail(new Error("the server closed the listen stream"))),
        Effect.tapError((error) =>
          Effect.logWarning("MCP event list change listener stopped", { server, error: safeDescription(error) }),
        ),
        Effect.retry(
          reopen.pipe(
            Schedule.setInputType<unknown>(),
            Schedule.while(({ input }) => !(input instanceof ProtocolError)),
          ),
        ),
        Effect.ignore,
        Effect.forkScoped,
      )
    }
    return connection
  }

  const error = Cause.squash(exit.cause)
  // codepuppy(DESIGN-connector-local-reach §4.4): the second container of a server that ended at the probe did not come to be.
  if (isConnectorLaunchFailure(error))
    return yield* nameStartFailure(new ConnectError({ server, message: error.kind }), {
      code: launchFailureCode(error),
      reconnect: false,
      failure: error,
    })
  const cause = negotiated(error)
  // A server that refuses a token it just saw refreshed needs a new login; connecting again would refresh in a loop.
  if (
    cause instanceof UnauthorizedError ||
    cause instanceof InsufficientScopeError ||
    // codepuppy(#1563): without a provider (`oauth: false`, a header key) there is no login to ask for; named `auth` below.
    (options.authProvider && cause instanceof SdkHttpError && cause.code === SdkErrorCode.ClientHttpAuthentication)
  )
  {
    if (cause instanceof InsufficientScopeError) requestStepUp(options.authProvider, cause.requiredScope) // codepuppy(I-01)
    return yield* new NeedsAuthError({ server, message: cause.message })
  }
  if (error instanceof UnsupportedProtocolVersionError)
    return yield* nameStartFailure(
      new ConnectError({
        server,
        message: `${error.message}; the server supports ${error.supported.join(", ")}. Set "protocol" for this server to one of those or to "legacy".`,
      }),
      { code: "protocol", reconnect: false }, // codepuppy(#1563)
    )
  const connectError = new ConnectError({
    server,
    message: target.type === "local" && lastError && STDIO_EXIT.test(lastError) ? lastError : safeExplain(error), // codepuppy(#1645): body-free, it becomes the failed status
    refusal: missing(cause) ? "missing" : repeats(cause) ? undefined : "answered",
  })
  if (target.type === "attached") return yield* connectError
  return yield* nameStartFailure(
    connectError,
    startFailure(
      error,
      target.type === "local" && options.prepared
        ? { type: "local", command: options.prepared.command }
        : target.config,
    ), // codepuppy(#1563)
  )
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

const decodeMethodNotFound = Schema.decodeUnknownOption(
  Schema.fromJsonString(Schema.Struct({ error: Schema.Struct({ code: Schema.Literal(-32601) }) })),
)

// A failed auto probe wraps the error it hit.
function negotiated(error: unknown): unknown {
  if (error instanceof SdkError && error.code === SdkErrorCode.EraNegotiationFailed && error.cause !== undefined)
    return negotiated(error.cause)
  return error
}

// The server isn't there: a local command or working directory that doesn't exist, or a URL that answers 404 or 410.
function missing(error: unknown): boolean {
  return (
    (PlatformError.isPlatformError(error) && error.reason._tag === "NotFound") ||
    (error instanceof SdkHttpError && (error.status === 404 || error.status === 410))
  )
}

// Connecting again would fail the same way: the server could not be spawned or reached, did not answer in
// time, is overloaded or down for now, or refused this client's access.
function repeats(error: unknown): boolean {
  return (
    (error instanceof SdkError && error.code === SdkErrorCode.RequestTimeout) ||
    // Refused credentials, even without OAuth: any connection with them would be refused the same way.
    (error instanceof SdkHttpError && (error.status === 401 || error.status === 403)) ||
    // The authorization server could not refresh the token for now; see McpOAuth.
    (error instanceof OAuthError && error.code === OAuthErrorCode.TemporarilyUnavailable) ||
    isTransient(error) ||
    PlatformError.isPlatformError(error)
  )
}

// Legacy sends the plain initialize handshake with no discover probe.
function negotiation(protocol: ConfigMCP.Protocol, timeoutMs: number): VersionNegotiationOptions | undefined {
  if (protocol === "legacy") return undefined
  // Fail fast on servers that never answer the probe; stdio then falls back in place, HTTP through `negotiate`.
  if (protocol === "auto") return { mode: "auto", probe: { timeoutMs } }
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
    if (!task.success) return { isError: true, blocks: [], content: [{ type: "text", text: `The server returned an invalid background task handle: ${task.error.message}` }] }
    return { isError: false, blocks: [], content: [], task: task.data }
  }
  return {
    isError: result.isError === true,
    structured: result.structuredContent,
    ...(isRecord(result._meta) ? { meta: result._meta } : {}),
    blocks: result.content,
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
      // codepuppy(#1885): Skills over MCP and Tasks are advertised on modern connections only.
      const { extensions, ...rest } = request.params.capabilities
      const kept = isRecord(extensions)
        ? Object.fromEntries(Object.entries(extensions).filter(([id]) => id !== McpSkills.EXTENSION && id !== McpTasks.EXTENSION))
        : {}
      const capabilities = Object.keys(kept).length > 0 ? { ...rest, extensions: kept } : rest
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

// SEP-2243 `x-mcp-header` mirroring, which the SDK applies to tool calls but does not export for other requests.
type HeaderParam = { readonly path: ReadonlyArray<string>; readonly header: string }
const HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/
const HEADER_TYPES = new Set(["string", "integer", "boolean"])
// Subschemas a properties-only chain never passes through; an annotation under one invalidates the schema.
const UNREACHABLE = new Set([
  "items",
  "prefixItems",
  "contains",
  "additionalProperties",
  "unevaluatedProperties",
  "unevaluatedItems",
  "propertyNames",
  "patternProperties",
  "dependentSchemas",
  "oneOf",
  "anyOf",
  "allOf",
  "not",
  "if",
  "then",
  "else",
  "$defs",
  "definitions",
])

/** The annotated arguments of an input schema, or why its annotations are invalid. */
function headerParams(schema: unknown): HeaderParam[] | string {
  const params: HeaderParam[] = []
  const seen = new Set<string>()
  const visit = (node: unknown, path: string[], reachable: boolean): string | undefined => {
    if (Array.isArray(node)) return node.map((child) => visit(child, path, false)).find(Boolean)
    if (!isRecord(node)) return undefined
    const header = node["x-mcp-header"]
    if (header !== undefined) {
      const at = path.join(".") || "<root>"
      if (!reachable || path.length === 0)
        return `${at}: x-mcp-header is only allowed on a property reached through properties`
      if (typeof header !== "string" || !HEADER_TOKEN.test(header))
        return `${at}: x-mcp-header is not a valid header name`
      if (typeof node.type !== "string" || !HEADER_TYPES.has(node.type))
        return `${at}: x-mcp-header needs a string, integer or boolean type`
      if (seen.has(header.toLowerCase())) return `${at}: x-mcp-header ${header} is declared twice`
      seen.add(header.toLowerCase())
      params.push({ path, header })
    }
    if (isRecord(node.properties))
      for (const [key, child] of Object.entries(node.properties)) {
        const fault = visit(child, [...path, key], reachable)
        if (fault) return fault
      }
    for (const [key, child] of Object.entries(node)) {
      if (!UNREACHABLE.has(key)) continue
      const fault = visit(
        isRecord(child) && /^(patternProperties|dependentSchemas|\$defs|definitions)$/.test(key)
          ? Object.values(child)
          : child,
        path,
        false,
      )
      if (fault) return fault
    }
    return undefined
  }
  return visit(schema, [], true) ?? params
}

/** `Mcp-Param-*` headers for the annotated arguments that hold a primitive value. */
function paramHeaders(params: ReadonlyArray<HeaderParam>, args: unknown) {
  return Object.fromEntries(
    params.flatMap((param) => {
      const value = param.path.reduce<unknown>((node, key) => (isRecord(node) ? node[key] : undefined), args)
      const text =
        typeof value === "string"
          ? value
          : typeof value === "boolean" ||
              (typeof value === "number" &&
                Number.isFinite(value) &&
                (!Number.isInteger(value) || Number.isSafeInteger(value)))
            ? String(value)
            : undefined
      if (text === undefined) return []
      // Values that are not plain visible ASCII, or would be read as the sentinel, travel as base64.
      const plain =
        text !== "" && text === text.trim() && /^[\t\x20-\x7e]*$/.test(text) && !/^=\?base64\?.*\?=$/.test(text)
      return [[`Mcp-Param-${param.header}`, plain ? text : `=?base64?${Buffer.from(text).toString("base64")}?=`]]
    }),
  )
}

/** Fails closed: a schema that can't be compiled gives undefined. Never coerces or strips fields. */
function matcher(schema: Record<string, unknown>) {
  const codec = codecFor(schema)
  if (!codec) return undefined
  const decode = Schema.decodeUnknownOption(codec, { onExcessProperty: "error" })
  return (value: unknown) => Option.isSome(decode(value))
}
