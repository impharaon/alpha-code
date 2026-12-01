import { canonicalJsonBytes, sha256Hex } from "@codepuppy/kernel"
import { isAbsolute } from "node:path"
import { isSafeCapability } from "../shared/ext-capability-authorization"
import type { AuthorizationConfirmationWire } from "../shared/ext-capability-authorization"
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import { isExtensionName } from "../shared/extension-name"
import { installedPackages, packageView } from "./packages-store/queries"
import { setPackageState, setComponentState, uninstallPackage, packageScope } from "./packages-store/packages"
import { packagesStore } from "./packages-store/service"
import { desktopUserDataPath } from "./user-data-path"
import { installDesktopPackageV1, createPackageAdmissionCoordinator, type PackageAdmissionDeps } from "./package-admission"
import { prepareCatalogEntries } from "./packages-store/catalog-entries"
import { fetchPackageAsset } from "./packages-store/catalog"
import { installPackage } from "./packages-store/packages"
import { capabilitiesForCatalogEntry } from "../shared/ext-capability-authorization"
import { decodeEntryCuration, isReviewExpired } from "../shared/catalog-curation"
import type { InstallReceiptType } from "../preload/types"

export type VerifiedCatalogEntry = { entry: CatalogEntry; channel: "remote" | "cache" | "bundled"; catalogVersion: string }
export type InstallScope = { scope: "global" } | { scope: "project"; projectDir: string }
export type InstallGrants = { secrets?: Record<string, string>; env?: Record<string, string>; cnMirror?: boolean }
export type CatalogInstallIntent = { catalogId: string; scope: InstallScope; grants?: InstallGrants; authorization?: unknown; attemptId?: string }
export type UninstallIntent = { type: InstallReceiptType; name: string; scope: "global" } | { type: InstallReceiptType; name: string; scope: "project"; projectDir: string }
export type SetStateIntent = UninstallIntent & { state: "enabled" | "disabled"; confirmExpiredReview?: boolean }
export type PlannerDeps = PackageAdmissionDeps & { globalRoot(): string; resolveEntry(catalogId: string): Promise<VerifiedCatalogEntry | null>; resolvePackage(packageId: string, version: string): Promise<import("./package-installability").VerifiedPackageResolutionV1 & { channel?: "remote" | "cache" | "bundled" }> }
export type ConfigOutcome = { ok: true } | { ok: false; reason: string; code?: string }
export type CatalogInstallOutcome = Awaited<ReturnType<typeof installDesktopPackageV1>> | { ok: false; stage: "authorize"; reason: string; authorization: import("../shared/ext-capability-authorization").CapabilityDiffWire[] }
export type UninstallOutcome = { ok: true; files?: string[] } | { ok: false; reason: string }

function decodeStringMap(v: unknown, at: string): { ok: true; map: Record<string, string> } | { ok: false; reason: string } {
  if (!record(v)) return { ok: false, reason: `${at}: must be an object of strings` }
  const map: Record<string, string> = {}
  for (const [k, val] of Object.entries(v)) {
    if (typeof val !== "string") return { ok: false, reason: `${at}.${k}: must be a string` }
    if (k.length === 0 || k.length > 128) return { ok: false, reason: `${at}: invalid key` }
    map[k] = val
  }
  return { ok: true, map }
}

/** #348:authorize 确认的严格解码(Codex 裁决 B2 分界:解码层管结构 + 资源边界,引擎管语义 ——
 *  confirmed key ∈ 本次 plan、锁内最新 grants、requested ⊆ confirmed 整集覆盖都在引擎)。
 *  key 用引擎事务 item key 规则(SAFE_KEY/128),不沿用 catalog id 的 200 上限;decidedAt 无通道
 *  (审计戳 main 生成);重建全新 Record,不保留 renderer 对象引用。 */
const TX_ITEM_KEY = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/
const MAX_CONFIRMED_ITEMS = 64 // 对齐引擎单事务 item 规模;超界 = 伪造面,整体拒绝
function decodeAuthorizationConfirmation(
  v: unknown,
): { ok: true; authorization: AuthorizationConfirmationWire } | { ok: false; reason: string } {
  if (!record(v)) return { ok: false, reason: "intent.authorization: must be an object" }
  for (const key of Object.keys(v)) {
    if (key !== "confirmed") return { ok: false, reason: `intent.authorization: unknown key "${key}" — refused` }
  }
  if (!record(v.confirmed)) return { ok: false, reason: "intent.authorization.confirmed: required object" }
  const entries = Object.entries(v.confirmed)
  if (entries.length > MAX_CONFIRMED_ITEMS)
    return { ok: false, reason: `intent.authorization.confirmed: too many items (${entries.length} > ${MAX_CONFIRMED_ITEMS})` }
  const confirmed: Record<string, string[]> = {}
  for (const [key, caps] of entries) {
    if (!TX_ITEM_KEY.test(key)) return { ok: false, reason: `intent.authorization.confirmed: invalid item key "${key}"` }
    if (!Array.isArray(caps) || caps.length > 32)
      return { ok: false, reason: `intent.authorization.confirmed["${key}"]: must be an array of ≤32 capabilities` }
    const seen = new Set<string>()
    const clean: string[] = []
    for (const cap of caps) {
      if (!isSafeCapability(cap)) return { ok: false, reason: `intent.authorization.confirmed["${key}"]: unsafe capability` }
      if (seen.has(cap)) return { ok: false, reason: `intent.authorization.confirmed["${key}"]: duplicate capability "${cap}"` }
      seen.add(cap)
      clean.push(cap)
    }
    confirmed[key] = clean
  }
  return { ok: true, authorization: { confirmed } }
}

function decodeScope(v: unknown): { ok: true; scope: InstallScope } | { ok: false; reason: string } {
  if (!record(v)) return { ok: false, reason: "intent.scope: required object" }
  if (v.scope === "global") {
    for (const key of Object.keys(v)) if (key !== "scope") return { ok: false, reason: `intent.scope: unknown key "${key}" — refused` }
    return { ok: true, scope: { scope: "global" } }
  }
  if (v.scope === "project") {
    for (const key of Object.keys(v)) if (key !== "scope" && key !== "projectDir") return { ok: false, reason: `intent.scope: unknown key "${key}" — refused` }
    if (typeof v.projectDir !== "string" || !isAbsolute(v.projectDir)) return { ok: false, reason: "intent.scope.projectDir: required absolute path" }
    return { ok: true, scope: { scope: "project", projectDir: v.projectDir } }
  }
  return { ok: false, reason: `intent.scope.scope: ${JSON.stringify(v.scope)} not "global" | "project"` }
}

export function decodeCatalogInstallIntent(input: unknown): { ok: true; intent: CatalogInstallIntent } | { ok: false; reason: string } {
  if (!record(input)) return { ok: false, reason: "intent: must be an object" }

  for (const key of Object.keys(input)) {
    if (key !== "catalogId" && key !== "scope" && key !== "grants" && key !== "authorization" && key !== "attemptId")
      return { ok: false, reason: `intent: unknown key "${key}" — renderer-supplied install facts are refused (ADR-028 §1)` }
  }
  if (typeof input.catalogId !== "string" || input.catalogId.length === 0 || input.catalogId.length > 200)
    return { ok: false, reason: "intent.catalogId: required non-empty string" }
  const scope = decodeScope(input.scope)
  if (!scope.ok) return scope
  let grants: InstallGrants | undefined
  if (input.grants !== undefined) {
    if (!record(input.grants)) return { ok: false, reason: "intent.grants: must be an object" }
    for (const key of Object.keys(input.grants)) {
      if (!["secrets", "env", "cnMirror"].includes(key))
        return { ok: false, reason: `intent.grants: unknown key "${key}" — refused` }
    }
    grants = {}
    if (input.grants.secrets !== undefined) {
      const m = decodeStringMap(input.grants.secrets, "intent.grants.secrets")
      if (!m.ok) return m
      grants.secrets = m.map
    }
    if (input.grants.env !== undefined) {
      const m = decodeStringMap(input.grants.env, "intent.grants.env")
      if (!m.ok) return m
      grants.env = m.map
    }
    if (input.grants.cnMirror !== undefined) {
      if (typeof input.grants.cnMirror !== "boolean") return { ok: false, reason: "intent.grants.cnMirror: must be a boolean" }
      grants.cnMirror = input.grants.cnMirror
    }
  }
  if (input.attemptId !== undefined) return { ok: true, intent: input as CatalogInstallIntent }
  let authorization: AuthorizationConfirmationWire | undefined
  if (input.authorization !== undefined) {
    const a = decodeAuthorizationConfirmation(input.authorization)
    if (!a.ok) return a
    authorization = a.authorization
  }
  return {
    ok: true,
    intent: { catalogId: input.catalogId, scope: scope.scope, ...(grants ? { grants } : {}), ...(authorization ? { authorization } : {}) },
  }
}

/** 严格解码卸载意图:type + name + scope(+ projectDir)。绝对路径/receipt 字段没有通道(ADR-028 §1)。 */
export function decodeUninstallIntent(input: unknown): { ok: true; intent: UninstallIntent } | { ok: false; reason: string } {
  if (!record(input)) return { ok: false, reason: "intent: must be an object" }
  for (const key of Object.keys(input)) {
    if (!["type", "name", "scope", "projectDir"].includes(key))
      return { ok: false, reason: `uninstall intent: unknown key "${key}" — renderer-supplied receipts/paths are refused (ADR-028 §1)` }
  }
  if (typeof input.type !== "string" || !["skill", "agent", "command", "mcp", "bundle", "plugin", "cloud"].includes(input.type)) return { ok: false, reason: "intent.type: not a known type" }
  if (typeof input.name !== "string" || !isExtensionName(input.name)) return { ok: false, reason: "intent.name: invalid name" }
  if (input.scope === "global") {
    if (input.projectDir !== undefined) return { ok: false, reason: "intent.projectDir: not allowed for global scope" }
    return { ok: true, intent: { type: input.type as InstallReceiptType, name: input.name, scope: "global" } }
  }
  if (input.scope === "project") {
    if (typeof input.projectDir !== "string" || !isAbsolute(input.projectDir))
      return { ok: false, reason: "intent.projectDir: required absolute path for project scope" }
    return { ok: true, intent: { type: input.type as InstallReceiptType, name: input.name, scope: "project", projectDir: input.projectDir } }
  }
  return { ok: false, reason: `intent.scope: ${JSON.stringify(input.scope)} not "global" | "project"` }
}

export function decodeSetStateIntent(input: unknown): { ok: true; intent: SetStateIntent } | { ok: false; reason: string } {
  if (!record(input)) return { ok: false, reason: "intent: must be an object" }
  const { state, confirmExpiredReview, ...rest } = input
  if (state !== "enabled" && state !== "disabled") return { ok: false, reason: `intent.state: ${JSON.stringify(state)} not "enabled" | "disabled"` }
  if (confirmExpiredReview !== undefined && typeof confirmExpiredReview !== "boolean")
    return { ok: false, reason: `intent.confirmExpiredReview: ${JSON.stringify(confirmExpiredReview)} not a boolean` }
  const base = decodeUninstallIntent(rest)
  if (!base.ok) return base
  return { ok: true, intent: { ...base.intent, state, ...(confirmExpiredReview !== undefined ? { confirmExpiredReview } : {}) } }
}

export async function installCatalog(input: unknown, deps: PlannerDeps): Promise<CatalogInstallOutcome> {
  const decoded = decodeCatalogInstallIntent(input)
  if (!decoded.ok) return decoded
  const intent = decoded.intent
  if (intent.attemptId) return admissionFor(deps)(intent)
  const verified = await deps.resolveEntry(intent.catalogId)
  if (!verified) return { ok: false, reason: `entry not in verified catalog: ${intent.catalogId}` }
  if (intent.scope.scope === "project" && verified.entry.type !== "mcp") return { ok: false, reason: "Project catalog installation supports MCP only" }
  const scope = intent.scope.scope === "global" ? "global" as const : { project: intent.scope.projectDir }
  try {
    packageScope(scope)
    const resolved = await resolveCatalogEntries(verified, deps)
    for (const item of resolved) {
      const gate = deps.advisoryGate({ catalogId: item.entry.id, name: item.entry.name, provenance: item.channel })
      if (!gate.allowed) return { ok: false, reason: `advisory ${gate.advisoryId}: ${gate.reason}` }
    }
    const previous = installedPackages().find(pkg => pkg.manifest.id === intent.catalogId && pkg.scopeKey === packageScope(scope).scopeKey)
    const granted = previous ? packagesStore().read(db => db.prepare("SELECT capability FROM grants WHERE pkg = ? AND manifest_digest = ?").all(previous.pkg, previous.digest).map(row => String(row.capability))) : null
    const authorization = resolved.filter(item => item.entry.type !== "bundle").map(item => {
      const requested = capabilitiesForCatalogEntry(item.entry)
      const added = requested.filter(capability => !granted?.includes(capability))
      return { key: item.entry.type + "--" + item.entry.name, previous: granted, requested: [...requested], added, removed: granted?.filter(capability => !requested.includes(capability as typeof requested[number])) ?? [], requiresConfirmation: granted === null || added.length > 0 }
    })
    const confirmed = record(intent.authorization) && record(intent.authorization.confirmed) ? intent.authorization.confirmed : undefined
    if (authorization.some(item => item.requiresConfirmation && (!Array.isArray(confirmed?.[item.key]) || item.requested.some(capability => !(confirmed![item.key] as unknown[]).includes(capability))))) return { ok: false, stage: "authorize", reason: "Installation capabilities require confirmation", authorization }
    const prepared = await prepareCatalogEntries(verified, resolved, intent.grants ?? {}, deps.fetchAsset ?? fetchPackageAsset)
    if (prepared.manifest.risk.hostCode) return { ok: false, reason: "consent-required", code: "consent-required" }
    const result = await installPackage(packagesStore(), deps.userDataPath, { manifest: prepared.manifest, scope, componentNames: prepared.names, componentStates: prepared.states, secrets: prepared.values, grants: prepared.capabilities, readFile: async path => prepared.files.get(path)! })
    return { ok: true, kind: verified.entry.type, name: verified.entry.name, manifestDigest: result.manifestDigest, installed: prepared.manifest.entries.map(entry => entry.id), skipped: [], activateMcp: prepared.manifest.entries.flatMap(entry => entry.kind === "mcp" && prepared.states.get(entry.id) ? [prepared.names.get(entry.id)!] : []), ...(prepared.states.size && [...prepared.states.values()].every(enabled => !enabled) ? { installedDisabled: true as const } : {}) }
  } catch (cause) { return { ok: false, reason: cause instanceof Error ? cause.message : "Catalog package could not be installed" } }
}
const admissions = new Map<string, ReturnType<typeof createPackageAdmissionCoordinator>>()
function admissionFor(deps: PackageAdmissionDeps) {
  const existing = admissions.get(deps.userDataPath)
  if (existing) return existing
  const coordinator = createPackageAdmissionCoordinator(deps)
  admissions.set(deps.userDataPath, coordinator)
  return coordinator
}
export async function uninstallByKey(input: unknown, _deps?: unknown): Promise<UninstallOutcome> {
  const decoded = decodeUninstallIntent(input)
  if (!decoded.ok) return decoded
  try {
  const scope = decoded.intent.scope === "global" ? "global" : { project: decoded.intent.projectDir }
  const key = packageScope(scope).scopeKey
  const pkg = installedPackages().find(pkg => pkg.scopeKey === key && (decoded.intent.type === "bundle" ? packageView().packageGraphs.some(graph => graph.packageId === pkg.manifest.id && graph.root.name === decoded.intent.name) : pkg.entries.some(item => item.entry.kind === decoded.intent.type && item.hostName === decoded.intent.name)))
  if (!pkg) return { ok: false, reason: "Package is not installed in this scope" }
  if (decoded.intent.type !== "bundle" && pkg.manifest.entries.length > 1) return { ok: false, reason: "This component belongs to a package; remove the package to uninstall it" }
  await uninstallPackage(packagesStore(), pkg.manifest.id, pkg.scope)
  return { ok: true, files: [] }
} catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Package action could not be completed" } }
}
export async function setPackageStateV1(input: unknown, deps?: Pick<PlannerDeps, "advisoryGate" | "resolveEntry" | "resolvePackage">): Promise<ConfigOutcome> {
  if (!record(input) || Object.keys(input).some(key => !["packageId", "state", "projectDir"].includes(key)) || typeof input.packageId !== "string" || !["enabled", "disabled"].includes(String(input.state)) || input.projectDir !== undefined && typeof input.projectDir !== "string") return { ok: false, reason: "Invalid package state action" }
  try {
  const scope = typeof input.projectDir === "string" ? { project: input.projectDir } : "global" as const
  const pkg = installedPackages().find(pkg => pkg.manifest.id === input.packageId && pkg.scopeKey === packageScope(scope).scopeKey)
  if (!pkg) return { ok: false, reason: "Package is not installed in this scope" }
  if (input.state === "enabled" && deps) {
    const result = deps.advisoryGate({ catalogId: pkg.manifest.id, name: pkg.manifest.name, provenance: pkg.manifest.ownership.curated ? "cache" : "bundled" })
    if (!result.allowed) return { ok: false, reason: `advisory ${result.advisoryId}: ${result.reason}` }
  }
  if (input.state === "enabled" && pkg.manifest.ownership.curated) {
    const verified = deps ? await verifyCatalogActivation(pkg, deps, false) : { ok: false as const, reason: "Verified catalog is unavailable" }
    if (!verified.ok) return verified
  }
  try { await setPackageState(packagesStore(), desktopUserDataPath(), pkg.manifest.id, scope, input.state === "enabled"); return { ok: true } }
  catch (cause) { const reason = cause instanceof Error ? cause.message : "Package state could not be saved"; return { ok: false, reason, code: reason } }
} catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Package action could not be completed" } }
}
export async function setInstallStateByKey(input: unknown, deps?: Pick<PlannerDeps, "advisoryGate" | "resolveEntry" | "resolvePackage">) {
  const decoded = decodeSetStateIntent(input)
  if (!decoded.ok) return decoded
  try {
  const scope = decoded.intent.scope === "global" ? "global" : { project: decoded.intent.projectDir }
  const pkg = installedPackages().find(pkg => pkg.scopeKey === packageScope(scope).scopeKey && pkg.entries.some(item => item.entry.kind === decoded.intent.type && item.hostName === decoded.intent.name))
  if (!pkg) return { ok: false as const, reason: "Package is not installed in this scope" }
  if (decoded.intent.state === "enabled" && deps) {
    const gate = deps.advisoryGate({ catalogId: pkg.manifest.id, name: pkg.manifest.name, provenance: pkg.manifest.source.kind === "bundled" || !pkg.manifest.ownership.curated ? "bundled" : "cache" })
    if (!gate.allowed) return { ok: false as const, reason: `advisory ${gate.advisoryId}: ${gate.reason}` }
  }
  const entry = pkg.entries.find(item => item.entry.kind === decoded.intent.type && item.hostName === decoded.intent.name)!
  if (decoded.intent.state === "enabled" && pkg.manifest.ownership.curated) {
    const verified = deps ? await verifyCatalogActivation(pkg, deps, decoded.intent.confirmExpiredReview === true) : { ok: false as const, reason: "Verified catalog is unavailable" }
    if (!verified.ok) return verified
  }
  try { await setComponentState(packagesStore(), desktopUserDataPath(), pkg.manifest.id, scope, entry.entry.id, decoded.intent.state === "enabled"); return { ok: true as const } }
  catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Component state could not be saved" } }
} catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Package action could not be completed" } }
}
async function resolveCatalogEntries(verified: VerifiedCatalogEntry, deps: Pick<PlannerDeps, "resolveEntry">) {
  const resolved = [verified]
  if (verified.entry.type !== "bundle") return resolved
  for (const child of [...verified.entry.bundleItems ?? []].sort((a, b) => a.installOrder - b.installOrder)) {
    const item = await deps.resolveEntry(child.catalogEntryId)
    if (!item) { if (child.optional) continue; throw Error("Required catalog entry is unavailable: " + child.catalogEntryId) }
    if (item.entry.type === "bundle") throw Error("Nested catalog bundles are unsupported")
    resolved.push(item)
  }
  return resolved
}
async function verifyCatalogActivation(pkg: ReturnType<typeof installedPackages>[number], deps: Pick<PlannerDeps, "resolveEntry" | "resolvePackage">, confirmExpiredReview: boolean): Promise<ConfigOutcome> {
  try {
    const root = await deps.resolveEntry(pkg.manifest.id)
    if (!root) {
      const resolved = await deps.resolvePackage(pkg.manifest.id, pkg.manifest.version ?? "")
      if (resolved.status !== "found") return { ok: false, code: "curation-unverifiable", reason: "Installed package is unavailable in the verified catalog" }
      if (resolved.identity.packageId !== pkg.manifest.id || resolved.identity.version !== pkg.manifest.version || pkg.manifest.source.kind !== "listing" || resolved.identity.envelopeDigest !== pkg.manifest.source.integrity) return { ok: false, code: "curation-unverifiable", reason: "Verified catalog content does not match the installed package" }
      return { ok: true }
    }
    const entries = await resolveCatalogEntries(root, deps)
    for (const item of entries) {
      const policy = decodeEntryCuration(item.entry)
      if (policy.kind === "curated" && policy.curation.activationPolicy === "session-grant") return { ok: false, code: "session-grant-persistent-enable", reason: "This connector is enabled for a session only" }
      if (policy.kind === "curated" && isReviewExpired(policy.curation, new Date().toISOString()) && !confirmExpiredReview) return { ok: false, code: "expired-review-confirmation-required", reason: "Security review expired; enabling requires explicit confirmation" }
    }
    if (pkg.manifest.source.kind !== "listing" || pkg.manifest.source.integrity !== `sha256:${sha256Hex(canonicalJsonBytes(entries.map(item => item.entry)))}`) return { ok: false, code: "curation-unverifiable", reason: "Verified catalog content does not match the installed package" }
    return { ok: true }
  } catch { return { ok: false, code: "curation-unverifiable", reason: "Verified catalog is unavailable" } }
}
export function cloudDesiredStateGate(packageId: string, _catalogId?: string) {
  const pkg = installedPackages().find(pkg => pkg.manifest.id === packageId && pkg.entries.some(item => item.entry.kind === "cloud"))
  return pkg?.enabled ? { allowed: true as const } : { allowed: false as const, reason: "Cloud package is disabled or not installed" }
}
function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
