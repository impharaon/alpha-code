import { pluginMcpFetch } from "@opencode/util/codepuppy-plugin-mcp" // codepuppy(#1776): private per-instance proxy capability
export * as McpConnection from "./connection.js"

import type { OAuthClientProvider } from "@modelcontextprotocol/client"
import type { Mcp } from "@opencode/schema/mcp"
import { Cause, Effect, Exit, Scope } from "effect"
import { FetchHttpClient } from "effect/http"
import { Environment } from "../environment/index.js"
import { KeyedMutex } from "../effect/keyed-mutex.js"
import type { McpClient } from "./client.js"
import { createConnectorLaunchAttempt, ConnectorPreparationProgress } from "./codepuppy-connector-diagnostic.js"
import {
  isConnectorLaunchFailure,
  type ConnectorLaunchFailure,
  type ConnectorLaunchHost,
  type DeclaredFirstParty,
  type LauncherEnvironment,
  type LaunchIdentity,
  type LocalReachGrant,
  type PackageLaunch,
  type PreparedLaunch,
  type RuntimeDependencyFacts,
} from "@opencode/util/codepuppy-connector-launch"
import { McpStdio } from "./stdio.js"
import { startPermits, type StartFailure } from "./codepuppy-startup.js" // codepuppy(#1563)

export type Failure = Extract<Mcp.Status, { readonly status: "failed" | "needs_auth" }>

/** A catalog the server can change: its tools, prompts or resources. */
export type Kind = "tools" | "prompts" | "resources"

// Unshared connections to one remote endpoint, from any number of Locations, take turns at their
// handshake so the endpoint does not receive a startup burst.
const endpointLoads = KeyedMutex.makeUnsafe<string>()

/**
 * What a connection reports to its owner. Each runs inline, in order, so the owner can keep its own
 * state and publish in step with the connection.
 */
export interface Events {
  /** An attempt is about to connect. */
  readonly connecting: Effect.Effect<void>
  /** The attempt connected and listed its tools. */
  readonly connected: Effect.Effect<void>
  /** `answered` is true when the server was reached but refused or broke the handshake. */
  // codepuppy(#1563): `cause` names why (codepuppy-startup.ts) and whether a background reconnect may help.
  readonly failed: (failure: Failure, answered: boolean, cause?: StartFailure) => Effect.Effect<void>
  /** The attempt ended, however it ended. */
  readonly settled: Effect.Effect<void>
  /** The live connection closed on its own. Runs under the lock; the owner decides how to stop. */
  readonly closed: (reason: string) => Effect.Effect<void>
  /** A catalog changed: the server said so, or the connection was torn down and every catalog emptied. */
  readonly changed: (kind: Kind) => Effect.Effect<void>
  /**
   * Shared connections only: the server negotiated an older protocol than 2026-07-28, so the attempt closed
   * right after the handshake, without listing tools. Reported instead of `connected` or `failed`.
   */
  readonly legacy?: (version: string | undefined) => Effect.Effect<void>
}

export interface Input {
  readonly name: string
  readonly config: Mcp.ServerConfig
  readonly directory: string
  /**
   * Serves several Locations: it answers no `roots/list`, since no one directory owns it, and skips the
   * per-endpoint handshake turn, since it is already the only connection for its key.
   */
  readonly shared?: boolean
  readonly clientInfo?: { readonly name: string; readonly version: string }
  /** Read on every attempt, so a credential change applies to the next one. */
  readonly authProvider: Effect.Effect<OAuthClientProvider | undefined>
  readonly elicitation: McpClient.ElicitationHandler
  /** A stdio server is spawned on this execution plane. */
  readonly environment: Environment.Interface
  /** A remote server is reached with this fetch. */
  readonly fetch: typeof globalThis.fetch
  /** Each attempt's scope is forked from this one. */
  readonly scope: Scope.Scope
  /** Serializes lifecycle work. Callbacks and recovery take it; `start` and `stop` expect the caller to hold it. */
  readonly lock: <A, E>(effect: Effect.Effect<A, E>) => Effect.Effect<A, E>
  /** Runs callbacks from the live connection. */
  readonly callbacks: (effect: Effect.Effect<void>) => unknown
  /** Runs recovery that a background request triggered. */
  readonly fork: (effect: Effect.Effect<void>) => unknown
  readonly events: Events
  /** Trusted Code Puppy context, constructed by the sidecar controller, never MCP config. */
  readonly localLaunch?: {
    readonly sidecarGeneration: string
    readonly runtimeRoot: string
    readonly secrets: readonly string[]
    readonly host: ConnectorLaunchHost
    readonly firstParty?: { launchers: LauncherEnvironment; declaration: DeclaredFirstParty }
    readonly packagePreparation?: (input: {
      identity: LaunchIdentity
      runtimeDep: RuntimeDependencyFacts
      preparing: Effect.Success<ReturnType<typeof createConnectorLaunchAttempt>>["preparing"]
    }) => Effect.Effect<PackageLaunch, ConnectorLaunchFailure, Environment.Service | Scope.Scope>
  }
}

export interface Catalog {
  readonly resources: ReadonlyArray<McpClient.Resource>
  readonly templates: ReadonlyArray<McpClient.ResourceTemplate>
}

/** One server connection, reconnected in place, with the catalogs it listed. */
export interface Connection {
  readonly client: McpClient.Connection | undefined
  /** The server's tool list as listed. Each refresh replaces the array. */
  readonly tools: ReadonlyArray<McpClient.Tool> | undefined
  readonly prompts: ReadonlyArray<McpClient.Prompt> | undefined
  /** Connects and lists tools; a failure is reported through `failed`. */
  readonly start: Effect.Effect<void>
  readonly stop: Effect.Effect<void>
  /**
   * Runs a request against `client` and, if that request observed a session expiry, reconnects and
   * runs it once more against the replacement. Any other failure passes through.
   */
  readonly recovering: <A, E extends Error>(
    client: McpClient.Connection,
    run: (client: McpClient.Connection) => Effect.Effect<A, E>,
  ) => Effect.Effect<A, E>
  readonly catalog: (client: McpClient.Connection) => Effect.Effect<Catalog, Error>
}

export function make(input: Input): Connection {
  const state: {
    scope?: Scope.Closeable
    client?: McpClient.Connection
    tools?: ReadonlyArray<McpClient.Tool>
    prompts?: ReadonlyArray<McpClient.Prompt>
    attempt?: Effect.Success<ReturnType<typeof createConnectorLaunchAttempt>>
  } = {}

  // Runs a connection callback under the lock, dropping it if the connection is no longer the live
  // client, so late SDK callbacks cannot commit obsolete state.
  const whenLive =
    (client: McpClient.Connection) =>
    <E>(effect: Effect.Effect<void, E>) =>
      input.callbacks(
        Effect.suspend(() => (state.client === client ? effect : Effect.void)).pipe(input.lock, Effect.ignore),
      )

  const refreshTools = (client: McpClient.Connection) =>
    client.tools().pipe(
      Effect.map((tools) => {
        state.tools = tools
      }),
    )

  const refreshPrompts = (client: McpClient.Connection) =>
    client.prompts().pipe(
      Effect.orElseSucceed(() => []),
      Effect.map((prompts) => {
        state.prompts = prompts
      }),
      Effect.andThen(input.events.changed("prompts")),
    )

  // Re-establishes a connection whose HTTP session the server dropped, unless another path already
  // replaced it while this one waited for the lock.
  const recover = (client: McpClient.Connection) =>
    Effect.gen(function* () {
      if (state.client !== client) return
      yield* Effect.logInfo("mcp session expired, reconnecting", { server: input.name })
      yield* stop
      yield* start
    }).pipe(input.lock)

  const recovering = <A, E extends Error>(
    client: McpClient.Connection,
    run: (client: McpClient.Connection) => Effect.Effect<A, E>,
  ) =>
    run(client).pipe(
      Effect.catchIf(
        // The client module is loaded lazily, so match the tagged error by tag rather than class.
        (error) => "_tag" in error && error._tag === "MCP.SessionExpiredError",
        (error) => recover(client).pipe(Effect.flatMap(() => (state.client ? run(state.client) : Effect.fail(error)))),
      ),
    )

  const watch = (client: McpClient.Connection) => {
    const live = whenLive(client)
    client.onClose((reason) =>
      live(
        (state.attempt?.failed({ kind: "unknown", detail: reason }) ?? Effect.void).pipe(
          Effect.andThen(input.events.closed(reason)),
        ),
      ),
    )
    // Background refreshes (list-changed) can observe the expiry too; they do not retry, so
    // reconnect here for them. Foreground calls reconnect through `recovering`.
    client.onSessionExpired(() => input.fork(recover(client)))
    client.onToolsChanged(() => live(refreshTools(client).pipe(Effect.andThen(input.events.changed("tools")))))
    client.onPromptsChanged(() => live(refreshPrompts(client)))
    client.onResourcesChanged(() => live(input.events.changed("resources")))
  }

  const start: Effect.Effect<void> = Effect.suspend(() =>
    Effect.gen(function* () {
      yield* input.events.connecting
      // Checked before the OAuth provider is built, which parses the URL too.
      if (input.config.type === "remote" && !URL.canParse(input.config.url))
        return yield* input.events.failed(
          { status: "failed", error: `Invalid MCP server URL: ${input.config.url}` },
          false,
        )
      const scope = yield* Scope.fork(input.scope)
      state.scope = scope
      const launch = input.config.type === "local" ? input.localLaunch : undefined
      const attempt = launch
        ? yield* createConnectorLaunchAttempt({
            identity: { directory: input.directory, server: input.name, attempt: crypto.randomUUID() },
            sidecarGeneration: launch.sidecarGeneration,
            requestedCommand: input.config.type === "local" ? input.config.command : [],
            cwd:
              input.config.type === "local" ? McpStdio.resolveCwd(input.directory, input.config.cwd) : input.directory,
            runtimeRoot: launch.runtimeRoot,
            secrets: launch.secrets,
            changed: launch.host.changed,
          }).pipe(Effect.provideService(Environment.Service, input.environment))
        : undefined
      state.attempt = attempt
      const fetch = input.config.type === "remote" ? pluginMcpFetch(input.name, input.config.url, input.fetch, input.config.transport ?? "http") : input.fetch
      const authProvider = yield* input.authProvider.pipe(Effect.provideService(FetchHttpClient.Fetch, fetch))
      const { McpClient } = yield* Effect.promise(() => import("./client.js"))
      // List tools as part of connect so a failure here marks the server failed rather than
      // leaving it connected with a silently empty tool list and no path to recover. A shared connection
      // decides first: it can only be shared on 2026-07-28, so an older server is never asked to list.
      const config = input.config
      const result = yield* Effect.gen(function* () {
        // codepuppy(DESIGN-connector-local-reach §4.4): an installed container entry is run by main; its channel is the transport.
        // It needs no docker program, no package preparation and no local reach grant. Released with the attempt.
        const container =
          launch?.host.container && attempt && config.type === "local"
            ? yield* Effect.acquireRelease(
                Effect.tryPromise({
                  try: () => launch.host.container!(attempt.identity, { command: config.command, environment: config.environment ?? {} }),
                  catch: (error): ConnectorLaunchFailure => (isConnectorLaunchFailure(error) ? error : { kind: "unknown", detail: String(error) }),
                }),
                (started) => Effect.sync(() => started?.release()),
              )
            : undefined
        if (container) attempt!.preparing("packages", { unit: "activity", detail: "Preparing container" })
        const runtimeDep =
          !container && launch && attempt
            ? yield* Effect.tryPromise({
                try: () => launch.host.runtimeDependencies(attempt.identity),
                catch: (error): ConnectorLaunchFailure => ({ kind: "unknown", detail: String(error) }),
              })
            : undefined
        if (runtimeDep?.missing[0])
          return yield* Effect.fail({ kind: "dependency", program: runtimeDep.missing[0] } as const)
        if (!container && launch && config.type === "local") {
          const cwd = yield* Environment.typeFollowing(
            input.environment.files,
            McpStdio.resolveCwd(input.directory, config.cwd),
          ).pipe(Effect.catchTag("Environment.NotFound", () => Effect.succeed(undefined)))
          if (cwd !== "directory") return yield* Effect.fail({ kind: "workspace", reason: "missing" } as const)
        }
        const firstParty = launch?.firstParty
        if (firstParty && config.type === "local" && config.command[0] === firstParty.launchers.node) {
          attempt!.preparing("launcher", { unit: "activity", detail: "Verifying bundled Node" })
          const assets = yield* Effect.tryPromise({
            try: () => launch!.host.resolveAssets(),
            catch: (error): ConnectorLaunchFailure => ({ kind: "unknown", detail: String(error) }),
          })
          if (assets.node !== firstParty.launchers.node)
            return yield* Effect.fail({
              kind: "unknown",
              detail: "Bundled Node changed during connector preparation",
            } as const)
        }
        if (!container && launch?.packagePreparation)
          attempt!.preparing("packages", { unit: "activity", detail: "Preparing connector packages" })
        const packaged = !container && launch?.packagePreparation
          ? yield* launch.packagePreparation({
              identity: attempt!.identity,
              runtimeDep: runtimeDep!,
              preparing: attempt!.preparing,
            }).pipe(Effect.provideService(ConnectorPreparationProgress, attempt!.preparing))
          : undefined
        // codepuppy(DESIGN-connector-local-reach §4.4): the one place a local launch's reach grant is issued — for the exact argv
        // about to be spawned (a package runner's prepared command or a native command as configured), ended with the attempt.
        const grant: LocalReachGrant | undefined =
          !container && launch?.host.reach && attempt && config.type === "local"
            ? yield* Effect.acquireRelease(
                Effect.tryPromise({
                  try: () => {
                    const argv = packaged?.command ?? config.command
                    return launch.host.reach!(attempt.identity, { command: config.command, environment: config.environment ?? {} }, [argv[0]!, ...argv.slice(1)])
                  },
                  catch: (error): ConnectorLaunchFailure => ({ kind: "unknown", detail: String(error) }),
                }),
                (issued) => Effect.sync(() => issued?.revoke()),
              )
            : undefined
        const prepared: PreparedLaunch | undefined = container?.launch ?? (packaged && grant ? { ...packaged, environment: { ...packaged.environment, ...grant.environment } } : packaged || undefined)
        yield* attempt?.connecting ?? Effect.void
        return yield* McpClient.connect({
          server: input.name,
          config,
          directory: input.directory,
          authProvider,
          elicitation: input.elicitation,
          clientInfo: input.clientInfo,
          roots: !input.shared,
          prepared,
          ...(grant && !packaged ? { grantEnvironment: grant.environment } : {}),
          managedFirstParty:
            firstParty && attempt && config.type === "local"
              ? {
                  declaration: firstParty.declaration,
                  binding: {
                    identity: attempt.identity,
                    sidecarGeneration: launch!.sidecarGeneration,
                    entry: { type: "local", command: config.command, environment: config.environment, cwd: config.cwd },
                    declarationSha256: firstParty.declaration.declarationSha256,
                    recipeSha256: firstParty.declaration.recipeSha256,
                  },
                }
              : undefined,
        }).pipe(
          Effect.flatMap(
            (client): Effect.Effect<{ client: McpClient.Connection; tools?: ReadonlyArray<McpClient.Tool> }, Error> =>
              input.shared && !client.modern
                ? Effect.succeed({ client })
                : client.tools().pipe(Effect.map((tools) => ({ client, tools }))),
          ),
          // codepuppy(#1563 AC5): at most four starts (spawn or connect, handshake, tools/list) at once, process-wide.
          startPermits.withPermit,
          (effect) => (config.type === "remote" && !input.shared ? endpointLoads.withLock(config.url)(effect) : effect),
        )
      }).pipe(
        Effect.provideService(Environment.Service, attempt?.environment ?? input.environment),
        Effect.provideService(FetchHttpClient.Fetch, fetch),
        Scope.provide(scope),
        Effect.onInterrupt(() => attempt?.disabled ?? Effect.void),
        Effect.exit,
      )
      if (Exit.isSuccess(result) && !result.value.tools) {
        yield* Scope.close(scope, Exit.void)
        state.scope = undefined
        return yield* input.events.legacy?.(result.value.client.protocolVersion) ?? Effect.void
      }
      if (Exit.isSuccess(result)) {
        state.client = result.value.client
        state.tools = result.value.tools
        state.prompts = []
        watch(result.value.client)
        yield* attempt?.connected ?? Effect.void
        yield* input.events.connected
        whenLive(result.value.client)(refreshPrompts(result.value.client))
        return
      }
      yield* Scope.close(scope, Exit.void)
      state.scope = undefined
      const error = Cause.squash(result.cause)
      // Preserve the facts named at the actual spawn/transport boundary. Public status
      // keeps its existing short code; the attempt's row consumes this same detailed cause.
      const cause: StartFailure = isConnectorLaunchFailure(error)
        ? {
            code:
              error.kind === "dependency"
                ? "dependency_missing"
                : error.kind === "workspace" && error.reason === "missing"
                  ? "workspace_missing"
                  : error.kind === "workspace" && error.reason === "not-git" // codepuppy(#2000): a distinct reason, not a spawn failure
                    ? "workspace_not_git"
                    : "spawn_failed",
            reconnect: false,
            failure: error,
          }
        : error instanceof McpClient.NeedsAuthError
          ? { code: "auth", reconnect: false, failure: { kind: "auth", service: input.name } }
          : error instanceof McpClient.ConnectError && error.code !== undefined
            ? { code: error.code, reconnect: error.reconnect === true, failure: error.failure }
            : McpClient.startFailure(error, config)
      const failure = isConnectorLaunchFailure(error)
        ? error
        : (cause.failure ?? { kind: "unknown" as const, detail: McpClient.safeDescription(error) })
      yield* attempt?.failed(failure) ?? Effect.void
      yield* input.events.failed(
        error instanceof McpClient.NeedsAuthError
          ? { status: "needs_auth", error: error.message }
          : {
              status: "failed",
              error: isConnectorLaunchFailure(error) ? error.kind : McpClient.safeDescription(error),
            }, // codepuppy(#1645): no remote body
        error instanceof McpClient.ConnectError && error.answered === true,
        // codepuppy(#1563): connect failures arrive named by the client; a tools/list failure is named here.
        cause,
      )
    }).pipe(
      Effect.ensuring(input.events.settled),
      Effect.annotateLogs({ server: input.name, directory: input.directory, connectionID: crypto.randomUUID() }),
    ),
  )

  const stop = Effect.gen(function* () {
    const scope = state.scope
    if (!scope) return
    state.scope = undefined
    yield* state.attempt?.disabled ?? Effect.void
    state.client = undefined
    state.tools = undefined
    state.prompts = undefined
    yield* Scope.close(scope, Exit.void)
    yield* input.events.changed("tools")
    yield* input.events.changed("resources")
    yield* input.events.changed("prompts")
  })

  return {
    get client() {
      return state.client
    },
    get tools() {
      return state.tools
    },
    get prompts() {
      return state.prompts
    },
    start,
    stop,
    recovering,
    catalog: (client) =>
      recovering(client, (client) =>
        Effect.all(
          {
            resources: client.resources(),
            // Some servers declare resources without implementing template listing.
            templates: client.resourceTemplates().pipe(Effect.orElseSucceed(() => [])),
          },
          { concurrency: "unbounded" },
        ),
      ),
  }
}
