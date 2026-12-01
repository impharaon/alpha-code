import { canonicalJson, sha256Hex } from "@codepuppy/kernel"
import { existsSync } from "node:fs"
import { isAbsolute } from "node:path"
import type { PackageAdmissionAuthorizationV1, PackageAdmissionBindingV1, PackageAdmissionPreviewV1, PackageAuthorizationResultV1, PackageActionResultV1 } from "../shared/package-admission"
import { isSafeCapability, MANIFEST_CAPABILITIES, type CapabilityDiffWire, type TxStageNonAuthorizeWire } from "../shared/ext-capability-authorization"
import type { PackageComponentSkipReasonV1, PackageSupportedComponentV1 } from "../shared/host-extension-package-contract/decoder"
import type { PackageAcceptedComponentV1, PackageInstallabilityDeps } from "./package-installability"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { evaluatePackageSecretSubmissionV1 } from "../shared/package-secret-prerequisite"
import { evaluatePackageConnectionPrerequisiteV1, packageConnectionReferenceV1, type PackageConnectionReferenceV1 } from "../shared/package-codepuppy-connection"
import { lookupCodePuppyConnectionHandlerV1, CODEPUPPY_CONNECTION_HANDLERS_V1 } from "./codepuppy-connection-handlers"
import { probePackageMcpOauthPrerequisiteV1, type PackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import { readCodePuppyConnectionRecordsV1, type CodePuppyConnectionStoreScope } from "./codepuppy-connection-store"
import type { AdvisoryGate } from "./ext-advisory-gate"
import { packageView, installedPackages } from "./packages-store/queries"
import { acceptedCatalogPackage, prepareCatalogPackage, commitCatalogPackage, type PackageAssetRefV1 } from "./packages-store/catalog"
import { savePackageConfiguration } from "./packages-store/configuration"
import { packagesStore } from "./packages-store/service"
import { pluginOptionAuthorization, pluginVersionAuthorization } from "./plugin-package-config"
import { packageScope, type PackageScope } from "./packages-store/packages"
import type { suggestPluginVersion } from "./plugin-sources"
const ATTEMPT_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/
const DIGEST = /^[a-f0-9]{64}$/
const TX_ITEM_KEY = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/
const INTENT_KEYS = new Set(["catalogId", "scope", "attemptId", "grants", "authorization"])
const GRANT_KEYS = new Set(["secrets", "env", "workspace", "cnMirror"])
const AUTHORIZATION_KEYS = new Set(["confirmed", "binding"])
const BINDING_KEYS = new Set(["snapshotDigest", "envelopeDigest", "graphDigest", "itemDigests", "capabilityDigest"])
type CapabilityDiff = CapabilityDiffWire
type PackageChildKindV1 = "skill" | "agent" | "command" | "cloud" | "mcp" | "plugin" | "bundle"
type IntentScope = { scope: "global" } | { scope: "project"; projectDir: string }
type PackageGrants = { secrets?: Record<string, string>; env?: Record<string, string>; workspace?: string; cnMirror?: boolean }
type PackageIntent = { catalogId: string; scope: IntentScope; attemptId: string; grants?: PackageGrants; authorization?: PackageAdmissionAuthorizationV1 }
export type PackageAdmissionDeps = {
  loadVerifiedCatalog(): Promise<{ source: "none"; error?: string } | { source: "remote" | "cache" | "bundled"; catalog: unknown; snapshotDigest?: string }>
  root(): string
  userDataPath: string
  advisoryGate: AdvisoryGate
  installability?: PackageInstallabilityDeps
  fetchAsset?: (ref: PackageAssetRefV1) => Promise<Uint8Array>
  mcpOauthEngine?: PackageMcpOauthEngineV1
  versionSuggestion?: typeof suggestPluginVersion
  now?: () => Date
}
type PreparedPackage = { components: { accepted: PackageAcceptedComponentV1 }[] }
export type PackageAdmissionOutcome =
  | {
      ok: true
      /** The **root** component's kind/name. Leaves are enumerated in `installed`. */
      kind: PackageChildKindV1
      name: string
      manifestDigest: string
      /** Every component id this transaction actually installed, root first. */
      installed: string[]
      /** Curated components this host refused to install, with the decoder's own reason token. */
      skipped: Array<{ id: string; reason: PackageComponentSkipReasonV1 }>
      /** MCP component names that landed `enabled` and therefore need one live reload each. */
      activateMcp: string[]
      installedDisabled?: true
      /**
       * Installed, but an optional Code Puppy Connection is not established. Distinct from
       * `installedDisabled`, which is true for every catalog install under the current activation
       * policy: this one says *why* the thing will not work, so the user is told "connect an
       * account" rather than "turn it on".
       */
      connectionUnavailable?: true
      /**
       * Installed, but an optional MCP OAuth prerequisite is not satisfied (the engine holds no
       * valid token for the signed server URL). Same honesty contract as `connectionUnavailable`:
       * the user is told "authorize this service" rather than "turn it on".
       */
      mcpOauthUnavailable?: true
      warning?: string
    }
  | {
      ok: false
      stage: "authorize"
      reason: string
      authorization: CapabilityDiff[]
      packageAuthorization: PackageAdmissionPreviewV1
    }
  | {
      ok: false
      reason: string
      code?: string
      stage?: TxStageNonAuthorizeWire
      package?: CatalogPackageViewV1
    }


export function packageAuthorizationCapabilitiesV1(component: PackageSupportedComponentV1): string[] { return component.profileId === "cloud" ? ["cloud:dispatch"] : component.capabilities }
type PreparedCatalog = Awaited<ReturnType<typeof prepareCatalogPackage>>
const digest = (value: unknown) => sha256Hex(new TextEncoder().encode(canonicalJson(value)))
const componentKind = (component: PackageAcceptedComponentV1): PackageChildKindV1 => component.component.profileId === "plugin-package" ? "bundle" : component.component.profileId.startsWith("mcp-") ? "mcp" : component.component.profileId as PackageChildKindV1
const componentName = (component: PackageAcceptedComponentV1) => component.component.id.slice(component.component.id.indexOf(":") + 1)
const componentKey = (component: PackageAcceptedComponentV1) => componentKind(component) + "--" + componentName(component)
async function prepare(catalogId: string, deps: PackageAdmissionDeps) {
  const loaded = await deps.loadVerifiedCatalog()
  if (loaded.source === "none") throw Error("Verified catalog is unavailable")
  if (!loaded.snapshotDigest || !DIGEST.test(loaded.snapshotDigest)) throw Error("Verified catalog snapshot digest is unavailable")
  const prepared = await prepareCatalogPackage({ ...deps, catalog: loaded.catalog, packageId: catalogId })
  const gate = deps.advisoryGate({ catalogId, name: prepared.manifest.name, provenance: loaded.source })
  if (!gate.allowed) throw Error("advisory " + gate.advisoryId + ": " + gate.reason)
  return { ...prepared, snapshotDigest: loaded.snapshotDigest }
}
function authorization(prepared: PreparedCatalog, scope: PackageScope) {
  const installed = installedPackages().find(pkg => pkg.manifest.id === prepared.manifest.id && pkg.scopeKey === packageScope(scope).scopeKey)
  const previous = installed ? packagesStore().read(db => db.prepare("SELECT capability FROM grants WHERE pkg = ? AND manifest_digest = ?").all(installed.pkg, installed.digest).map(row => String(row.capability))) : null
  return prepared.facts.components.map(component => {
    const requested = packageAuthorizationCapabilitiesV1(component.component)
    const added = requested.filter(value => !previous?.includes(value))
    return { key: componentKey(component), previous, requested, added, removed: previous?.filter(value => !requested.includes(value)) ?? [], requiresConfirmation: previous === null || added.length > 0 }
  })
}
function binding(prepared: PreparedCatalog & { snapshotDigest: string }): PackageAdmissionBindingV1 {
  return { snapshotDigest: prepared.snapshotDigest, envelopeDigest: digest(prepared.facts.envelope), graphDigest: digest(prepared.facts.graph), itemDigests: Object.fromEntries(prepared.facts.components.map(component => [component.component.id, digest({ component, manifest: prepared.manifest })])), capabilityDigest: digest(Object.fromEntries(prepared.facts.components.map(component => [componentKey(component), packageAuthorizationCapabilitiesV1(component.component)]))) }
}
function preview(prepared: PreparedCatalog & { snapshotDigest: string }, attemptId: string, scope: PackageScope): PackageAdmissionPreviewV1 {
  const items = authorization(prepared, scope)
  const old = installedPackages().find(pkg => pkg.manifest.id === prepared.manifest.id && pkg.scopeKey === packageScope(scope).scopeKey)
  return { attemptId, binding: binding(prepared), items, plan: { packageId: prepared.manifest.id, version: prepared.manifest.version ?? "", scope: { scope: "global" }, items: prepared.view.components.map(row => {
    if (!row.included && row.skipReasonCode) return { included: false as const, componentId: row.componentId, role: "leaf" as const, required: false as const, skipReasonCode: row.skipReasonCode }
    const component = prepared.facts.components.find(component => component.component.id === row.componentId)!
    return { included: true as const, componentId: row.componentId, role: row.role, required: row.required, key: componentKey(component), kind: componentKind(component), name: componentName(component), manifestDigest: "sha256:" + digest(prepared.manifest), payloadDigest: "sha256:" + component.component.payloadRef.sha256, capabilities: packageAuthorizationCapabilitiesV1(component.component), prerequisites: [...component.prerequisite.items, ...component.connection.items, ...component.oauth.items].map(need => ({ prerequisiteId: need.prerequisiteId, label: need.label, required: need.required })), operations: ["write-generation", "write-install-record", "write-capability-grant"] }
  }) }, update: { operation: old ? "update" : "install", packageId: prepared.manifest.id, versionBefore: old?.manifest.version ?? null, versionAfter: prepared.manifest.version ?? null, graphBeforeDigest: old?.digest ?? null, graphAfterDigest: "sha256:" + digest(prepared.manifest), ownerChanged: old?.digest !== "sha256:" + digest(prepared.manifest), components: prepared.facts.components.map((component, index) => ({ componentId: component.component.id, kind: componentKind(component), name: componentName(component), key: componentKey(component), change: old ? "replaced" : "added", requiredBefore: old ? true : null, requiredAfter: component.component.required, prerequisiteIds: component.prerequisite.items.map(item => item.prerequisiteId), capabilities: { previous: items[index]!.previous, requested: items[index]!.requested, added: items[index]!.added, removed: items[index]!.removed } })), claims: [], capabilityExpansion: items.some(item => item.added.length > 0) } }
}
export function createPackageAdmissionCoordinator(deps: PackageAdmissionDeps) {
  const attempts = new Map<string, { binding: PackageAdmissionBindingV1; scope: IntentScope; catalogId: string; authorization: CapabilityDiffWire[] }>()
  const issued = new Set<string>()
  return async (input: unknown): Promise<PackageAdmissionOutcome> => {
    const decoded = decodePackageAdmissionIntent(input)
    if (!decoded.ok) return decoded
    const intent = decoded.intent
    const scope = intent.scope.scope === "global" ? "global" : { project: intent.scope.projectDir }
    try {
      if (!intent.authorization) {
        if (issued.has(intent.attemptId)) return { ok: false, reason: "package admission: attemptId was already issued or replayed" }
        if (intent.grants?.secrets && Object.keys(intent.grants.secrets).length) return { ok: false, reason: "package admission: secret values are accepted only after the authorization preview" }
        const prepared = await prepare(intent.catalogId, deps)
        const shown = preview(prepared, intent.attemptId, scope)
        issued.add(intent.attemptId)
        attempts.set(intent.attemptId, { binding: shown.binding, scope: intent.scope, catalogId: intent.catalogId, authorization: shown.items })
        return { ok: false, stage: "authorize", reason: "package admission: exact package plan requires confirmation", authorization: shown.items, packageAuthorization: shown }
      }
      const attempt = attempts.get(intent.attemptId)
      attempts.delete(intent.attemptId)
      if (!attempt) return { ok: false, reason: "package admission: stale or replayed attempt" }
      if (attempt.catalogId !== intent.catalogId || canonicalJson(attempt.scope) !== canonicalJson(intent.scope) || canonicalJson(attempt.binding) !== canonicalJson(intent.authorization.binding)) return { ok: false, reason: "package admission: authorization binding was tampered or is stale" }
      if (canonicalJson(Object.keys(intent.authorization.confirmed).sort()) !== canonicalJson(attempt.authorization.map(item => item.key).sort()) || attempt.authorization.some(item => canonicalJson([...(intent.authorization!.confirmed[item.key] ?? [])].sort()) !== canonicalJson([...item.requested].sort()))) return { ok: false, reason: "package admission: confirmed capability set does not exactly match the preview" }
      const prepared = await prepare(intent.catalogId, deps)
      if (canonicalJson(binding(prepared)) !== canonicalJson(attempt.binding)) return { ok: false, reason: "package admission: signed package facts changed; preview is stale" }
      const expected = prepared.facts.components.flatMap(component => component.prerequisite.items.map(item => item.prerequisiteId)).sort()
      if (intent.grants?.secrets && canonicalJson(Object.keys(intent.grants.secrets).sort()) !== canonicalJson(expected)) return { ok: false, reason: "package admission: secret-undeclared" }
      for (const component of prepared.facts.components) {
        const profile = component.prerequisite
        const submitted = profile.items.length ? intent.grants?.secrets ? { decision: "submit", secrets: profile.items.map(item => ({ prerequisiteId: item.prerequisiteId, value: intent.grants!.secrets![item.prerequisiteId] })) } : { decision: "cancel" } : { decision: "submit", secrets: [] }
        const evaluated = evaluatePackageSecretSubmissionV1(profile, submitted)
        if (evaluated.state !== "ready") return { ok: false, reason: "package admission: " + evaluated.reasonCode }
      }
      if (intent.grants && [intent.grants.env, intent.grants.workspace, intent.grants.cnMirror].some(value => value !== undefined)) return { ok: false, reason: "package admission: only signed secret prerequisites accept grants in Phase 1" }
      const prerequisite = { components: prepared.facts.components.map(accepted => ({ accepted })) }
      const connection = resolveConnectionBinding(prerequisite, deps)
      if (!connection.ok) return { ok: false, reason: "package admission: " + connection.reasonCode }
      const oauth = await resolveMcpOauthBinding(prerequisite, deps)
      if (!oauth.ok) return { ok: false, reason: "package admission: " + oauth.reasonCode }
      return await commit(prepared, deps, scope, intent.grants?.secrets, connection, oauth, "manual")
    } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Package could not be installed" } }
  }
}
export async function installDesktopPackageV1(packageId: unknown, deps: PackageAdmissionDeps, scope: PackageScope = "global"): Promise<PackageAdmissionOutcome> {
  if (typeof packageId !== "string") return { ok: false, reason: "Invalid package identity" }
  try {
    const prepared = await prepare(packageId, deps)
    const connection = resolveConnectionBinding({ components: prepared.facts.components.map(accepted => ({ accepted })) }, deps, false)
    if (!connection.ok) return { ok: false, reason: connection.reasonCode }
    return await commit(prepared, deps, scope, undefined, connection, { ok: true, unavailable: false }, "automatic")
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Package could not be installed" } }
}
async function commit(prepared: PreparedCatalog, deps: PackageAdmissionDeps, scope: PackageScope, secretValues: Record<string, string> | undefined, connection: ResolvedPackageConnectionV1, oauth: ResolvedPackageMcpOauthV1, activation: "automatic" | "manual"): Promise<PackageAdmissionOutcome> {
  const values = secretValues && new Map(Object.entries(secretValues).map(([id, value]) => [prepared.manifest.secrets.some(need => need.id === id) ? id : id.slice(id.indexOf("#") + 1), value]))
  const result = await commitCatalogPackage(deps.userDataPath, prepared, scope, activation, values, [...new Set(prepared.facts.components.flatMap(component => packageAuthorizationCapabilitiesV1(component.component)))], connection.references, connection.unavailable || oauth.unavailable ? "disabled" : undefined)
  const installed = installedPackages().find(pkg => pkg.manifest.id === prepared.manifest.id && pkg.scopeKey === packageScope(scope).scopeKey)!
  const root = prepared.facts.components.find(component => component.role === "root")!
  return { ok: true, kind: componentKind(root), name: componentName(root), manifestDigest: result.manifestDigest, installed: prepared.facts.components.map(component => component.component.id), skipped: prepared.view.components.flatMap(component => !component.included && component.skipReasonCode ? [{ id: component.componentId, reason: component.skipReasonCode }] : []), activateMcp: installed.entries.flatMap(item => item.entry.kind === "mcp" && installed.enabled && item.enabled ? [item.hostName] : []), ...(componentKind(root) === "mcp" && !installed.entries.find(item => item.entry.id === root.component.id)?.enabled ? { installedDisabled: true as const } : {}), ...(connection.unavailable ? { installedDisabled: true, connectionUnavailable: true } : {}), ...(oauth.unavailable ? { installedDisabled: true, mcpOauthUnavailable: true } : {}) }
}
export type ResolvedPackageMcpOauthV1 = {
  ok: true
  /** An optional OAuth prerequisite that is not ready: install, but land disabled and say so. */
  unavailable: boolean
}

/**
 * Answer the MCP OAuth question for one prepared package from signed facts plus the engine's own
 * token authority. Required and optional diverge on exactly one point, same as connections: a
 * required prerequisite that is not ready refuses the install, an optional one lets it land in the
 * "installed, not authorized" state — visible, honest, and authorizable without reinstalling.
 */
async function resolveMcpOauthBinding(
  prepared: PreparedPackage,
  deps: PackageAdmissionDeps,
): Promise<ResolvedPackageMcpOauthV1 | { ok: false; reasonCode: string }> {
  const items = prepared.components.flatMap((component) => component.accepted.oauth.items)
  if (items.length === 0) return { ok: true, unavailable: false }
  let unavailable = false
  for (const item of items) {
    // No engine seam wired is answered per-item, not globally: an optional prerequisite degrades
    // to unavailable exactly as an unreachable engine would, a required one refuses. "Cannot ask"
    // must never be softer than "asked and told no".
    const evaluated = deps.mcpOauthEngine
      ? await probePackageMcpOauthPrerequisiteV1(deps.mcpOauthEngine, item)
      : ({ state: "blocked", reasonCode: "mcp-oauth-engine-unavailable" } as const)
    if (evaluated.state !== "ready") {
      if (item.required) return { ok: false, reasonCode: evaluated.reasonCode }
      unavailable = true
    }
  }
  return { ok: true, unavailable }
}

export type ResolvedPackageConnectionV1 = {
  ok: true
  references: PackageConnectionReferenceV1[]
  /** An optional connection that is not ready: install, but land disabled and say so. */
  unavailable: boolean
}

/**
 * Answer the connection question for one prepared package from signed facts plus the main-owned
 * store. Required and optional diverge on exactly one point: a required prerequisite that is not
 * ready refuses the install, an optional one lets it land in the "installed, not connected" state
 * the baseline asks for — visible, honest, and reconnectable without reinstalling.
 */
function resolveConnectionBinding(
  prepared: PreparedPackage,
  deps: PackageAdmissionDeps,
  requireReady = true,
): ResolvedPackageConnectionV1 | { ok: false; reasonCode: string } {
  // 逐组件:Bundle 里任何一个将被安装的组件都可能声明连接前置。required 未就绪 = 整包拒
  // (全有或全无),optional 未就绪 = 整包落 disabled 并如实说明。
  const items = prepared.components.flatMap((component) => component.accepted.connection.items)
  if (items.length === 0) return { ok: true, references: [], unavailable: false }
  const scope = connectionScope(deps)
  const stored = readCodePuppyConnectionRecordsV1(scope)
  if (!stored.ok) return { ok: false, reasonCode: `connection store unreadable (${stored.reason})` }
  const now = deps.now?.() ?? new Date()
  const table = deps.installability?.connectionHandlers ?? CODEPUPPY_CONNECTION_HANDLERS_V1

  const references: PackageConnectionReferenceV1[] = []
  let unavailable = false
  for (const item of items) {
    const known = lookupCodePuppyConnectionHandlerV1(item.handlerId, table).ok
    const evaluated = evaluatePackageConnectionPrerequisiteV1(item, stored.records, known, now)
    if (evaluated.state !== "ready") {
      if (requireReady && item.required) return { ok: false, reasonCode: evaluated.reasonCode }
      unavailable = true
      continue
    }
    const record = stored.records.find((candidate) => candidate.connectionId === evaluated.connectionId)
    const reference = record ? packageConnectionReferenceV1(item, record) : undefined
    if (!reference) return { ok: false, reasonCode: "connection-result-invalid" }
    references.push(reference)
  }
  return { ok: true, references, unavailable }
}

/**
 * The store scope is derived, never injected: `extensionRoot` has to be the *real* transaction root
 * for the independence guard to mean anything, and a caller-supplied one could be made to agree
 * with a bad layout.
 */
function connectionScope(deps: PackageAdmissionDeps): CodePuppyConnectionStoreScope {
  return { userDataPath: deps.userDataPath, extensionRoot: deps.root() }
}


export async function readPackageAuthorizationV1(packageId: unknown, deps: PackageAdmissionDeps): Promise<PackageAuthorizationResultV1> {
  if (typeof packageId !== "string") return { ok: false, reason: "Invalid package identity" }
  const graph = packageView().packageGraphs.find(graph => graph.packageId === packageId)
  const installed = installedPackages().find(pkg => pkg.manifest.id === packageId)
  if (!graph || !installed) return { ok: false, reason: "Package is not installed" }
  const rows = packagesStore().read(db => db.prepare("SELECT secret_id,credential_path FROM package_secrets WHERE pkg = ?").all(installed.pkg))
  const catalogItems: import("../shared/package-admission").PackageAuthorizationItemV1[] = []
  if (installed.manifest.ownership.curated) {
    try {
      const loaded = await deps.loadVerifiedCatalog()
      if (loaded.source === "none") return { ok: false, reason: "Verified package authorization declarations are unavailable" }
      const { facts } = await acceptedCatalogPackage({ catalog: loaded.catalog, packageId, version: installed.manifest.version, installability: deps.installability })
      const stored = readCodePuppyConnectionRecordsV1(connectionScope(deps))
      if (!stored.ok) return stored
      for (const component of facts.components) {
        for (const item of component.connection.items) {
          const evaluated = evaluatePackageConnectionPrerequisiteV1(item, stored.records, lookupCodePuppyConnectionHandlerV1(item.handlerId, deps.installability?.connectionHandlers ?? CODEPUPPY_CONNECTION_HANDLERS_V1).ok, deps.now?.() ?? new Date())
          catalogItems.push({ kind: "connection", componentId: item.componentId, prerequisiteId: item.prerequisiteId, serviceName: componentName(component), label: item.label, ready: evaluated.state === "ready" })
        }
        for (const item of component.oauth.items) {
          const status = deps.mcpOauthEngine ? await deps.mcpOauthEngine.read(item.serviceId) : undefined
          catalogItems.push({ kind: "mcp-oauth", componentId: item.componentId, prerequisiteId: item.prerequisiteId, serviceName: item.serviceId, label: item.label, authenticated: status?.ok === true && status.authenticated, status: status?.ok ? status.status : "unavailable" })
        }
      }
    } catch { return { ok: false, reason: "Verified package authorization declarations are unavailable" } }
  }
  if (!installed.manifest.ownership.curated) for (const item of installed.entries) {
    if (item.entry.kind !== "mcp" || item.entry.transport === "stdio" || !item.entry.oauth) continue
    const need = item.entry.oauth
    const status = deps.mcpOauthEngine ? await deps.mcpOauthEngine.read(item.hostName) : undefined
    catalogItems.push({ kind: "mcp-oauth", componentId: graph.declarations?.find(declaration => declaration.hostName === item.hostName)?.componentId ?? item.entry.id, prerequisiteId: need.id, serviceName: item.hostName, label: item.entry.sourceName, authenticated: status?.ok === true && status.authenticated, status: status?.ok ? status.status : "unavailable" })
  }
  return { ok: true, packageId, items: [
    ...catalogItems,
    ...installed.manifest.secrets.filter(need => need.componentId !== "$package").map(need => ({ kind: "secret" as const, componentId: graph.declarations?.find(declaration => declaration.hostName === installed.entries.find(item => item.entry.id === need.componentId)?.hostName)?.componentId ?? need.componentId, prerequisiteId: need.id, serviceName: installed.entries.find(item => item.entry.id === need.componentId)?.hostName ?? installed.manifest.name, label: need.label, saved: rows.some(row => row.secret_id === need.id && existsSync(String(row.credential_path))) })),
    ...pluginOptionAuthorization(deps.root(), graph), ...await pluginVersionAuthorization(deps.root(), graph, deps.versionSuggestion),
  ] }
}

export async function savePackageSecretsV1(input: unknown, deps: PackageAdmissionDeps): Promise<PackageActionResultV1> {
  if (!record(input) || Object.keys(input).some(key => !["packageId", "projectDir", "secrets", "options", "mcpVersions"].includes(key)) || typeof input.packageId !== "string" || input.projectDir !== undefined && typeof input.projectDir !== "string") return { ok: false, reason: "Invalid package settings" }
  try {
    const scope = typeof input.projectDir === "string" ? { project: input.projectDir } : "global" as const
    const installed = installedPackages().find(pkg => pkg.manifest.id === input.packageId && pkg.scopeKey === packageScope(scope).scopeKey)
    if (!installed) return { ok: false, reason: "Package is not installed in this scope" }
    await savePackageConfiguration(deps.userDataPath, { packageId: input.packageId, scope: typeof input.projectDir === "string" ? { project: input.projectDir } : "global", secrets: record(input.secrets) ? Object.fromEntries(Object.entries(input.secrets).map(([id, value]) => [installed.manifest.secrets.some(need => need.id === id) ? id : installed.manifest.secrets.find(need => need.componentId + "#" + need.id === id)?.id ?? id, value])) : input.secrets, options: input.options, mcpVersions: input.mcpVersions })
    return { ok: true }
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Package settings could not be saved" } }
}
function decodePackageAdmissionIntent(
  input: unknown,
): { ok: true; intent: PackageIntent } | { ok: false; reason: string } {
  if (!isObject(input)) return { ok: false, reason: "package admission: intent must be an object" }
  const unknown = Object.keys(input).find((key) => !INTENT_KEYS.has(key))
  if (unknown) return { ok: false, reason: `package admission: renderer-supplied key "${unknown}" is refused` }
  // 长度界消费契约的值(decoder 对 packageId 的 max 是 160),不是重写文法。
  // 没有它,被攻陷的 renderer 可以把任意长度字符串塞进有界的 attempts Map。
  if (typeof input.catalogId !== "string" || input.catalogId.length > 160)
    return { ok: false, reason: "package admission: invalid catalogId" }
  const scope = decodeScope(input.scope)
  if (!scope.ok) return scope
  if (typeof input.attemptId !== "string" || !ATTEMPT_ID.test(input.attemptId))
    return { ok: false, reason: "package admission: invalid attemptId" }
  const grants = input.grants === undefined ? undefined : decodeGrants(input.grants)
  if (grants && !grants.ok) return grants
  const authorization = input.authorization === undefined ? undefined : decodePackageAuthorization(input.authorization)
  if (authorization && !authorization.ok) return authorization
  return {
    ok: true,
    intent: {
      catalogId: input.catalogId,
      scope: scope.scope,
      attemptId: input.attemptId,
      ...(grants?.ok ? { grants: grants.grants } : {}),
      ...(authorization?.ok ? { authorization: authorization.authorization } : {}),
    },
  }
}

function decodeScope(input: unknown): { ok: true; scope: IntentScope } | { ok: false; reason: string } {
  if (!isObject(input)) return { ok: false, reason: "package admission: invalid scope" }
  if (input.scope === "global" && Object.keys(input).every((key) => key === "scope"))
    return { ok: true, scope: { scope: "global" } }
  if (
    input.scope === "project" &&
    Object.keys(input).every((key) => key === "scope" || key === "projectDir") &&
    typeof input.projectDir === "string" &&
    isAbsolute(input.projectDir)
  )
    return { ok: true, scope: { scope: "project", projectDir: input.projectDir } }
  return { ok: false, reason: "package admission: invalid scope" }
}

function decodeGrants(input: unknown): { ok: true; grants: PackageGrants } | { ok: false; reason: string } {
  if (!isObject(input) || Object.keys(input).some((key) => !GRANT_KEYS.has(key)))
    return { ok: false, reason: "package admission: invalid grants" }
  const grants: PackageGrants = {}
  if (input.secrets !== undefined) {
    const secrets = decodeStringMap(input.secrets)
    if (!secrets) return { ok: false, reason: "package admission: invalid grants" }
    grants.secrets = secrets
  }
  if (input.env !== undefined) {
    const env = decodeStringMap(input.env)
    if (!env) return { ok: false, reason: "package admission: invalid grants" }
    grants.env = env
  }
  if (input.workspace !== undefined) {
    if (typeof input.workspace !== "string" || !isAbsolute(input.workspace))
      return { ok: false, reason: "package admission: invalid grants" }
    grants.workspace = input.workspace
  }
  if (input.cnMirror !== undefined) {
    if (typeof input.cnMirror !== "boolean") return { ok: false, reason: "package admission: invalid grants" }
    grants.cnMirror = input.cnMirror
  }
  return { ok: true, grants }
}

function decodePackageAuthorization(
  input: unknown,
): { ok: true; authorization: PackageAdmissionAuthorizationV1 } | { ok: false; reason: string } {
  if (!isObject(input) || Object.keys(input).some((key) => !AUTHORIZATION_KEYS.has(key)))
    return { ok: false, reason: "package admission: invalid authorization" }
  if (!isObject(input.confirmed)) return { ok: false, reason: "package admission: invalid authorization" }
  const confirmed: Record<string, string[]> = {}
  for (const [key, capabilities] of Object.entries(input.confirmed)) {
    if (!TX_ITEM_KEY.test(key) || !Array.isArray(capabilities) || capabilities.length > 32)
      return { ok: false, reason: "package admission: invalid authorization" }
    if (!capabilities.every(isSafeCapability) || new Set(capabilities).size !== capabilities.length)
      return { ok: false, reason: "package admission: invalid authorization" }
    confirmed[key] = [...capabilities]
  }
  const binding = decodeBinding(input.binding)
  if (!binding) return { ok: false, reason: "package admission: invalid authorization binding" }
  return { ok: true, authorization: { confirmed, binding } }
}

function decodeBinding(input: unknown): PackageAdmissionBindingV1 | undefined {
  if (!isObject(input) || Object.keys(input).some((key) => !BINDING_KEYS.has(key))) return
  if (
    typeof input.snapshotDigest !== "string" ||
    !DIGEST.test(input.snapshotDigest) ||
    typeof input.envelopeDigest !== "string" ||
    !DIGEST.test(input.envelopeDigest) ||
    typeof input.capabilityDigest !== "string" ||
    !DIGEST.test(input.capabilityDigest) ||
    typeof input.graphDigest !== "string" ||
    !DIGEST.test(input.graphDigest) ||
    !isObject(input.itemDigests)
  )
    return
  const itemDigests: Record<string, string> = {}
  for (const [key, digest] of Object.entries(input.itemDigests)) {
    if (key.length === 0 || key.length > 200 || typeof digest !== "string" || !DIGEST.test(digest)) return
    itemDigests[key] = digest
  }
  if (Object.keys(itemDigests).length === 0) return
  return {
    snapshotDigest: input.snapshotDigest,
    envelopeDigest: input.envelopeDigest,
    graphDigest: input.graphDigest,
    itemDigests,
    capabilityDigest: input.capabilityDigest,
  }
}

function decodeStringMap(input: unknown): Record<string, string> | undefined {
  if (!isObject(input) || Object.keys(input).length > 32) return
  const entries = Object.entries(input)
  if (
    entries.some(
      ([key, value]) =>
        key.length === 0 ||
        key.length > 200 ||
        typeof value !== "string" ||
        value.length === 0 ||
        value.length > 64 * 1024,
    )
  )
    return
  return Object.fromEntries(entries) as Record<string, string>
}

function isObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}

function record(value: unknown): value is Record<string, unknown> { return isObject(value) }
