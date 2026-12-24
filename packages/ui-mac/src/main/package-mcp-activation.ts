import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"
import { officialConnectorName } from "./official-connector-names"
import { officialConnectorCommandSource, officialConnectorGeneration, officialConnectorConfig } from "./official-connector-resources"
import { pluginMcpLoopback } from "@opencode/util/codepuppy-plugin-mcp"
import { bindPluginMcpProxy, revokePluginMcpProxy } from "./plugin-mcp-proxy"
import { canonicalJson, sha256Hex } from "./ext-manifest-v2"
import { basename, dirname, join } from "node:path"
import { bindPluginMcp, PluginMcpBindingError } from "../../../ext/host/shared/plugin-mcp-config"
import { readInstalledPluginSettings } from "../../../ext/host/shared/installed-plugin-settings"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { packageMcpDefinition, packageServerExtras, consumerSecretReference } from "../../../ext/host/shared/plugin-mcp-config"
import { generationBootstrap } from "../../../ext/host/main/fork-bootstrap"
import { collectMcpFileRefPaths } from "./codepuppy-mcp-secrets"
import { pluginEnvironment } from "./plugin-package-data"
import { Schema } from "effect"
import { ToolIdentity } from "@opencode/schema/tool-identity"
import { readFileSync, existsSync, statSync } from "node:fs"
import { resolveConnectorLeaf, type CodePuppyCredentials } from "@opencode/util/codepuppy-credentials"
import { readPackageAllowSet } from "../../../ext/src/gen-skill-paths"
import { managedMcpAllowedHere } from "../../../ext/src/package-scope"
import { projectDirectoryIdentity } from "../../../ext/src/project-config"
import { projectServerConfig } from "../../../ext/src/engine-transforms"
import type { EngineConnection } from "../../../ext/host/main/engine-authorization"
import { engineClient } from "./engine-client"
import { launchedByPackageRunner, RUNNER_FIRST_FETCH_STARTUP_MS } from "./engine-explicit-config"
import { mcpPluginTargetPath, readMcpLeafStrict, validateServer } from "./ext-config"
import { projectScopeIdentity } from "./packages-store/queries"
import { readPackageLedgerStateV1 } from "./packages-store/queries"
import { pluginPackageStoreKey, type PackageGraphV1 } from "../shared/installed-package-view"
import type { ConnectorAttemptV1, ExtensionConvergence, ExtensionTarget } from "../../../ext/host/shared/extension-status-projection"
import { credentialLayout, credentialFileIdentities, readCredentialTable, readRegularFileNoFollow } from "../../../ext/host/main/codepuppy-secret-files"

import { officialRuntimeParent } from "./official-connector-recipes"
import { officialAvailabilityPublished, settleOfficialConnectorCredential } from "./official-connector-resources"
import { credentialReferenceGuard, planCredentialStores } from "./process-fence-plan"
import { fenceRealpath } from "../../../ext/host/main/process-fence-profile"

/** `owner`:applyAt 这一处实际选中的已装包图、它的范围与图节点(C2);没有选中任何安装记录时缺席。 */
export type PackageMcpActivationV1 = { directory: string; name: string; status: string; detail?: string; owner?: { packageId: string; scopeKey: string; componentId: string } }

// 只收引擎观测到的终态与绑定失败(applyAt 记成 failed)。`unavailable` 是宿主自己没拿到观测(读取中断、定义读不出、引擎不在),不是连接失败。
const ATTEMPT_FAILED = new Set(["failed", "disabled", "needs_auth", "needs_client_registration"])

/**
 * C2 / AC-12:同一次收敛的结果按(包、范围、图节点)归到组件,同名的其它范围被筛掉。一处明确失败 ⇒ failed,原因只取观测带回的;
 * 至少一处、且全部都连上 ⇒ connected;其余(仍在连、本次没取得观测) ⇒ unconfirmed。
 */
export function connectorAttemptsOf(results: readonly PackageMcpActivationV1[], key: { packageId: string; scopeKey: string }, componentIds: readonly string[]): ConnectorAttemptV1[] {
  return componentIds.map((componentId) => {
    const mine = results.filter((result) => result.owner?.packageId === key.packageId && result.owner.scopeKey === key.scopeKey && result.owner.componentId === componentId)
    const failed = mine.find((result) => ATTEMPT_FAILED.has(result.status))
    if (failed) return { componentId, outcome: "failed", ...(failed.detail ? { reason: failed.detail } : {}) }
    return mine.length && mine.every((result) => result.status === "connected") ? { componentId, outcome: "connected" } : { componentId, outcome: "unconfirmed" }
  })
}

export type ManagedMcpConvergenceDeps = {
  purpose?: EnginePurpose
  root(): string
  awaitServer(): Promise<EngineConnection>
  /** Main's own Location; converged even before anything loaded it, next to every loaded Location. */
  directory(): string
  /** Code Puppy's userData: where the credential stores live (DESIGN-stored-credentials-fence §4.3). */
  userDataPath(): string
  /** Names only, never values: credential references this path refused to read (design §5). */
  log?(line: string): void
  /**
   * secrets design v3.6 §4.3.2 (b): resolves once every table push started before the call was acknowledged by its generation
   * (sidecar-credentials `credentialsPublished`). Awaited only on the enable path (R2 Minor).
   */
  credentialsPublished(): Promise<void>
}

/** MCP names of an installed package (by package ID) or of one standalone record (by record ID). */
export function managedMcpNamesOf(root: string, id: string): string[] {
  const state = readPackageLedgerStateV1(root, { sideEffectFree: true })
  if (!state.ok) return []
  const graphs = state.packageGraphs.filter((entry) => entry.packageId === id)
  const nodes = graphs.length ? graphs.flatMap(graph => [graph.root, ...graph.children]) : state.records.filter((record) => record.id === id)
  return nodes.filter((node) => node.kind === "mcp").map((node) => node.name)
}

type GraphNodes = Pick<PackageGraphV1, "packageId" | "root" | "children" | "effect">

/** #1994 §4.3.2:账本里的包 ID / 组件 ID ⇒ 有类型的包目标;认不出的 ID 不产生目标(不是「所有包」)。 */
export function extensionTargetsOf(graphs: readonly GraphNodes[], ids: readonly string[]): ExtensionTarget[] {
  return graphs.flatMap((graph) => {
    const nodes = [graph.root, ...graph.children]
    if (ids.includes(graph.packageId)) return [{ packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "", componentIds: [] }]
    const componentIds = nodes.filter((node) => ids.includes(node.componentId)).map((node) => node.componentId)
    return componentIds.length ? [{ packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "", componentIds }] : []
  })
}

/** #1994 §4.3.2:engine-ready 取全部适用连接器;reload / mutation 只取目标包(或其点名组件)的连接器;空目标 = 不收敛任何连接器。 */
export function packageMcpNamesFor(graphs: readonly GraphNodes[], convergence: ExtensionConvergence): string[] {
  const names = graphs.flatMap((graph) => {
    const mcp = [graph.root, ...graph.children].filter((node) => node.kind === "mcp")
    if (convergence.phase === "engine-ready") return mcp.map((node) => node.name)
    return convergence.targets
      .filter((target) => target.packageId === graph.packageId && target.scopeKey === (graph.effect?.projectPathHash ?? ""))
      .flatMap((target) => mcp.filter((node) => !target.componentIds.length || target.componentIds.includes(node.componentId)).map((node) => node.name))
  })
  return [...new Set(names)]
}

/** #2000 F3:一轮收敛到哪些目录 —— 全部活着的目录(装 / 删 / 改包、引擎就绪),或只是刚就绪的那几个目录。 */
type ConvergenceScope = ReadonlySet<string> | "all"
const widenScope = (a: ConvergenceScope | undefined, b: ConvergenceScope): ConvergenceScope =>
  a === "all" || b === "all" ? "all" : new Set([...(a ?? []), ...b])
const coversScope = (outer: ConvergenceScope, inner: ConvergenceScope) => outer === "all" || (inner !== "all" && [...inner].every((directory) => outer.has(directory)))

/**
 * design v9 §4.4「运行时收敛」: the only main entry for runtime operations on managed global MCP. Same name runs
 * serially; a request during a run schedules exactly one rerun (coalesced); different names never wait for each
 * other. Every run reads its inputs when it starts — the published allow-set, the ledger and the loaded
 * Locations — and never the requester's intent, so the last run starts after the last publication.
 * secrets design v3.6 §4.3.2: a run still waiting for its table acknowledgement is superseded by the rerun requested
 * meanwhile — it abandons the wait and applies nothing, so a disable never waits behind it; its callers get the rerun's results.
 */
export function createManagedMcpConvergence(deps: ManagedMcpConvergenceDeps) {
  const tails = new Map<string, Promise<unknown>>()
  const queued = new Map<string, Promise<PackageMcpActivationV1[]>>()
  const running = new Map<string, (rerun: Promise<PackageMcpActivationV1[]>) => void>()
  const scopes = new Map<string, ConvergenceScope>()
  const runningScopes = new Map<string, ConvergenceScope>()
  const restarts = new Set<string>() // #2000: names whose next round carries the user's 重连 (restart every connector it reaches)
  const request = (name: string, only: string | undefined, restart: boolean): Promise<PackageMcpActivationV1[]> => {
    const asked: ConvergenceScope = only ? new Set([only]) : "all"
    const waiting = queued.get(name)
    if (restart) restarts.add(name)
    if (waiting) {
      scopes.set(name, widenScope(scopes.get(name), asked))
      return waiting
    }
    scopes.set(name, asked)
    // Boxed: resolving with the rerun's promise itself would adopt it and wait for this very round.
    const superseded = Promise.withResolvers<{ rerun: Promise<PackageMcpActivationV1[]> }>()
    const supersede = (rerun: Promise<PackageMcpActivationV1[]>) => superseded.resolve({ rerun })
    const round = (tails.get(name) ?? Promise.resolve()).then(() => {
      queued.delete(name)
      const scope = scopes.get(name) ?? "all"
      scopes.delete(name)
      const restarting = restarts.delete(name)
      running.set(name, supersede)
      runningScopes.set(name, scope)
      // A superseded round applied nothing: its 重连 passes to the round that took its place, which runs it once if still enabled.
      return converge(name, deps, superseded.promise.then(() => undefined), scope, restarting).then((results) => {
        if (!results && restarting) restarts.add(name)
        return results
      })
    }).finally(() => {
      if (running.get(name) !== supersede) return
      running.delete(name)
      runningScopes.delete(name)
    })
    const run = round.then((results) => results ?? superseded.promise.then((next) => next.rerun))
    queued.set(name, run)
    // Only a round that reaches every directory the running one would may take its place; a narrower one runs after it.
    const current = runningScopes.get(name)
    if (current && coversScope(asked, current)) running.get(name)?.(run)
    const tail = round.catch(() => undefined)
    tails.set(name, tail)
    void tail.then(() => {
      if (tails.get(name) === tail) tails.delete(name)
    })
    return run
  }
  /** `directory`:只收敛到这一个刚就绪的目录(#2000 F3);缺省 = 全部活着的目录。`restart`:用户点的「重连」,够到的启用连接器都重新启动。 */
  return async function convergeManagedMcp(names: readonly string[], directory?: string, options: { restart?: boolean } = {}): Promise<PackageMcpActivationV1[]> {
    return (await Promise.all([...new Set(names)].map((name) => request(name, directory, options.restart === true)))).flat()
  }
}

/**
 * One round's inputs, read together and synchronously just before the acknowledgement it waits for (secrets design v3.6 §4.3.2 (b)):
 * every value here was written, and its table push started, before the wait began; a later write belongs to the next round. Reads that
 * fail stay failures of the Location that uses them, as when they were read there; the credential stores are read only for an
 * enabled definition (a disable never opens a store) and fail only a definition that uses them (review R1 item 3).
 */
type RoundInputs = {
  allowSet: ReturnType<typeof readPackageAllowSet>
  leaf: () => ReturnType<typeof readMcpLeafStrict>
  installed: () => ReturnType<typeof snapshotMcpPackage> | undefined
  settings: () => ReturnType<typeof readInstalledPluginSettings> | undefined
  userConfig: () => Record<string, unknown> | undefined
  credentials: () => ConnectorCredentials
  /** The generation document that renders app-owned path slots for this purpose (fork-bootstrap.ts). */
  bootstrap: ReturnType<typeof generationBootstrap>
}
function taken<T>(read: () => T): () => T {
  try {
    const value = read()
    return () => value
  } catch (error) {
    return () => { throw error }
  }
}
function snapshotMcpPackage(root: string, name: string, scopeKey: string) {
  const pkg = readRuntimeSnapshot(root)?.packages.find(pkg => (pkg.scope === "global" ? "" : pkg.scope.scopeKey) === scopeKey && pkg.entries.some(item => item.entry.kind === "mcp" && item.hostName === name))
  return pkg ? { pkg, description: { entries: pkg.entries.map(item => item.entry), options: pkg.optionDefs }, provider: pkg.provider, hostNames: Object.fromEntries(pkg.entries.flatMap(item => item.hostName ? [[item.entry.id, item.hostName]] : [])), pluginRoot: pkg.packageRoot } : undefined
}
function roundInputs(name: string, enabled: boolean, graph: PackageGraphV1 | undefined, deps: ManagedMcpConvergenceDeps): RoundInputs {
  const root = deps.root()
  const installed = snapshotMcpPackage(root, name, graph?.effect?.projectPathHash ?? "")
  const entry = installed?.pkg.entries.find(item => item.entry.kind === "mcp" && item.hostName === name)?.entry
  const storeKey = graph && pluginPackageStoreKey(graph)
  const official = entry && installed && officialConnectorGeneration(root, entry, installed.pkg.secretRefs)
  const bootstrap = generationBootstrap(deps.purpose)
  return {
    allowSet: readPackageAllowSet(root),
    bootstrap,
    leaf: taken(() => ({ ok: true as const, value: official && installed && entry ? officialConnectorConfig(root, officialConnectorCommandSource(official.name, entry, installed.pluginRoot, bootstrap?.launchers?.node), official.version, name, deps.purpose).config : installed && entry?.kind === "mcp" ? packageMcpDefinition(deps.userDataPath(), installed.pkg, entry, name, deps.directory(), bootstrap) : undefined })),
    userConfig: taken(() => {
      const file = graph?.effect ? join(graph.effect.projectPath, PROJECT_HIDDEN_DIR, "codepuppy.jsonc") : mcpPluginTargetPath()
      if (graph?.effect && existsSync(file)) {
        const owned = readFileSync(file, "utf8").match(/^\/\/ codepuppy-packages:([^\r\n]*)\r?\n/m)
        if (owned && (JSON.parse(owned[1]!) as string[]).includes(name)) return undefined
      }
      const user = readMcpLeafStrict(name, file)
      if (!user.ok) throw Error(user.reason)
      return user.value
    }),
    installed: () => installed,
    settings: taken(() => {
      const settings = storeKey ? readInstalledPluginSettings(root, storeKey) : undefined
      return settings && installed ? { ...settings, secretRefs: Object.fromEntries(Object.keys(settings.secretRefs).flatMap(id => { const reference = consumerSecretReference(deps.userDataPath(), installed.pkg, name, id); return reference ? [[id, reference]] : [] })) } : settings
    }),
    credentials: enabled ? taken(() => connectorCredentials(deps)) : () => { throw new Error("A disabled connector reads no credential") },
  }
}

async function converge(name: string, deps: ManagedMcpConvergenceDeps, superseded: Promise<void>, scope: ConvergenceScope, restart: boolean): Promise<PackageMcpActivationV1[] | undefined> {
  let abandoned = false
  void superseded.then(() => { abandoned = true })
  const directory = deps.directory()
  const state = readPackageLedgerStateV1(deps.root(), { sideEffectFree: true })
  if (!state.ok) return [{ directory, name, status: "unavailable", detail: "Package state could not be read" }]
  const records = state.records.filter(entry => entry.kind === "mcp" && entry.name === name)
  const candidates = records.map(record => {
    const graph = state.packageGraphs.find(graph => (record.scope.kind === "global" ? !graph.effect : graph.effect?.projectPathHash === record.scope.projectPathHash) && [graph.root, ...graph.children].some(node => node.kind === "mcp" && node.name === name))
    return { record, graph }
  })
  let materialized = true
  for (const { record, graph } of candidates) {
    const item = snapshotMcpPackage(deps.root(), name, graph?.effect?.projectPathHash ?? "")
    const entry = item?.pkg.entries.find(item => item.hostName === name)?.entry
    if (!entry || !officialConnectorName(entry) || record.desiredState !== "enabled") continue
    if (!settleOfficialConnectorCredential(name, "enabled", graph?.effect?.projectPathHash ?? "", deps.purpose)) materialized = false
  }
  await officialAvailabilityPublished()
  const inputs = candidates.map(candidate => ({ ...candidate, inputs: roundInputs(name, candidate.record.desiredState === "enabled", candidate.graph, deps) }))
  const missing = roundInputs(name, false, undefined, deps)
  if (records.some(record => record.desiredState === "enabled")) {
    await Promise.race([deps.credentialsPublished(), superseded])
    if (abandoned) return undefined
  }
  let results: PackageMcpActivationV1[]
  try {
    const client = engineClient(await deps.awaitServer())
    const directories = scope === "all" ? [...new Set([directory, ...(await client.debug.location.list()).map(location => location.directory)])] : [...scope]
    results = await Promise.all(directories.map(async target => {
      const selected = inputs.find(item => item.graph?.effect && packageAppliesAt(item.graph, target) && item.record.desiredState === "enabled") ?? inputs.find(item => item.graph?.effect && packageAppliesAt(item.graph, target)) ?? inputs.find(item => !item.graph?.effect && item.record.desiredState === "enabled") ?? inputs.find(item => !item.graph?.effect)
      const result = await applyAt(client, target, name, selected?.record, selected?.graph, selected?.inputs ?? missing, restart)
      const graph = selected?.graph
      const node = graph && [graph.root, ...graph.children].find(item => item.kind === "mcp" && item.name === name)
      return graph && node ? { ...result, owner: { packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "", componentId: node.componentId } } : result
    }))
  } catch { results = [{ directory, name, status: "unavailable", detail: "Engine is unavailable; installed content is retained" }] }
  for (const { record, graph } of candidates) {
    const item = snapshotMcpPackage(deps.root(), name, graph?.effect?.projectPathHash ?? "")
    const entry = item?.pkg.entries.find(item => item.hostName === name)?.entry
    if (entry && officialConnectorName(entry) && record.desiredState === "disabled") settleOfficialConnectorCredential(name, "disabled", graph?.effect?.projectPathHash ?? "", deps.purpose)
  }
  await officialAvailabilityPublished()
  return materialized ? results : results.map(result => ({ ...result, detail: "official-connector-needs-reentry" }))
}

async function applyAt(
  client: ReturnType<typeof engineClient>,
  target: string,
  name: string,
  record: { desiredState: string } | undefined,
  graph: PackageGraphV1 | undefined,
  inputs: RoundInputs,
  restart: boolean,
): Promise<PackageMcpActivationV1> {
  const credentials = inputs.credentials
  const location = { directory: target }
  try {
    const servers = (await client.mcp.list({ location })).data
    const listed = servers.some((server) => server.name === name)
    const project = projectDirectoryIdentity(target)
    if (!record) {
      if (listed) await client.experimental.mcp.remove({ server: name, location })
    } else if (managedMcpAllowedHere(name, inputs.allowSet, project.status === "project" ? project.directory : undefined)) {
      const leaf = inputs.leaf()
      if (!leaf.ok || !leaf.value)
        return { directory: target, name, status: "unavailable", detail: "Installed connector definition is unavailable" }
      // The credential table is read only for a definition that references a file (review R1 item 3: one unreadable store entry must not
      // make a connector without credentials unavailable).
      const installed = inputs.installed()
      const settings = inputs.settings()
      const entry = installed && installed.description.entries.find(entry => entry.kind === "mcp" && installed.hostNames[entry.id] === name)
      const refs = collectMcpFileRefPaths(leaf.value)
      const bound = installed && settings && entry?.kind === "mcp" && !officialConnectorName(entry) ? bindPluginMcp({ description: installed.description, provider: installed.provider, entry, settings, pluginRoot: installed.pluginRoot, executables: installed.pkg.executables, projectDir: target, bootstrap: inputs.bootstrap,
        resolveEnvironment: pluginEnvironment,
        resolveOptionSecret: reference => (resolveConnectorLeaf({ server: name, leaf: { environment: { value: reference } }, ...credentials() }) as { environment: { value: string } }).environment.value,
        resolveSecret: id => refs.find(file => basename(file) === encodeURIComponent(id).replaceAll(".", "%2E")) ? "{file:" + refs.find(file => basename(file) === encodeURIComponent(id).replaceAll(".", "%2E"))! + "}" : undefined,
      }) : leaf.value
      const overridden = { ...bound, ...inputs.userConfig() }
      const resolved = JSON.stringify(overridden).includes("{file:") ? resolveConnectorLeaf({ server: name, leaf: overridden, ...credentials() }) : overridden
      if (installed && bound.type === "remote") {
        const config = projectServerConfig(resolved)
        if (config?.type === "remote") {
          const address = URL.canParse(config.url) && pluginMcpLoopback(new URL(config.url)) ? { ok: true as const } : validateServer({ type: "remote", url: config.url })
          if (!address.ok) {
            revokePluginMcpProxy(name)
            await client.experimental.mcp.disconnect({ server: name, location }).catch(() => undefined)
            return { directory: target, name, status: "failed", detail: address.reason }
          }
        }
      }
      if (installed && settings && entry?.kind === "mcp" && bound.type === "remote" && typeof bound.url === "string") await bindPluginMcpProxy(name, {
        packageId: graph!.packageId, entryId: entry.id, generation: basename(installed.pluginRoot),
        definitionDigest: ("sha256:" + sha256Hex(canonicalJson([entry, settings.values, settings.versions]))) as `sha256:${string}`,
        serverUrl: resolved && typeof resolved === "object" && "url" in resolved && typeof resolved.url === "string" ? resolved.url : bound.url,
      }, entry.transport === "sse" ? "sse" : "http")
      const config = projectServerConfig(resolved)
      if (!config) return { directory: target, name, status: "failed", detail: "Installed connector definition is invalid" }
      const startup = launchedByPackageRunner(config) && !config.timeout ? { timeout: { startup: RUNNER_FIRST_FETCH_STARTUP_MS } } : {}
      await client.experimental.mcp.add({ server: name, config: { ...config, ...(installed && entry ? packageServerExtras(installed.pkg, entry) : {}), ...startup, disabled: false }, location })
      // #2000 F3:add 对已同样定义的服务不动它;收敛只重连停着或失败的,已连上、正在连、等第一次用到的都不打断(connect 先停再起)。启用由 add
      // 换上启用的定义,走打开目录的同一条规则(记得清单的等第一次用到,没见过的起一次);用户点的「重连」是明确的要求,每次都重新启动。
      const added = (await client.mcp.list({ location })).data.find((server) => server.name === name)?.status.status
      if (restart || added === "disabled" || added === "failed") await client.experimental.mcp.connect({ server: name, location })
    } else {
      // Rejecting this connector's own pending approvals is best effort: one the user answered meanwhile is already
      // gone and the engine refuses the reply. That must never stop the disconnect below (Codex R1 #1).
      const pending = await client.permission.request.list({ location }).then((response) => response.data, () => [])
      const replied = new Set<string>()
      for (const request of pending) {
        const identity = request.metadata?.identity
        if (!Schema.is(ToolIdentity)(identity) || identity.source !== "mcp" || identity.origin !== name || replied.has(request.sessionID)) continue
        const rejected = await client.permission.reply({ sessionID: request.sessionID, requestID: request.id, decision: "reject" }).then(() => true, () => false)
        if (rejected) replied.add(request.sessionID)
      }
      if (listed) await client.experimental.mcp.disconnect({ server: name, location })
      // #2000:停用也把运行时定义换成停用的那一份(不解析、不打开任何凭据文件),下一次启用才是真的变更,不会只剩 connect 当场起进程;
      // 一次技能 / 配置重载可能拿掉只在运行时的服务,停用的定义同样留着可见。
      if (listed || (record.desiredState === "disabled" && packageAppliesAt(graph, target))) {
        const leaf = inputs.leaf()
        const config = leaf.ok && leaf.value ? projectServerConfig(leaf.value) : undefined
        if (config) await client.experimental.mcp.add({ server: name, config: { ...config, disabled: true }, location })
      }
    }
    const server = (await client.mcp.list({ location })).data.find((entry) => entry.name === name)
    return {
      directory: target,
      name,
      status: server?.status.status ?? "not-loaded",
      ...((server?.status.status === "failed" || server?.status.status === "needs_auth") && server.status.error ? { detail: server.status.error } : {}),
    }
  } catch (error) {
    if (error instanceof PluginMcpBindingError) {
      revokePluginMcpProxy(name)
      await client.experimental.mcp.disconnect({ server: name, location }).catch(() => undefined)
      return { directory: target, name, status: "failed", detail: error.message }
    }
    return { directory: target, name, status: "unavailable", detail: "Connector could not be applied; installed content is retained" }
  }
}

export function packageAppliesAt(graph: Pick<PackageGraphV1, "effect"> | undefined, directory: string): boolean {
  if (!graph?.effect) return true
  const project = projectDirectoryIdentity(directory)
  if (project.status !== "project") return false
  const identity = projectScopeIdentity(project.directory)
  return identity.ok && identity.scope.projectPath === graph.effect.projectPath && identity.scope.projectPathHash === graph.effect.projectPathHash
}

export type ConnectorCredentials = Omit<Parameters<typeof resolveConnectorLeaf>[0], "server" | "leaf">

/**
 * DESIGN-stored-credentials-fence §4.3 / (d): the table of Code Puppy's credential stores, read now, and the store-target test built from
 * the same real-target list the fence's C1 uses. A reference into a store is substituted only as this connector's own credential field in
 * its exact spelling; every other reference into a store becomes an empty string and its file is never opened (resolveConnectorLeaf).
 * The only leaf is main's registered, validated one; never a renderer/sidecar-supplied file path.
 */
export function connectorCredentials(deps: Pick<ManagedMcpConvergenceDeps, "root" | "userDataPath" | "log">): ConnectorCredentials {
  let runtimeParent: string | undefined
  try {
    runtimeParent = officialRuntimeParent(deps.root())
  } catch {
    runtimeParent = undefined // no official runtime storage point here (design §4.5: the entry is simply not given)
  }
  const stores = credentialLayout({ userDataPath: deps.userDataPath(), ...(runtimeParent ? { officialRuntimeParent: runtimeParent } : {}) })
  const realpath = (p: string) => fenceRealpath(p)
  const identities = new Set<string>()
  credentialFileIdentities(stores, identities, deps.log)
  const table: CodePuppyCredentials = readCredentialTable(stores.tables, deps.log, identities)
  const guard = credentialReferenceGuard(planCredentialStores(stores.fence, { realpath }), identities, {
    realpath,
    stat: (p) => statSync(p, { bigint: true }),
    readRegular: readRegularFileNoFollow,
    ...(deps.log ? { log: deps.log } : {}),
  })
  return { table, isStoreTarget: guard.isStoreTarget, readFile: guard.readFile, ...(deps.log ? { log: deps.log } : {}) }
}
