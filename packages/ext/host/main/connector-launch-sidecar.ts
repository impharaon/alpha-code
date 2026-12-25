import { readFileSync } from "node:fs"
import { readFile } from "node:fs/promises"
import { isDeepStrictEqual } from "node:util"
import {
  connectorDiagnosticTranscript,
  createPinnedFileRequester,
  isAppEndpoints,
  isConnectorLaunchDiagnostic,
  isCuaHostGrant,
  isRuntimeDependencyFacts,
  parseConnectorLaunchMainMessage,
  type AppEndpointsV1,
  type ConnectorChannel,
  type ConnectorEgressEvidence,
  type ConnectorLaunchApi,
  type ConnectorLaunchFailure,
  type ConnectorLaunchHost,
  type ConnectorLaunchHostRequest,
  type ConnectorLaunchRequest,
  type ConnectorLaunchSidecarMessage,
  type LauncherEnvironment,
  type LaunchIdentity,
  type LocalReachGrant,
  type PinnedFileCancel,
  type PinnedFileRequest,
} from "../../../util/src/codepuppy-connector-launch"
import type { LocalReach } from "./execution-spawn-floor"
import type { EntryV2, Text } from "@codepuppy/kernel"
import type { ExtensionRuntimeSnapshotV1 } from "../shared/extension-runtime-snapshot"
import { packageMcpDefinition, WORKSPACE_SLOT } from "../shared/plugin-mcp-config"
import type { McpConfigLeafV1 } from "../shared/plugin-install"
import { generationBootstrap } from "./fork-bootstrap"
import { declaredFirstPartyBinding } from "../../../core/src/mcp/codepuppy-first-party-mcp"
import { COMPUTER_USE_MCP_NAME, COMPUTER_USE_PACKAGE_ID } from "../shared/computer-use-service"

type StdioEntry = Extract<EntryV2, { kind: "mcp"; transport: "stdio" }>
type InstalledPackage = ExtensionRuntimeSnapshotV1["packages"][number]
/** A declared text made only of literal parts; undefined when it has a binding (its value depends on settings and secrets). */
const literal = (text: Text) => (text.every((part) => typeof part === "string") ? text.join("") : undefined)
/** Variables the app adds to a package connector's environment: plugin root and data, option values, skill directory. */
const APP_VARIABLE = /^CLAUDE_(?:PLUGIN_ROOT|PLUGIN_DATA|SKILL_DIR|PLUGIN_OPTION_.+)$/
/** Where the entry's own secret or option value goes in its rendered launch; an exec argument or variable never holds NUL. */
const OPEN = "\0"
const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
/** The requested value is the declared one, each open part standing for any resolved value. */
const fits = (declared: string, requested: string | undefined) =>
  requested !== undefined && new RegExp("^" + declared.split(OPEN).map(escapeRegExp).join("[\\s\\S]*") + "$").test(requested)

/**
 * #2000: the configured launch is the installed entry's own — its definition as main renders it for the engine, word for word and
 * variable for variable, and no variable beyond its own, the forwarded ones and the app's. Every literal, path and executable is
 * the installed package's (a `${pluginRoot}` script is that package's file); only the entry's own secret and option values take
 * the engine's resolved value (ruling S4: an app connector that also needs a key keeps its reach). A same-named definition that
 * replaced the command or environment (a user's or project's `mcp.servers` leaf) is not the entry's own. A global package's
 * project directory is main's user data in the config file and the session's directory when activated; either is its own. A
 * global bundled package's `{workspace}` slot is its own as the slot or as the session's directory, bound or filled at spawn (#2018).
 */
function launchesAsDeclared(pkg: InstalledPackage, entry: StdioEntry, hostName: string, identity: { directory: string }, requested: ConnectorLaunchRequest): boolean {
  const bootstrap = generationBootstrap()
  const userData = bootstrap?.paths.userData ?? identity.directory
  const projectDirs = pkg.scope === "global" ? [...new Set([userData, identity.directory])] : [pkg.scope.projectPath]
  const forwarded = new Set((entry.forwardEnvironment ?? []).map((variable) => variable.name))
  if (!Object.keys(requested.environment).every((key) => Object.hasOwn(entry.environment, key) || forwarded.has(key) || APP_VARIABLE.test(key))) return false
  return projectDirs.some((projectDir) => {
    let declared: McpConfigLeafV1
    try {
      declared = packageMcpDefinition(userData, pkg, entry, hostName, projectDir, bootstrap, { resolveSecret: () => OPEN, resolveOption: () => OPEN })
    } catch {
      return false
    }
    return (
      declared.type === "local" &&
      declared.command.length === requested.command.length &&
      declared.command.every((word, index) => fits(word, requested.command[index]) || (word === WORKSPACE_SLOT && requested.command[index] === identity.directory)) &&
      Object.entries(declared.environment ?? {}).every(([key, value]) => fits(value, requested.environment[key]))
    )
  })
}

/**
 * DESIGN-computer-use §4.2: the launch is the bundled computer-use bridge — the installed `package:computer-use` entry, launched as
 * it declares, and its command, environment and protected files match this generation's first-party declaration (the same check
 * that mints its identity in the engine). Only that launch receives the host's endpoint and token.
 */
/** One reader for the process, so fileSha256 hashes each protected file once per version (#2000 F7). */
const readProtected = (file: string) => readFileSync(file)
function computerUseBridge(pkg: InstalledPackage, entry: StdioEntry, requested: ConnectorLaunchRequest, launchers: LauncherEnvironment): boolean {
  if (pkg.provider !== "bundled" || pkg.packageId !== COMPUTER_USE_PACKAGE_ID || entry.sourceName !== COMPUTER_USE_MCP_NAME) return false
  const manifest = generationBootstrap()?.paths.officeMcpManifest
  const binding = declaredFirstPartyBinding(COMPUTER_USE_MCP_NAME, { type: "local", command: requested.command, environment: requested.environment }, manifest, readProtected, undefined, launchers)
  return binding !== undefined && requested.command.some((word) => /[\\/]cua-mcp[\\/]server\.js$/.test(word))
}

/**
 * The installed, enabled local connector entry of this launch's server (its host name in this workspace) and its package, from
 * main's current snapshot; undefined for a configured server of the same name, a disabled entry or another project's package.
 */
export function installedLocalEntry(snapshot: ExtensionRuntimeSnapshotV1 | undefined, server: { directory: string; server: string }): { pkg: InstalledPackage; entry: StdioEntry } | undefined {
  for (const pkg of snapshot?.packages ?? []) {
    if (pkg.scope !== "global" && pkg.scope.projectPath !== server.directory) continue
    for (const item of pkg.entries) {
      const entry = item.entry
      if (item.hostName === server.server && item.enabled && entry.kind === "mcp" && entry.transport === "stdio") return { pkg, entry }
    }
  }
}

/**
 * DESIGN-connector-local-reach §4.4: a container launch is the installed container entry's own — same length, every literal word
 * and literal variable value as installed (so the image is the installed pinned one). A bound word or variable (a secret or
 * option) takes the engine's resolved value: it only reaches the container's Cmd/Env, never a host process. The app's own
 * variables are dropped; any other variable makes it another launch. Returns the image arguments and variables, else undefined.
 */
function containerLaunchAsInstalled(entry: StdioEntry, requested: ConnectorLaunchRequest): { args: string[]; environment: Record<string, string> } | undefined {
  if (!entry.container || entry.command.length !== requested.command.length) return
  if (entry.command.some((word, index) => literal(word) !== undefined && literal(word) !== requested.command[index])) return
  if (Object.entries(entry.environment).some(([key, value]) => literal(value) !== undefined && requested.environment[key] !== literal(value))) return
  if (Object.keys(requested.environment).some((key) => !Object.hasOwn(entry.environment, key) && !APP_VARIABLE.test(key))) return
  const environment = Object.fromEntries(Object.keys(entry.environment).flatMap((key) => (requested.environment[key] === undefined ? [] : [[key, requested.environment[key]!]])))
  return { args: requested.command.slice(2), environment }
}

/** Docker Desktop, which a container connector waits for (`DOCKER_APP_ID` of main's container-connectors.ts). */
const DOCKER_APP = "com.docker.docker"

/** The container's channel over the MessagePort main transferred: JSON-RPC lines out, lines and the end in; early lines wait for a listener. */
type ChannelPort = { postMessage(message: unknown): void; on(event: "message", listener: (event: { data: unknown }) => void): void; on(event: "close", listener: () => void): void; start(): void; close(): void }
function portChannel(port: ChannelPort): ConnectorChannel {
  const early: string[] = []
  const messages: ((message: string) => void)[] = []
  const ends: ((end: { exitCode?: number; stderrTail: string }) => void)[] = []
  let ended: { exitCode?: number; stderrTail: string } | undefined
  let closed = false
  const finish = (end: { exitCode?: number; stderrTail: string }) => {
    if (ended) return
    ended = end
    for (const listener of ends) listener(end)
    port.close()
  }
  port.on("message", (event) => {
    const data = event.data as { message?: unknown; end?: { exitCode?: unknown; stderrTail?: unknown } } | undefined
    if (typeof data?.message === "string") {
      if (messages.length) for (const listener of messages) listener(data.message)
      else early.push(data.message)
    } else if (data?.end) finish({ ...(Number.isInteger(data.end.exitCode) ? { exitCode: Number(data.end.exitCode) } : {}), stderrTail: typeof data.end.stderrTail === "string" ? data.end.stderrTail : "" })
  })
  port.on("close", () => finish({ stderrTail: "" }))
  port.start()
  return {
    send: (message) => { if (!closed && !ended) port.postMessage({ message }) },
    close: () => {
      if (closed) return
      closed = true
      if (!ended) port.postMessage({ close: true })
    },
    onMessage: (listener) => {
      messages.push(listener)
      for (const message of early.splice(0)) listener(message)
    },
    onEnd: (listener) => (ended ? listener(ended) : void ends.push(listener)),
  }
}

/**
 * The sidecar's §4.7 ConnectorLaunchHost over its parentPort: one per generation, published before the engine starts. Data only
 * crosses the port; main keeps downloads, launcher assets, dependency facts and egress attribution. The diagnostic body stays here.
 */
export function createConnectorLaunchSidecarHost(input: {
  sidecarGeneration: string
  /** This generation's bootstrap descriptor; resolveAssets must return exactly it. */
  launchers: LauncherEnvironment
  post: (message: ConnectorLaunchSidecarMessage | PinnedFileRequest | PinnedFileCancel) => void
  /** Main's current extension snapshot: which installed entry a launch is (absent: no local reach and no container launches). */
  snapshot?: () => ExtensionRuntimeSnapshotV1 | undefined
  /** The process fence's one-launch grant (absent: no fence on this host). */
  floor?: (command: string, args: readonly string[], reach: LocalReach) => LocalReachGrant | undefined
}) {
  const files = createPinnedFileRequester(input.post, input.sidecarGeneration)
  const pending = new Map<number, { resolve: (value: unknown, ports?: readonly unknown[]) => void; reject: (error: Error) => void }>()
  /**
   * The app endpoints each server was last launched with (empty too), by workspace and server; what `bridgeCurrent` compares.
   * For a container that Docker was missing for, those of Docker as it failed.
   */
  const bridges = new Map<string, { identity: LaunchIdentity; bundleId: string; endpoints: AppEndpointsV1 }>()
  const serverKey = (server: { directory: string; server: string }) => JSON.stringify([server.directory, server.server])
  const evidence = new Map<string, ConnectorEgressEvidence[]>()
  let next = 0
  let closed = false
  const attempt = (identity: LaunchIdentity) => JSON.stringify([identity.directory, identity.server, identity.attempt])
  const notify = (message: ConnectorLaunchSidecarMessage) => {
    if (closed) return
    try {
      input.post(message)
    } catch {
      /* A stopped parent cannot receive notifications. */
    }
  }
  const request = (value: ConnectorLaunchHostRequest) => requestWithPorts(value).then(([result]) => result)
  const requestWithPorts = (value: ConnectorLaunchHostRequest) =>
    new Promise<[unknown, readonly unknown[]]>((resolve, reject) => {
      if (closed) return reject(new Error("connector launch host closed"))
      const id = ++next
      pending.set(id, { resolve: (result, ports) => resolve([result, ports ?? []]), reject })
      try {
        input.post({ type: "codepuppy.connector-launch.request", id, sidecarGeneration: input.sidecarGeneration, request: value })
      } catch (error) {
        pending.delete(id)
        reject(error instanceof Error ? error : new Error(String(error)))
      }
    })
  const appEndpoints = async (identity: LaunchIdentity, bundleId: string) => {
    const value = await request({ operation: "app-endpoints", identity, app: { bundleId } })
    if (!isAppEndpoints(value)) throw new Error("invalid app endpoints")
    return value
  }
  const sameEndpoints = (left: AppEndpointsV1, right: AppEndpointsV1) =>
    isDeepStrictEqual([...left.loopbackPorts].sort(), [...right.loopbackPorts].sort()) && isDeepStrictEqual([...left.unixSockets].sort(), [...right.unixSockets].sort())
  const snapshot = input.snapshot
  const floor = input.floor
  const host: ConnectorLaunchHost = {
    ensureFile: files.ensureFile,
    prepareFiles: files.prepareFiles,
    changed: (snapshot) => notify({ type: "codepuppy.connector-launch.changed", snapshot }),
    async runtimeDependencies(identity) {
      const facts = await request({ operation: "runtime-dependencies", identity })
      if (!isRuntimeDependencyFacts(facts)) throw new Error("invalid runtime dependency facts")
      return facts
    },
    async beginEgress(identity) {
      evidence.set(attempt(identity), [])
      const value = await request({ operation: "begin-egress", identity })
      const environment = value && typeof value === "object" && "proxyEnvironment" in value ? value.proxyEnvironment : undefined
      if (!environment || typeof environment !== "object" || Object.values(environment).some((item) => typeof item !== "string"))
        throw new Error("invalid egress attribution environment")
      return { proxyEnvironment: environment as Record<string, string> }
    },
    async egressEvidence(identity) {
      return [...(evidence.get(attempt(identity)) ?? [])]
    },
    endEgress(identity) {
      evidence.delete(attempt(identity))
      notify({ type: "codepuppy.connector-launch.end-egress", sidecarGeneration: input.sidecarGeneration, identity })
    },
    async resolveAssets() {
      const assets = await request({ operation: "resolve-assets" })
      if (!isDeepStrictEqual(assets, input.launchers)) throw new Error("bundled launchers differ from this generation's descriptor")
      return input.launchers
    },
    ...(snapshot
      ? {
          /**
           * §4.4: main's state directory for every local launch (ruling S1: an app's connection file is found whether or not
           * the entry declares the app); for the installed entry's own launch, also the declared ports plus the app's open
           * endpoints now, for exactly this launch. The endpoints are recorded.
           */
          async reach(identity, requested, launch) {
            const environment = { XDG_STATE_HOME: input.launchers.environment.XDG_STATE_HOME! }
            const installed = installedLocalEntry(snapshot(), identity)
            const entry = installed?.entry
            if (!installed || !entry || entry.container || !launchesAsDeclared(installed.pkg, entry, identity.server, identity, requested)) return { environment, revoke() {} }
            if (computerUseBridge(installed.pkg, entry, requested, input.launchers)) {
              const value = await request({ operation: "cua-host-grant", identity })
              if (!isCuaHostGrant(value)) throw new Error("invalid computer-use grant")
              const grant = value.unixSockets.length ? floor?.(launch[0], launch.slice(1), { loopbackPorts: [], unixSockets: value.unixSockets }) : undefined
              return {
                environment: { ...grant?.environment, ...environment, CODEPUPPY_CUA_ENDPOINT: value.endpoint, CODEPUPPY_CUA_TOKEN: value.token },
                revoke: () => {
                  grant?.revoke()
                  notify({ type: "codepuppy.connector-launch.cua-host-revoke", sidecarGeneration: input.sidecarGeneration, identity })
                },
              }
            }
            const endpoints = entry.appEndpoints ? await appEndpoints(identity, entry.appEndpoints.bundleId) : undefined
            if (entry.appEndpoints && endpoints) bridges.set(serverKey(identity), { identity, bundleId: entry.appEndpoints.bundleId, endpoints })
            else bridges.delete(serverKey(identity))
            const loopbackPorts = [...new Set([...(entry.loopbackPorts ?? []), ...(endpoints?.loopbackPorts ?? [])])].sort((a, b) => a - b)
            const unixSockets = [...new Set(endpoints?.unixSockets ?? [])]
            const grant = loopbackPorts.length || unixSockets.length ? floor?.(launch[0], launch.slice(1), { loopbackPorts, unixSockets }) : undefined
            return { environment: { ...grant?.environment, ...environment }, revoke: () => grant?.revoke() }
          },
          async bridgeCurrent(server) {
            const recorded = bridges.get(serverKey(server))
            if (!recorded) return true
            const entry = installedLocalEntry(snapshot(), server)?.entry
            if ((entry?.container ? DOCKER_APP : entry?.appEndpoints?.bundleId) !== recorded.bundleId) {
              bridges.delete(serverKey(server))
              return true
            }
            return sameEndpoints(recorded.endpoints, await appEndpoints(recorded.identity, recorded.bundleId))
          },
          /** §4.4: main runs the installed container entry; this side only checks the launch and wraps main's channel. */
          async container(identity, requested, { signal, asked } = { asked: false }) {
            if (requested.command[0] !== "docker") return undefined
            const entry = installedLocalEntry(snapshot(), identity)?.entry
            if (!entry?.container) return undefined
            const checked = containerLaunchAsInstalled(entry, requested)
            if (!checked) throw { kind: "unknown", detail: "launch differs from the installed container entry" } satisfies ConnectorLaunchFailure
            bridges.delete(serverKey(identity))
            await host.beginEgress(identity)
            let released = false
            const giveBack = () => {
              if (released) return
              released = true
              host.endEgress(identity)
              notify({ type: "codepuppy.connector-launch.container-release", sidecarGeneration: input.sidecarGeneration, identity })
            }
            // An image takes minutes; one nobody waits for any more is given back while main still makes it.
            signal?.addEventListener("abort", giveBack, { once: true })
            if (signal?.aborted) giveBack()
            const [started, ports] = await requestWithPorts({ operation: "container-start", identity, start: { image: entry.container.image, ...checked }, asked }).catch(async (error: unknown) => {
              signal?.removeEventListener("abort", giveBack)
              if (!released) host.endEgress(identity)
              const failure = containerFailure(error)
              // Docker is an application as any other a connector needs: what of it is open now, so that `bridgeCurrent` sees it come.
              const endpoints = failure.kind === "docker" ? await appEndpoints(identity, DOCKER_APP).catch(() => undefined) : undefined
              if (endpoints) bridges.set(serverKey(identity), { identity, bundleId: DOCKER_APP, endpoints })
              throw failure
            })
            signal?.removeEventListener("abort", giveBack)
            const port = ports[0] as ChannelPort | undefined
            const key = started && typeof started === "object" && "key" in started && typeof started.key === "string" ? started.key : undefined
            if (!port || !key || released) {
              port?.close()
              if (!released) host.endEgress(identity)
              throw { kind: "unknown", detail: released ? "container given back while it started" : "container start returned no channel" } satisfies ConnectorLaunchFailure
            }
            const channel = portChannel(port)
            return {
              launch: { runner: "container" as const, key, command: ["docker", entry.container.image, ...checked.args] as [string, ...string[]], channel },
              release: () => {
                if (!released) channel.close()
                giveBack()
              },
            }
          },
        } satisfies Pick<ConnectorLaunchHost, "reach" | "bridgeCurrent" | "container">
      : {}),
  }
  return {
    host,
    receive(value: unknown, ports?: readonly unknown[]): boolean {
      if (files.receive(value)) return true
      const message = parseConnectorLaunchMainMessage(value)
      if (!message) return false
      if (message.sidecarGeneration !== input.sidecarGeneration || closed) return true
      if (message.type === "codepuppy.connector-launch.reply") {
        const waiter = pending.get(message.id)
        pending.delete(message.id)
        if (message.ok) waiter?.resolve(message.value, ports)
        else waiter?.reject(new Error(message.detail))
        return true
      }
      // Evidence counts only for an attempt that began attribution here and has not ended.
      if (message.type === "codepuppy.connector-launch.egress-evidence") {
        evidence.get(attempt(message.evidence.identity))?.push(message.evidence)
        return true
      }
      void readDiagnostic(input.launchers.runtimeRoot, message.identity).then((result) =>
        notify({ type: "codepuppy.connector-launch.diagnostic.result", id: message.id, sidecarGeneration: input.sidecarGeneration, result }),
      )
      return true
    },
    close() {
      closed = true
      files.close()
      for (const waiter of pending.values()) waiter.reject(new Error("connector launch host closed"))
      pending.clear()
      evidence.clear()
      bridges.clear()
    },
  }
}

/** Main answers a failed container start with the failure's JSON as the detail; anything else is an unknown failure. */
function containerFailure(error: unknown): ConnectorLaunchFailure {
  const detail = error instanceof Error ? error.message : String(error)
  try {
    const parsed: unknown = JSON.parse(detail)
    if (parsed && typeof parsed === "object" && "kind" in parsed && (parsed.kind === "docker" || parsed.kind === "download" || parsed.kind === "unknown")) return parsed as ConnectorLaunchFailure
  } catch { /* not a structured failure */ }
  return { kind: "unknown", detail }
}

/** Only the file derived from this identity's attempt, and only if it is that attempt's own diagnostic. */
async function readDiagnostic(runtimeRoot: string, identity: LaunchIdentity): Promise<Awaited<ReturnType<ConnectorLaunchApi["diagnostic"]>>> {
  const transcriptFile = connectorDiagnosticTranscript(runtimeRoot, identity.attempt)
  // A missing or torn file is simply unavailable; every query still gets its one reply.
  const stored: unknown = await readFile(transcriptFile, "utf8")
    .then((text): unknown => JSON.parse(text))
    .catch(() => undefined)
  if (!isConnectorLaunchDiagnostic(stored) || stored.transcriptFile !== transcriptFile || !isDeepStrictEqual(stored.identity, identity))
    return { ok: false, error: "unavailable" }
  return {
    ok: true,
    value: {
      identity: stored.identity,
      requestedCommand: stored.requestedCommand,
      effectiveCommand: stored.effectiveCommand,
      cwd: stored.cwd,
      exitCode: stored.exitCode,
      signal: stored.signal,
      stderr: stored.stderr,
      stage: stored.stage,
      transcriptFile,
    },
  }
}
