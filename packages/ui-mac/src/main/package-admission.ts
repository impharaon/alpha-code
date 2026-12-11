import { canonicalJson, canonicalJsonBytes, sha256Hex, type EntryV2 } from "@codepuppy/kernel"
import { existsSync } from "node:fs"
import { isAbsolute } from "node:path"
import type { DecodedCatalog } from "./catalog-channels"
import type { PackageAdmissionAuthorizationV1, PackageAdmissionBindingV1, PackageAdmissionPreviewV1, PackageAuthorizationResultV1, PackageActionResultV1 } from "../shared/package-admission"
import { capabilitiesForCatalogEntry, isSafeCapability, MANIFEST_CAPABILITIES, type CapabilityDiffWire, type TxStageNonAuthorizeWire } from "../shared/ext-capability-authorization"
import type { PackageInstallabilityDeps } from "./package-installability"
import type { CatalogPackageViewV1, PackageComponentSkipReasonV1 } from "../shared/catalog-package-view"
import type { PackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import type { AdvisoryGate } from "./ext-advisory-gate"
import { packageView, installedPackages } from "./packages-store/queries"
import { prepareCatalogPackage, commitCatalogPackage, type PackageAssetRef } from "./packages-store/catalog"
import { savePackageConfiguration } from "./packages-store/configuration"
import { packagesStore } from "./packages-store/service"
import { pluginOptionAuthorization, pluginVersionAuthorization } from "./plugin-package-config"
import { packageScope, type PackageScope } from "./packages-store/packages"
import type { suggestPluginVersion } from "./plugin-sources"
import { catalogPackageDigest } from "./catalog-package-digest"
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
  loadVerifiedCatalog(): Promise<{ source: "none"; error?: string } | { source: "remote" | "cache" | "bundled"; catalog: DecodedCatalog; snapshotDigest?: string }>
  root(): string
  userDataPath: string
  advisoryGate: AdvisoryGate
  installability?: PackageInstallabilityDeps
  fetchAsset?: (ref: PackageAssetRef) => Promise<Uint8Array>
  mcpOauthEngine?: PackageMcpOauthEngineV1
  versionSuggestion?: typeof suggestPluginVersion
  now?: () => Date
}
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
       * `installedDisabled`, which is true when a catalog install still needs something from the
       * user (or an update keeps the package off): this one says *why* the thing will not work, so
       * the user is told "connect an account" rather than "turn it on".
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



type PreparedCatalog = Awaited<ReturnType<typeof prepareCatalogPackage>> & { snapshotDigest: string }
const digest = (value: unknown) => sha256Hex(canonicalJsonBytes(value))
const componentKind = (entry: EntryV2): PackageChildKindV1 => entry.kind === "skill" || entry.kind === "agent" || entry.kind === "command" || entry.kind === "mcp" || entry.kind === "cloud" ? entry.kind : "bundle"
const componentKey = (entry: EntryV2) => componentKind(entry) + "--" + entry.sourceName
export function packageAuthorizationCapabilitiesV1(entry: EntryV2): string[] {
  return capabilitiesForCatalogEntry({ type: entry.kind, ...(entry.kind === "mcp" ? { installSpec: { kind: "mcp", mcpType: entry.transport === "stdio" ? "local" : "remote" } } : {}) })
}
async function prepare(catalogId: string, deps: PackageAdmissionDeps): Promise<PreparedCatalog> {
  const loaded = await deps.loadVerifiedCatalog()
  if (loaded.source === "none") throw Error("Verified catalog is unavailable")
  if (!loaded.snapshotDigest || !DIGEST.test(loaded.snapshotDigest)) throw Error("Verified catalog snapshot digest is unavailable")
  const prepared = await prepareCatalogPackage({ ...deps, catalog: loaded.catalog, packageId: catalogId })
  const gate = deps.advisoryGate({ catalogId, name: prepared.manifest.name, provenance: prepared.manifest.source.kind === "bundled" ? "bundled" : loaded.source })
  if (!gate.allowed) throw Error("advisory " + gate.advisoryId + ": " + gate.reason)
  return { ...prepared, snapshotDigest: loaded.snapshotDigest }
}
function authorization(prepared: PreparedCatalog, scope: PackageScope) {
  const installed = installedPackages().find(pkg => pkg.manifest.id === prepared.manifest.id && pkg.scopeKey === packageScope(scope).scopeKey)
  const previous = installed ? packagesStore().read(db => db.prepare("SELECT capability FROM grants WHERE pkg = ? AND manifest_digest = ?").all(installed.pkg, installed.digest).map(row => String(row.capability))) : null
  return prepared.manifest.entries.map(entry => {
    const requested = packageAuthorizationCapabilitiesV1(entry)
    const added = requested.filter(value => !previous?.includes(value))
    return { key: componentKey(entry), previous, requested, added, removed: previous?.filter(value => !requested.includes(value)) ?? [], requiresConfirmation: previous === null || added.length > 0 }
  })
}
function binding(prepared: PreparedCatalog): PackageAdmissionBindingV1 {
  return { snapshotDigest: prepared.snapshotDigest, envelopeDigest: digest(prepared.manifest), graphDigest: digest(prepared.manifest.entries), itemDigests: Object.fromEntries(prepared.manifest.entries.map(entry => [entry.id, digest(entry)])), capabilityDigest: digest(prepared.manifest.entries.map(entry => [componentKey(entry), packageAuthorizationCapabilitiesV1(entry)])) }
}
function preview(prepared: PreparedCatalog, attemptId: string, scope: PackageScope): PackageAdmissionPreviewV1 {
  const items = authorization(prepared, scope)
  const old = installedPackages().find(pkg => pkg.manifest.id === prepared.manifest.id && pkg.scopeKey === packageScope(scope).scopeKey)
  return { attemptId, binding: binding(prepared), items, plan: { packageId: prepared.manifest.id, version: prepared.manifest.version ?? "", scope: { scope: "global" }, items: prepared.manifest.entries.map((entry, index) => ({ included: true, componentId: entry.id, role: index === 0 ? "root" : "leaf", required: true, key: componentKey(entry), kind: componentKind(entry), name: entry.sourceName, manifestDigest: "sha256:" + digest(prepared.manifest), payloadDigest: "sha256:" + digest(entry), capabilities: packageAuthorizationCapabilitiesV1(entry), prerequisites: prepared.manifest.secrets.filter(need => need.componentId === entry.id).map(need => ({ prerequisiteId: need.id, label: need.label, required: true })), operations: ["write-generation", "write-install-record", "write-capability-grant"] })) }, update: { operation: old ? "update" : "install", packageId: prepared.manifest.id, versionBefore: old?.manifest.version ?? null, versionAfter: prepared.manifest.version ?? null, graphBeforeDigest: old?.digest ?? null, graphAfterDigest: "sha256:" + digest(prepared.manifest), ownerChanged: old?.digest !== "sha256:" + digest(prepared.manifest), components: prepared.manifest.entries.map((entry, index) => ({ componentId: entry.id, kind: componentKind(entry), name: entry.sourceName, key: componentKey(entry), change: old ? "replaced" : "added", requiredBefore: old ? true : null, requiredAfter: true, prerequisiteIds: prepared.manifest.secrets.filter(need => need.componentId === entry.id).map(need => need.id), capabilities: { previous: items[index]!.previous, requested: items[index]!.requested, added: items[index]!.added, removed: items[index]!.removed } })), claims: [], capabilityExpansion: items.some(item => item.added.length > 0) } }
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
      const prepared = await prepare(intent.catalogId, deps)
      if (!intent.authorization) {
        if (issued.has(intent.attemptId)) return { ok: false, reason: "package admission: attemptId was already issued or replayed" }
        const shown = preview(prepared, intent.attemptId, scope)
        issued.add(intent.attemptId)
        attempts.set(intent.attemptId, { binding: shown.binding, scope: intent.scope, catalogId: intent.catalogId, authorization: shown.items })
        return { ok: false, stage: "authorize", reason: "package admission: exact package plan requires confirmation", authorization: shown.items, packageAuthorization: shown }
      }
      const attempt = attempts.get(intent.attemptId)
      attempts.delete(intent.attemptId)
      if (!attempt || attempt.catalogId !== intent.catalogId || canonicalJson(attempt.scope) !== canonicalJson(intent.scope) || canonicalJson(attempt.binding) !== canonicalJson(intent.authorization.binding) || canonicalJson(binding(prepared)) !== canonicalJson(attempt.binding)) return { ok: false, reason: "package admission: stale or tampered authorization binding" }
      if (canonicalJson(Object.keys(intent.authorization.confirmed).sort()) !== canonicalJson(attempt.authorization.map(item => item.key).sort()) || attempt.authorization.some(item => canonicalJson([...(intent.authorization!.confirmed[item.key] ?? [])].sort()) !== canonicalJson([...item.requested].sort()))) return { ok: false, reason: "package admission: confirmed capability set does not exactly match the preview" }
      if (Object.keys(intent.grants?.secrets ?? {}).some(id => !prepared.manifest.secrets.some(need => need.id === id))) return { ok: false, reason: "package admission: secret-undeclared" }
      if (intent.grants && [intent.grants.env, intent.grants.workspace, intent.grants.cnMirror].some(value => value !== undefined)) return { ok: false, reason: "package admission: only signed secret prerequisites are accepted" }
      return await commit(prepared, deps, scope, intent.grants?.secrets)
    } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Package could not be installed" } }
  }
}
/** `packageDigest`(#2000 审计 R2 #1):给了就只装内容摘要与它相同的那份包;目录在此期间换了 ⇒ source-changed,什么也不写。 */
export async function installDesktopPackageV1(packageId: unknown, deps: PackageAdmissionDeps, scope: PackageScope = "global", packageDigest?: string): Promise<PackageAdmissionOutcome> {
  if (typeof packageId !== "string") return { ok: false, reason: "Invalid package identity" }
  try {
    const prepared = await prepare(packageId, deps)
    if (packageDigest !== undefined && catalogPackageDigest(prepared.manifest) !== packageDigest) return { ok: false, code: "source-changed", reason: "The package changed after it was shown" }
    return await commit(prepared, deps, scope)
  }
  catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Package could not be installed" } }
}
async function commit(prepared: PreparedCatalog, deps: PackageAdmissionDeps, scope: PackageScope, secretValues?: Record<string, string>): Promise<PackageAdmissionOutcome> {
  const result = await commitCatalogPackage(deps.userDataPath, prepared, scope, "manual", secretValues ? new Map(Object.entries(secretValues)) : undefined, [...new Set(prepared.manifest.entries.flatMap(packageAuthorizationCapabilitiesV1))])
  const root = prepared.manifest.entries[0]
  return { ok: true, kind: root ? componentKind(root) : "bundle", name: root?.sourceName ?? prepared.manifest.name, manifestDigest: result.manifestDigest, installed: prepared.manifest.entries.map(entry => entry.id), skipped: [], activateMcp: [], ...(result.enabled ? {} : { installedDisabled: true as const }) }
}
export async function readPackageAuthorizationV1(packageId: unknown, deps: PackageAdmissionDeps, scopeKey?: string): Promise<PackageAuthorizationResultV1> {
  if (typeof packageId !== "string") return { ok: false, reason: "Invalid package identity" }
  const graph = packageView().packageGraphs.find(graph => graph.packageId === packageId && (scopeKey === undefined || (graph.effect?.projectPathHash ?? "") === scopeKey))
  const installed = installedPackages().find(pkg => pkg.manifest.id === packageId && (scopeKey === undefined || pkg.scopeKey === scopeKey))
  if (!graph || !installed) return { ok: false, reason: "Package is not installed" }
  const rows = packagesStore().read(db => db.prepare("SELECT secret_id,credential_path FROM package_secrets WHERE pkg = ?").all(installed.pkg))
  const catalogItems: import("../shared/package-admission").PackageAuthorizationItemV1[] = []
  for (const item of installed.entries) {
    if (item.entry.kind !== "mcp" || item.entry.transport === "stdio" || !item.entry.oauth) continue
    const need = item.entry.oauth
    const status = deps.mcpOauthEngine ? await deps.mcpOauthEngine.read(item.hostName) : undefined
    catalogItems.push({ kind: "mcp-oauth", componentId: graph.declarations?.find(declaration => declaration.hostName === item.hostName)?.componentId ?? item.entry.id, prerequisiteId: need.id, serviceName: item.hostName, label: item.entry.sourceName, required: need.required, authenticated: status?.ok === true && status.authenticated, status: status?.ok ? status.status : "unavailable" })
  }
  return { ok: true, packageId, items: [
    ...catalogItems,
    ...installed.manifest.secrets.filter(need => need.componentId !== "$package").map(need => ({ kind: "secret" as const, componentId: graph.declarations?.find(declaration => declaration.hostName === installed.entries.find(item => item.entry.id === need.componentId)?.hostName)?.componentId ?? need.componentId, prerequisiteId: need.id, serviceName: installed.entries.find(item => item.entry.id === need.componentId)?.hostName ?? installed.manifest.name, label: need.label, ...(need.description ? { description: need.description } : {}), ...(need.helpUrl ? { helpUrl: need.helpUrl } : {}), ...(need.optional === undefined ? {} : { optional: need.optional }), saved: rows.some(row => row.secret_id === need.id && existsSync(String(row.credential_path))) })),
    ...pluginOptionAuthorization(deps.root(), graph), ...await pluginVersionAuthorization(deps.root(), graph, deps.versionSuggestion),
  ] }
}

/**
 * #1994 R1 #6:对话框按前置条件 id 交回的值 ⇒ 分成「密钥」与「插件选项」两路。选项(含必填的敏感选项,id 形如
 * `<packageId>#option:<key>`)按包声明的类型写进 `options[key]`;不分开就会被当成未声明的密钥拒掉。
 * 值与声明的类型对不上 ⇒ undefined(调用方报 invalid_input)。
 */
export function splitPackageCredentialValues(
  values: Readonly<Record<string, string>>,
  items: readonly import("../shared/package-admission").PackageAuthorizationItemV1[],
): { secrets: Record<string, string>; options: Record<string, string | number | boolean>; mcpVersions: Record<string, string> } | undefined {
  const secrets: Record<string, string> = {}
  const options: Record<string, string | number | boolean> = {}
  // #2000 UX-03:管理页的设置与连接器版本也经这一个写口;文字设置与版本可以留空(留空 = 用原命令),密钥不能。
  const mcpVersions: Record<string, string> = {}
  for (const [id, value] of Object.entries(values)) {
    const declared = items.find(item => (item.kind === "option" || item.kind === "mcp-version") && item.prerequisiteId === id)
    if (declared?.kind === "mcp-version") {
      mcpVersions[declared.key] = value.trim()
      continue
    }
    const option = declared?.kind === "option" ? declared : undefined
    if (!option) {
      if (!value.trim()) return
      secrets[id] = value
      continue
    }
    if (option.type === "string") options[option.key] = value
    else if (option.type === "number") {
      const number = Number(value.trim())
      if (!value.trim() || !Number.isFinite(number)) return
      options[option.key] = number
    } else if (value === "true" || value === "false") options[option.key] = value === "true"
    else return
  }
  return { secrets, options, mcpVersions }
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
