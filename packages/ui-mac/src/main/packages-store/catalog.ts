import { RETIRED_OFFICE_MCP_REASON } from "../ext-mcp-policy"
import { isRetiredOfficeMcp, retiredCommunityOfficeFor } from "../../shared/office-advisories"
import { isLocalPackageId, LOCAL_PACKAGE_ID_PREFIX } from "../../shared/local-package-namespace"
import { initialDesiredState } from "../../shared/ext-install-policy"
import { canonicalJsonBytes, convertPluginTree, KERNEL_REVISION, pluginText, pluginTreeDigest, sha256Hex, type EntryV2, type Invocation, type PluginPackageV2, type SecretNeed, type Text, type TreeNode } from "@codepuppy/kernel"
import { PACKAGE_FETCH_TIMEOUT_MS, evaluatePackageForHost, validateCatalogPackageShape, type PackageAcceptedFactsV1, type PackageInstallabilityDeps } from "../package-installability"
import type { MarkdownAssetRefV1 } from "../../shared/host-extension-package-contract/decoder"
import type { PackageConnectionReferenceV1 } from "../../shared/package-codepuppy-connection"
export type PackageAssetRefV1 = Pick<MarkdownAssetRefV1, "sha256" | "bytes" | "url">
import { installPackage, packageScope, type PackageScope } from "./packages"
import { packagesStore } from "./service"

/** S11-D keeps the verified V1 catalog. Only its accepted installation facts become canonical ledger rows. */
export async function prepareCatalogPackage(input: { catalog: unknown; packageId: string; installability?: PackageInstallabilityDeps; fetchAsset?: (ref: PackageAssetRefV1) => Promise<Uint8Array> }) {
  if (isLocalPackageId(input.packageId)) throw Error(`catalog package ID prefix ${LOCAL_PACKAGE_ID_PREFIX} is reserved for locally imported packages`)
  const { facts, view } = await acceptedCatalogPackage(input)
  if (retiredCommunityOfficeFor({ id: facts.envelope.prelude.packageId })) throw Error(RETIRED_OFFICE_MCP_REASON)
  const files = new Map<string, Uint8Array>()
  const entries: EntryV2[] = []
  const secrets: SecretNeed[] = []
  const names = new Map<string, string>()
  const root = facts.envelope.prelude
  const ownership = { authored: root.packageId, curated: true, distributed: "codepuppy" as const, supportTier: "curated" as const }
  const fetchVerified = async (ref: PackageAssetRefV1) => {
    try {
      const bytes = await (input.fetchAsset ?? fetchPackageAsset)(ref)
      if (bytes.length !== ref.bytes || sha256Hex(bytes) !== ref.sha256) throw Error("Package asset failed verification")
      return bytes
    } catch { throw Error("package admission: package asset unavailable or failed integrity") }
  }
  for (const component of [...facts.components].sort((a, b) => Number(b.role === "root") - Number(a.role === "root"))) {
    const payload = component.payload
    const official = (payload.schema === "codepuppy.host-extension-package.payload.mcp-local.v1" || payload.schema === "codepuppy.host-extension-package.payload.mcp-remote.v1") && payload.behavior.officialRecipe !== undefined
    const id = component.component.id
    const name = id.slice(id.indexOf(":") + 1)
    if ((payload.schema === "codepuppy.host-extension-package.payload.mcp-local.v1" || payload.schema === "codepuppy.host-extension-package.payload.mcp-remote.v1") && (retiredCommunityOfficeFor({ id }) || isRetiredOfficeMcp(name, payload.behavior))) throw Error(RETIRED_OFFICE_MCP_REASON)
    const sourcePath = "components/" + name + "/definition.json"
    const secretText = (value: string): Text => {
      const parts: Text[number][] = []
      let offset = 0
      for (const match of value.matchAll(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g)) {
        const need = component.prerequisite.items.find(need => need.target.variable === match[1])
        if (!need) continue
        if (match.index! > offset) parts.push(value.slice(offset, match.index))
        parts.push({ secret: official ? need.target.variable : need.prerequisiteId })
        offset = match.index! + match[0].length
      }
      if (offset < value.length) parts.push(value.slice(offset))
      return parts.length ? parts : pluginText(value)
    }
    for (const need of component.prerequisite.items) secrets.push({ id: official ? need.target.variable : need.prerequisiteId, componentId: id, label: need.label, targets: [] })
    if (payload.schema === "codepuppy.host-extension-package.payload.plugin-package.v1") {
      for (const ref of payload.blobs) {
        const bytes = await fetchVerified(ref)
        for (const node of payload.description.tree) if (node.kind === "file" && node.digest === "sha256:" + ref.sha256) files.set(node.path, bytes)
      }
      const manifest: PluginPackageV2 = { ...payload.description, schema: "codepuppy.plugin-package.v2", id: root.packageId, version: root.version, source: { ...payload.description.source, kind: "listing", locator: root.packageId, integrity: `sha256:${sha256Hex(canonicalJsonBytes(facts.envelope))}` }, ownership, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false } }
      for (const node of manifest.tree) if (node.kind === "file" && node.bytes === 0) files.set(node.path, new Uint8Array())
      return { manifest, files, componentNames: undefined, facts, view }
    }
    if (payload.schema === "codepuppy.host-extension-package.payload.skill.v1" || payload.schema === "codepuppy.host-extension-package.payload.agent.v1") {
      const assets = payload.schema === "codepuppy.host-extension-package.payload.skill.v1" ? payload.behavior.files.map(ref => ({ ...ref, path: "skills/" + name + "/" + ref.path })) : [{ ...payload.behavior.asset, path: "agents/" + name + ".md" }]
      const captured = new Map<string, Uint8Array>()
      for (const ref of assets) { const bytes = await fetchVerified(ref); captured.set(ref.path, bytes); files.set(ref.path, bytes) }
      const tree: TreeNode[] = [...captured].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }))
      const converted = await convertPluginTree({ source: { kind: "listing", locator: id }, materialization: "copy", nodes: tree, readFile: async path => captured.get(path)! }, { id: root.packageId, ownership })
      const entry = converted.package.entries.find(entry => entry.kind === (payload.schema === "codepuppy.host-extension-package.payload.skill.v1" ? "skill" : "agent"))
      if (!entry) throw Error("Package instruction cannot be decoded")
      entries.push({ ...entry, id, sourceName: name })
      names.set(id, name)
      continue
    }
    if (payload.schema === "codepuppy.host-extension-package.payload.command.v1") {
      if (name === "init" || name === "review" || name === "customize-opencode") throw Error(`package admission: command name "${name}" is reserved (engine builtin or factory governance name) — refusing the whole package (R1-1)`)
      const bytes = await fetchVerified(payload.behavior.template)
      const body = (() => {
        try { return new TextDecoder("utf-8", { fatal: true }).decode(bytes) }
        catch { throw Error("package admission: command template is not valid UTF-8") }
      })()
      files.set(sourcePath, bytes)
      entries.push({ id, sourcePath, sourceName: name, kind: "command", instruction: pluginText(payload.behavior.description ? "---\ndescription: " + JSON.stringify(payload.behavior.description) + "\n---\n" + body : body, "instruction"), invocation: { ...invocation(), fork: payload.behavior.subtask ?? false, ...(payload.behavior.agent ? { agent: payload.behavior.agent } : {}), ...(payload.behavior.model ? { model: modelHint(payload.behavior.model) } : {}) } })
      names.set(id, name)
      continue
    }
    if (payload.schema === "codepuppy.host-extension-package.payload.cloud.v1") entries.push({ id, sourcePath, sourceName: name, kind: "cloud", behavior: payload.behavior })
    if (payload.schema === "codepuppy.host-extension-package.payload.mcp-local.v1") entries.push({ id, sourcePath, sourceName: name, kind: "mcp", transport: "stdio", command: payload.behavior.command.map(value => pluginText(value)), environment: payload.behavior.officialRecipe ? {} : { ...Object.fromEntries(Object.entries(payload.behavior.environment).map(([key, value]) => [key, secretText(value)])), ...Object.fromEntries(component.prerequisite.items.filter(need => need.target.kind === "mcp-environment").map(need => [need.target.variable, [{ secret: need.prerequisiteId }]])) }, ...(payload.behavior.officialRecipe ? { officialRecipe: payload.behavior.officialRecipe } : {}) })
    if (payload.schema === "codepuppy.host-extension-package.payload.mcp-remote.v1") entries.push({ id, sourcePath, sourceName: name, kind: "mcp", transport: "http", url: pluginText(payload.behavior.url), headers: Object.fromEntries(Object.entries(payload.behavior.headersTemplate).map(([key, value]) => [key, secretText(value)])), ...(payload.behavior.officialRecipe ? { officialRecipe: payload.behavior.officialRecipe } : {}), ...(payload.behavior.auth === "none" ? { oauth: false } : component.oauth.items[0] ? { oauth: { id: component.oauth.items[0].prerequisiteId, componentId: id, kind: "mcp-oauth", required: component.oauth.items[0].required, serviceId: component.oauth.items[0].serviceId, serverUrl: component.oauth.items[0].serverUrl } } : {}) })
    const entry = entries.find(entry => entry.id === id)
    if (!entry) throw Error("Unsupported accepted package component")
    files.set(sourcePath, canonicalJsonBytes(entry))
    names.set(id, name)
  }
  const tree: TreeNode[] = [...files].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }))
  const manifest: PluginPackageV2 = { schema: "codepuppy.plugin-package.v2", id: root.packageId, provider: "bundled", name: root.packageId.slice(root.packageId.indexOf(":") + 1), version: root.version, description: facts.envelope.presentation.description, ...({ presentation: { displayName: facts.envelope.presentation.displayName, ...(typeof facts.envelope.listing?.category === "string" ? { category: facts.envelope.listing!.category as string } : {}) } }), source: { kind: "listing", locator: root.packageId, integrity: `sha256:${sha256Hex(canonicalJsonBytes(facts.envelope))}` }, entries, secrets, diagnostics: [], ownership, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  return { manifest, files, componentNames: names, facts, view }
}

export function commitCatalogPackage(userDataPath: string, prepared: Awaited<ReturnType<typeof prepareCatalogPackage>>, scope: PackageScope, activation: "automatic" | "manual", secrets?: ReadonlyMap<string, string>, grants?: readonly string[], connectionBindings?: readonly PackageConnectionReferenceV1[], desiredState?: "enabled" | "disabled") {
  const prior = packagesStore().read(db => db.prepare("SELECT entry_id, enabled FROM components JOIN packages USING(pkg) WHERE package_id = ? AND packages.scope_key = ?").all(prepared.manifest.id, scope === "global" ? "" : packageScope(scope).scopeKey))
  const componentStates = new Map(prepared.manifest.entries.map(entry => [entry.id, prior.some(row => row.entry_id === entry.id) ? prior.find(row => row.entry_id === entry.id)!.enabled === 1 : activation === "automatic" || initialDesiredState({ origin: "catalog", kind: entry.kind }) === "enabled"]))
  if (prepared.manifest.risk.hostCode) throw Error("consent-required")
  return installPackage(packagesStore(), userDataPath, { manifest: prepared.manifest, componentStates, scope, componentNames: prepared.componentNames, readFile: async path => prepared.files.get(path) ?? Promise.reject(Error("Package asset is missing")), secrets, grants, connectionBindings, desiredState })
}
function invocation(): Invocation { return { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal", paths: [], preloadSkills: [] } }
function modelHint(value: string) { const slash = value.indexOf("/"); return slash > 0 ? { providerID: value.slice(0, slash), modelID: value.slice(slash + 1) } : { alias: value } }
export async function fetchPackageAsset(ref: PackageAssetRefV1) {
  const url = new URL(ref.url)
  if (url.protocol !== "https:" || url.username || url.password) throw Error("Package asset URL must use HTTPS without credentials")
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), PACKAGE_FETCH_TIMEOUT_MS)
  try {
    const response = await fetch(url, { redirect: "error", signal: controller.signal })
    if (!response.ok) throw Error("Package asset could not be downloaded")
    if (response.url) {
      const final = new URL(response.url)
      if (final.protocol !== "https:" || final.username || final.password) throw Error("Package asset redirected outside HTTPS")
    }
    if (!response.body) return new Uint8Array()
    const reader = response.body.getReader()
    const chunks: Uint8Array[] = []
    let total = 0
    try { for (;;) { const chunk = await reader.read(); if (chunk.done) break; total += chunk.value.length; if (total > ref.bytes) { await reader.cancel(); throw Error("Package asset exceeds its declared size") }; chunks.push(chunk.value) } } finally { reader.releaseLock() }
    const bytes = new Uint8Array(total)
    let offset = 0
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length }
    return bytes
  } finally { clearTimeout(timer) }
}

export async function acceptedCatalogPackage(input: { catalog: unknown; packageId: string; version?: string; installability?: PackageInstallabilityDeps }) {
  const validated = validateCatalogPackageShape(input.catalog)
  if (!validated.ok) throw Error(validated.error)
  const selected = validated.packages.find(item => item.prelude.packageId === input.packageId && (input.version === undefined || item.prelude.version === input.version))
  if (!selected) throw Error("Package is not in the verified catalog")
  let accepted: PackageAcceptedFactsV1 | undefined
  const view = await evaluatePackageForHost(selected.envelope, { ...input.installability, accepted: facts => { accepted = facts } })
  if (!accepted || view.verdict !== "compatible") throw Error(view.action.reasonCode)
  const facts = accepted
  return { facts, view }
}
