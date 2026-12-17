import { mainOutboundFetch } from "./main-outbound"
import { createHash, randomUUID } from "node:crypto"
import { posix, join } from "node:path"
import { readdir, lstat, readFile, readlink } from "node:fs/promises"
import { gunzip } from "node:zlib"
import { readMarketplace, convertPluginTree, convertMcpServerDefinition, PLUGIN_NPM_REGISTRY } from "@codepuppy/kernel"
import type { Capture, CommandPluginSource, ConnectorSetup, ConvertedPlugin, Json, LinkedNode, MarketplaceEntry, Source, TreeNode, PluginPackageV2, Text } from "@codepuppy/kernel"
import { canonicalJson, parseImageReference, pinContainerImages, pluginRelativePath, type ConnectorApp, type Sha256 } from "@codepuppy/kernel"
import type { DockerStateV1 } from "./container-connectors"
import { catalogPackageDigest } from "./catalog-package-digest"
import type { CommandSourceBinding } from "../shared/installed-plugin-package"
import { ONE_LOCAL_CONNECTOR_NEEDED, sourceCommandFailure, type ConnectorDeclarationV1, type CreatedPluginDraftV1, type InstallConnectsV1, type InstallSourceRefV1 } from "../shared/plugin-install"
import type { PackageScope } from "./packages-store/packages"

import type { PackageGraphAnnotationsV1 } from "../shared/plugin-install"

import { PLUGIN_SOURCE_REQUEST_TIMEOUT_MS, PLUGIN_SOURCE_DEADLINE_MS } from "../shared/plugin-source-timing"
import { CODEPUPPY_GITHUB_RELAY_HOST } from "../shared/codepuppy-config"
import { pluginMcpLoopback } from "@opencode/util/codepuppy-plugin-mcp"

export type PluginSourceIdV1 = "catalog" | "claude-marketplace" | "codex-marketplace" | "opencode-npm" | "mcp-registry"
export type SourceStatusV1 =
  | { source: PluginSourceIdV1; status: "ok"; matched: number; skipped: number }
  | { source: PluginSourceIdV1; status: "failed"; reason: "network" | "http" | "format"; detail: string }
export type CandidateV1 = {
  id: string; source: PluginSourceIdV1; name: string; displayName: string; description: string; kind: "plugin" | "mcp" | "skill" | "agent"
  sameAs?: string
  installed?: { packageId: string; enabled: boolean }
  publisher?: { kind: "github"; account: string } | { kind: "domain"; domain: string }
  /** #2000: where it runs — on this Mac (`local`) or as a hosted service (`cloud`); absent when the source does not say. */
  runs?: "local" | "cloud"
  /** #2000: the user must sign in or enter a key or setting before it works. */
  needsLogin?: boolean
  /** #2000: the app, add-on and last user step a local connector in it needs, as its catalog entry declares (kernel revision 6). */
  setup?: ConnectorSetup
  /** #2000: the loopback ports on this Mac its local connector reaches (an app add-on's server), as the package declares. */
  loopbackPorts?: number[]
  /** Revision 7: the app (by bundle ID) whose own open endpoints its local connector reaches while it runs. */
  appEndpoints?: ConnectorApp
  /** Revision 7: its local connector is this container image (not pinned yet when searched). */
  container?: { image: string }
  upstream: { repository?: string; commit?: string; path?: string; serverName?: string; version?: string; npm?: string }
}
/**
 * #2000: `runs` / `needsLogin` read from the package install would produce, and the `setup` and `loopbackPorts` its local
 * connector declares; a package with no entries says none of them.
 */
export function candidateRuntime(pkg: Pick<PluginPackageV2, "entries" | "secrets">): Pick<CandidateV1, "runs" | "needsLogin" | "setup" | "loopbackPorts" | "appEndpoints" | "container"> {
  if (!pkg.entries.length) return {}
  // #2000 C5: an http / sse connector at this Mac's loopback address is an app's own local server, so it runs here.
  const hosted = pkg.entries.some((entry) => entry.kind === "cloud" || (entry.kind === "mcp" && entry.transport !== "stdio" && !loopbackPort(entry)))
  const local = pkg.entries.flatMap((entry) => (entry.kind === "mcp" && entry.transport === "stdio" ? [entry] : []))
  const setup = local.find((entry) => entry.setup)?.setup
  const server = pkg.entries.map(loopbackPort).find((port) => port !== undefined)
  const ports = local.find((entry) => entry.loopbackPorts?.length)?.loopbackPorts ?? (server ? [server] : undefined)
  const app = local.find((entry) => entry.appEndpoints)?.appEndpoints
  const container = local.find((entry) => entry.container)?.container
  return { runs: hosted ? "cloud" : "local", needsLogin: packageNeeds(pkg).length > 0, ...(setup ? { setup } : {}), ...(ports ? { loopbackPorts: [...ports] } : {}), ...(app ? { appEndpoints: { bundleId: app.bundleId } } : {}), ...(container ? { container: { image: container.image } } : {}) }
}
/**
 * U-27: what a package needs from the user before it works — the search result and the install card both read this. A key it
 * declares, or an account it declares required; an account the service only offers is not a need (after install, the status
 * says 需要登录 when the service asks for one).
 */
function packageNeeds(pkg: Pick<PluginPackageV2, "entries" | "secrets">): InstallSubjectNeedV1[] {
  return [
    ...(pkg.entries.some((entry) => entry.kind === "mcp" && entry.transport !== "stdio" && !!entry.oauth && entry.oauth.required) ? ["sign-in" as const] : []),
    ...(pkg.secrets.length > 0 ? ["key" as const] : []),
  ]
}
/** #2000 C5: the port of an http / sse connector whose literal address is this Mac's loopback; undefined for any other entry. */
function loopbackPort(entry: PluginPackageV2["entries"][number]): number | undefined {
  if (entry.kind !== "mcp" || entry.transport === "stdio" || !entry.url.every((part) => typeof part === "string")) return
  const text = entry.url.join("")
  const url = URL.canParse(text) ? new URL(text) : undefined
  return url && pluginMcpLoopback(url) ? Number(url.port) || (url.protocol === "https:" ? 443 : 80) : undefined
}
export type { DockerStateV1 }
/** `docker` (DESIGN-connector-local-reach C-1/C-2): given only when a candidate runs in a container — main's Docker state now. */
export type SourceSearchResultV1 = { searchId: string; query: string; sources: SourceStatusV1[]; candidates: CandidateV1[]; docker?: DockerStateV1 }
export const PLUGIN_SOURCE_ORDER: readonly PluginSourceIdV1[] = ["catalog", "claude-marketplace", "codex-marketplace", "opencode-npm", "mcp-registry"]
export function allPluginSourcesSucceeded(sources: readonly SourceStatusV1[] | undefined): boolean {
  return !!sources && sources.every((source) => source.status === "ok") &&
    PLUGIN_SOURCE_ORDER.every((required) => sources.some((source) => source.source === required))
}

const MARKETPLACES = [
  { source: "claude-marketplace", ecosystem: "claude", repository: "https://github.com/anthropics/claude-plugins-official", manifest: ".claude-plugin/marketplace.json" },
  { source: "codex-marketplace", ecosystem: "codex", repository: "https://github.com/openai/plugins", manifest: ".agents/plugins/marketplace.json" },
] as const
/** The official marketplace of each ecosystem, where an entry that points at its own repository is listed. */
export const MARKETPLACE_REPOSITORIES = { claude: MARKETPLACES[0].repository, codex: MARKETPLACES[1].repository } as const
/** #1994:确定性市场坐标 `marketplace:<claude|codex>:<owner>/<repository>#<plugin>`(GitHub 仓库名与插件名的字符集)。 */
const MARKETPLACE_COORDINATE = /^marketplace:(claude|codex):([A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100})#([A-Za-z0-9_.@-][A-Za-z0-9_.@ -]{0,199})$/
export function parseMarketplaceCoordinate(id: string): { ecosystem: "claude" | "codex"; repository: string; plugin: string } | undefined {
  const match = MARKETPLACE_COORDINATE.exec(id)
  return match ? { ecosystem: match[1] as "claude" | "codex", repository: match[2]!, plugin: match[3]! } : undefined
}
const MCP_REGISTRY = "https://registry.modelcontextprotocol.io/v0.1/servers"
/**
 * #2000: an index search candidate's ID names its exact source, so it still resolves after an app restart — a Registry server
 * version, an npm package version, or the #1994 marketplace coordinate.
 */
const REGISTRY_COORDINATE = /^mcp-registry:([^\s@/]+\/[^\s@]+)@(\S+)$/
const NPM_COORDINATE = /^npm:((?:@[^\s@/]+\/)?[^\s@/]+)@(\S+)$/
// DESIGN-domestic-cloud-connectivity §4.7:市场清单经香港转发入口的那一次最多等这么久,之后改取原地址。
const MARKETPLACE_RELAY_TIMEOUT_MS = 10_000
const NPM_REGISTRY = PLUGIN_NPM_REGISTRY
const PYPI_REGISTRY = "https://pypi.org/pypi"
// Largest recorded marketplace download is 25.8MB; leave ample room for real bundles.
const SOURCE_DOWNLOAD_MAX_BYTES = 128 * 1024 * 1024
const SOURCE_UNPACK_MAX_BYTES = 512 * 1024 * 1024
type Archive = { commit?: string; members: Map<string, { node: TreeNode; bytes?: Uint8Array }> }
type IndexedSourceCandidate = { candidate: CandidateV1 } & (
  | { kind: "marketplace"; entry: MarketplaceEntry; market: typeof MARKETPLACES[number] }
  | { kind: "mcp-registry"; serverName: string; version: string }
  | { kind: "npm"; name: string; version: string }
)
type SourceCandidate = IndexedSourceCandidate | { kind: "captured"; candidate: { id: string; displayName?: string }; source?: MarketplaceEntry["source"]; capture(): Promise<Capture> }
export type PreparedPluginSourceV1 =
  | { kind: "package"; candidateId: string; displayName: string }
  | { kind: "marketplace"; entries: { id: string; pluginKey: string; displayName: string; description: string; source: "local-folder" | "claude-marketplace" | "codex-marketplace" }[] }

/** Private picker/Git preparation transport; the frozen candidate and install DTOs stay unchanged. */
export type PreparePluginSourceInputV1 = { kind: "folder" } | { kind: "git"; url: string }
export type PreparePluginSourceResultV1 = { ok: true; prepared: PreparedPluginSourceV1 } | { ok: false; detail: string; canceled?: true }

type SourceFailure = { ok: false; code: "unknown-id" | "source-unreachable" | "source-changed"; detail: string }
type PluginPackage = PluginPackageV2

export function pluginSourceIdentity(source: Source, publisher?: CandidateV1["publisher"]) {
  return { id: "local:" + createHash("sha256").update(JSON.stringify(source)).digest("hex").slice(0, 32), ownership: { authored: publisher?.kind === "github" ? "github:" + publisher.account : publisher?.kind === "domain" ? "domain:" + publisher.domain : source.repository ?? source.locator, curated: false, distributed: "third-party" as const, supportTier: "community" as const } }
}

type ConvertedCandidate = Awaited<ReturnType<typeof convertPluginTree>> & { ok: true; capture: Capture; runtimeIdentity: string | undefined; publisher?: CandidateV1["publisher"]; commandSource?: Omit<CommandSourceBinding, "identity"> }
type CatalogContents = PluginPackageV2
/**
 * #2000(冻结稿 #hub-in-chat):助手发起安装时审批卡上的主题 —— 名称与来源,外加卡上「安装 <名称> 连接器？」的种类和
 * 「内容 / 需要」两行。种类来自候选,内容与需要来自已验目录包;referenceDigest 同时绑住那份包的内容(审计 R2 #1)。
 */
export type InstallSubjectV1 = {
  name: string
  source: PluginSourceIdV1 | "created"
  kind?: CandidateV1["kind"]
  contents?: InstallSubjectContentsV1
  needs?: InstallSubjectNeedV1[]
  /** 目录包写明的出品方(`ownership.authored`:Code Puppy / 官方上游 / 第三方社区);没写或认不出 ⇒ 不写,卡上「来源」仍是定制中心。 */
  publisher?: InstallSubjectPublisherV1
  /** #2000:安装计划里每个会被放行连这台 Mac 上端口的本机连接器,卡上各一行(连哪个应用或连接器、哪些端口)。 */
  connects?: InstallConnectsV1[]
  /** #2000:这个候选或自制插件会按定制中心里同一个条目安装,端口只按该条目自己声明的给。 */
  listed?: true
}
export type { InstallConnectsV1 }
/** #2000: what an install call names — a main-issued, catalog or coordinate ID, or the user's own plugin draft. */
export type InstallRefV1 = string | { kind: "created"; draft: CreatedPluginDraftV1 }
/** The key an install ref's plan is held (and released) under: its ID, or the user's own plugin draft's content. */
export function installRefKey(ref: InstallRefV1): string {
  return typeof ref === "string" ? ref : "created:" + createHash("sha256").update(canonicalJson(ref.draft)).digest("hex")
}
/**
 * #2000: what an assistant's install call (hub_install / hub_create) states besides its ref: a declaration for the package's one
 * local connector, and where it installs. The hub's own installs pass none.
 */
export type InstallCallV1 = { connector?: ConnectorDeclarationV1; scope?: PackageScope }
/** #2000: a source that commits a plan made before approval — a catalog package at its digest, or a planned candidate / own plugin. */
export function installPlanned(source: ResolvedInstallSourceV1): boolean {
  return source.kind === "catalog" ? source.packageDigest !== undefined : source.plan !== undefined && (source.plan.kind === "package" || source.plan.packageDigest !== undefined)
}
/**
 * #2000: everything an install would let a local connector reach is on a line of the approved card of the same kind — each
 * (connector, port); the app by bundle ID (its name is main's display value); the container image exactly.
 */
export function shownCovers(shown: readonly InstallConnectsV1[], granted: readonly InstallConnectsV1[]): boolean {
  return granted.every((line) =>
    line.kind === "ports" ? line.ports.every((port) => shown.some((seen) => seen.kind === "ports" && seen.name === line.name && seen.ports.includes(port)))
      : line.kind === "app" ? shown.some((seen) => seen.kind === "app" && seen.bundleId === line.bundleId)
        : shown.some((seen) => seen.kind === "container" && seen.image === line.image))
}
/** #2000: an install source main can commit — a catalog ID, or a candidate / own plugin, planned or not. */
export type ResolvedInstallSourceV1 = Exclude<InstallSourceRefV1, { kind: "folder" }>
/**
 * #2000 (owner 2026-12-08): every local connector of a package that is granted loopback ports — each line names the app its setup
 * names, else the package when it is the package's only local connector, else the connector itself. Revision 7 adds a line per
 * connector for the app whose endpoints it reaches (named as main read it from the installed bundle, `appNames`, else the bundle
 * ID) and for the container image it runs.
 */
export function packageConnects(pkg: Pick<PluginPackageV2, "entries">, name: string, appNames: ReadonlyMap<string, string>): InstallConnectsV1[] {
  const local = pkg.entries.flatMap((entry) => (entry.kind === "mcp" && entry.transport === "stdio" ? [entry] : []))
  // #2000 C5: an app's own local server (an http / sse connector at this Mac's loopback address) is reached on its URL's port.
  const servers = pkg.entries.flatMap((entry) => { const port = loopbackPort(entry); return port && entry.kind === "mcp" ? [{ entry, port }] : [] })
  return [
    ...local.flatMap((entry): InstallConnectsV1[] => [
      ...(entry.loopbackPorts?.length ? [{ kind: "ports" as const, name: entry.setup?.app?.name ?? (local.length === 1 ? name : entry.sourceName), ports: [...entry.loopbackPorts] }] : []),
      ...(entry.appEndpoints ? [{ kind: "app" as const, bundleId: entry.appEndpoints.bundleId, name: appNames.get(entry.appEndpoints.bundleId) ?? entry.appEndpoints.bundleId }] : []),
      ...(entry.container ? [{ kind: "container" as const, image: entry.container.image }] : []),
    ]),
    ...servers.map(({ entry, port }): InstallConnectsV1 => ({ kind: "ports" as const, name: local.length + servers.length === 1 ? name : entry.sourceName, ports: [port] })),
  ]
}
/**
 * #2000: a declaration goes on the package's one local connector entry, so the installed launch — and only that launch — is granted
 * its ports. Undefined when the package has no single local connector.
 */
export function declareConnector<T extends { package: PluginPackageV2 }>(converted: T, connector: ConnectorDeclarationV1): T | undefined {
  const local = converted.package.entries.filter((entry) => entry.kind === "mcp" && entry.transport === "stdio")
  if (local.length !== 1) return
  const entries = converted.package.entries.map((entry) => entry !== local[0] ? entry : {
    ...entry,
    ...(connector.loopbackPorts ? { loopbackPorts: [...connector.loopbackPorts] } : {}),
    ...(connector.setup ? { setup: connector.setup } : {}),
    ...(connector.appEndpoints ? { appEndpoints: { bundleId: connector.appEndpoints.bundleId } } : {}),
  })
  return { ...converted, package: { ...converted.package, entries } }
}
type PlannedPackage = { package: PluginPackageV2; capture: Capture; runtimeIdentity?: string; publisher?: CandidateV1["publisher"] }
/** DESIGN-connector-local-reach §4.2: the pinned, declared package a card's plan commits, as the install transaction takes it. */
export type PlannedInstallV1 = ConvertedPlugin & PlannedPackage & { commandSource?: Omit<CommandSourceBinding, "identity"> }
/** #2000: what an install plan reads besides the converted package: the catalog's run identities and the installed declaration. */
export type InstallPlanReads<T extends PlannedPackage> = {
  catalogComparisons(name: string, requestId?: string): Promise<readonly { catalogId: string; runtimeIdentity: string }[]>
  /** The declaration the installed package this install replaces (same package, same scope) gives its one local connector. */
  installed?(converted: T, scope: PackageScope): ConnectorDeclarationV1 | undefined
  /** DESIGN-connector-local-reach §4.2: an image reference's manifest digest, through the policy proxy; rejects with a PinError. */
  pinImage?(reference: string): Promise<Sha256>
}
/**
 * #2000: the one install plan of a candidate or the user's own plugin. A package whose run identity is a catalog listing's installs as
 * that listing (which keeps its own declarations); otherwise its one local connector carries, per field, the installed package's
 * declaration overridden by what the call states. A call that declares something for a package with no single local connector is
 * refused. The card shows this plan, the approval binds it, and the commit installs it.
 */
export async function planConvertedInstall<T extends PlannedPackage>(reads: InstallPlanReads<T>, converted: T, connector: ConnectorDeclarationV1 | undefined, scope: PackageScope, requestId?: string):
  Promise<{ kind: "catalog"; catalogId: string } | { kind: "package"; converted: T; connector?: ConnectorDeclarationV1; packageDigest: string } | { kind: "refused"; detail: string }> {
  const listing = converted.runtimeIdentity ? (await reads.catalogComparisons(converted.package.name, requestId)).find((item) => item.runtimeIdentity === converted.runtimeIdentity)?.catalogId : undefined
  if (listing) return { kind: "catalog", catalogId: listing }
  converted = await pinnedImages(reads, converted)
  const inherited = reads.installed?.(converted, scope)
  const declaration = inherited || connector ? { ...inherited, ...connector } : undefined
  const declared = declaration ? declareConnector(converted, declaration) : converted
  if (declared) return { kind: "package", converted: declared, ...(declaration ? { connector: declaration } : {}), packageDigest: catalogPackageDigest(declared.package) }
  // Only an inherited declaration and no single local connector to keep it on: the package installs as it is.
  return connector ? { kind: "refused", detail: ONE_LOCAL_CONNECTOR_NEEDED } : { kind: "package", converted, packageDigest: catalogPackageDigest(converted.package) }
}
/** DESIGN-connector-local-reach §4.2: each container image not pinned yet takes its digest now; the plan is built on the pinned package. */
async function pinnedImages<T extends PlannedPackage>(reads: InstallPlanReads<T>, converted: T): Promise<T> {
  const unpinned = [...new Set(converted.package.entries.flatMap((entry) => (entry.kind === "mcp" && entry.transport === "stdio" && entry.container && !parseImageReference(entry.container.image)?.digest ? [entry.container.image] : [])))]
  if (!unpinned.length) return converted
  const pin = reads.pinImage ?? (() => Promise.reject(new Error("container image not pinned")))
  const pins = new Map(await Promise.all(unpinned.map(async (image) => [image, await pin(image)] as const)))
  return { ...converted, package: pinContainerImages(converted.package, pins) }
}
export type InstallSubjectPublisherV1 = "codepuppy" | "official" | "community"
const INSTALL_SUBJECT_PUBLISHERS: readonly InstallSubjectPublisherV1[] = ["codepuppy", "official", "community"]
export type InstallSubjectContentsV1 = { connectors?: number; skills?: number; agents?: number; commands?: number; tools?: number }
export type InstallSubjectNeedV1 = "sign-in" | "key"
/** 安装计划里那份包(目录包,或任一来源转换来的包)会装上的连接器 / 技能 / 助手 / 命令与它列出的工具数,装完要登录还是要填密钥,以及出品方;读不到包 ⇒ 不写。 */
function packageInstallFacts(pkg: CatalogContents | undefined): Pick<InstallSubjectV1, "contents" | "needs" | "publisher"> {
  if (!pkg) return {}
  const count = (kind: string) => pkg.entries.filter((entry) => entry.kind === kind).length
  const counted: [keyof InstallSubjectContentsV1, number][] = [["connectors", count("mcp")], ["skills", count("skill")], ["agents", count("agent")], ["commands", count("command")], ["tools", pkg.presentation?.tools?.length ?? 0]]
  const contents: InstallSubjectContentsV1 = Object.fromEntries(counted.filter(([, value]) => value > 0))
  const needs = packageNeeds(pkg)
  const publisher = INSTALL_SUBJECT_PUBLISHERS.find((known) => known === pkg.ownership?.authored)
  return { ...(Object.keys(contents).length > 0 ? { contents } : {}), ...(needs.length > 0 ? { needs } : {}), ...(publisher ? { publisher } : {}) }
}
type CatalogComparison = { catalogId: string; packageId: string; version: string; runtimeIdentity: string }

/** One instance per main-process run; only this owner mints candidate IDs and retains fetched bytes. */
/** Main's guarded access to a located command-source directory (plugin-command-fence.ts): credential-store targets read as absent. */
export type LocatedFiles = { listable(path: string): boolean; readFile(path: string): Uint8Array | undefined }

/**
 * `locateCommand` runs a marketplace `source: command` entry's declared command once (main's fenced locator,
 * plugin-command-source.ts); its rejection message is the user-facing source error.
 */
export function createPluginSources(deps: { locateCommand?: (source: CommandPluginSource) => Promise<string>; locatedFiles?: () => LocatedFiles; catalog: () => Promise<readonly CandidateV1[]>; catalogPackage?: (id: string, version?: string) => Promise<CatalogContents | undefined>; installed?: () => readonly { packageId: string; name: string; enabled: boolean; runtimeIdentity?: string }[]; installedDeclaration?: InstallPlanReads<PlannedPackage>["installed"]; fetch?: (url: string, init?: RequestInit) => Promise<Response>
  /** DESIGN-connector-local-reach: main's image pinning, installed apps' display names and Docker state (container-connectors.ts, app-bundles.ts). */
  pinImage?: (reference: string) => Promise<Sha256>; appName?: (bundleId: string) => Promise<string | undefined>; dockerState?: () => Promise<DockerStateV1> }) {
  const searches = new Map<string, readonly SourceStatusV1[]>()
  const candidates = new Map<string, SourceCandidate>()
  const captures = new Map<string, Promise<Capture>>()
  // A located command source's local receipt travels with its one capture (BR-27: one run per chosen entry).
  const commandBindings = new WeakMap<Capture, Omit<CommandSourceBinding, "identity">>()
  const conversions = new Map<string, Promise<ConvertedCandidate | SourceFailure>>()
  const catalogRows = new Map<string, CandidateV1>()
  const catalogIdentities = new Map<string, Promise<CatalogComparison | undefined>>()
  const catalogComparisonRequests = new Map<string, Promise<CatalogComparison[]>>()
  const archives = new Map<string, Promise<Archive>>()
  const indexes = new Map<string, Promise<ReturnType<typeof readMarketplace>>>()
  const registryQueries = new Map<string, Promise<ReturnType<typeof registryRecord>[]>>()
  const npmQueries = new Map<string, Promise<{ name: string; version: string; description: string }[]>>()
  // DESIGN-connector-local-reach §4.2: per install ref (installRefKey), the digest each container image was pinned to and the
  // planned packages, so the commit installs exactly the package the card showed. Held with the candidate's captured bytes and
  // dropped at the same I-15 point (`release`).
  const plans = new Map<string, { pins: Map<string, Promise<Sha256>>; packages: Map<string, PlannedInstallV1> }>()
  const planOf = (owner: string) => {
    const known = plans.get(owner)
    if (known) return known
    const made = { pins: new Map<string, Promise<Sha256>>(), packages: new Map<string, PlannedInstallV1>() }
    plans.set(owner, made)
    return made
  }
  const pinFor = (owner: string) => (image: string): Promise<Sha256> => {
    if (!deps.pinImage) return Promise.reject(new Error("container image not pinned"))
    const pins = planOf(owner).pins
    const known = pins.get(image)
    if (known) return known
    const pending = deps.pinImage(image)
    pins.set(image, pending)
    pending.catch(() => { if (pins.get(image) === pending) pins.delete(image) })
    return pending
  }
  const appNamesOf = async (pkg: Pick<PluginPackageV2, "entries">): Promise<ReadonlyMap<string, string>> => {
    const ids = [...new Set(pkg.entries.flatMap((entry) => (entry.kind === "mcp" && entry.transport === "stdio" && entry.appEndpoints ? [entry.appEndpoints.bundleId] : [])))]
    const named = await Promise.all(ids.map(async (id) => [id, await deps.appName?.(id).catch(() => undefined)] as const))
    return new Map(named.flatMap(([id, name]) => (name ? [[id, name] as const] : [])))
  }
  const connectsOf = async (pkg: Pick<PluginPackageV2, "entries">, name: string) => packageConnects(pkg, name, await appNamesOf(pkg))
  // Keep deadline/resource failure provenance private; the source failure wire shape remains unchanged.
  const boundedFailures = new WeakMap<SourceFailure, "network" | "format">()
  // Each relay/origin is attempted once; rate limits are observable failures, never an internal loop.
  const request = async (url: string, signal?: AbortSignal) => {
    if (signal?.aborted) throw new SourceError("network", "Source deadline exceeded")
    const controller = new AbortController()
    try {
      return await sourceDeadline((async () => {
        const live = signal ? AbortSignal.any([signal, controller.signal]) : controller.signal
        const response = await (deps.fetch ?? mainOutboundFetch)(url, { signal: live, redirect: "error" }).catch(() => { throw new SourceError("network", "Source request failed") })
        if (!response.ok) { void response.body?.cancel().catch(() => undefined); throw new SourceError("http", "Source returned HTTP " + response.status) }
        if (Number(response.headers.get("content-length")) > SOURCE_DOWNLOAD_MAX_BYTES) {
          void response.body?.cancel().catch(() => undefined)
          throw new SourceSizeLimit()
        }
        if (!response.body) return new Uint8Array()
        const reader = response.body.getReader()
        const chunks: Uint8Array[] = []
        let length = 0
        try {
          for (;;) {
            const chunk = await reader.read()
            if (chunk.done) break
            length += chunk.value.byteLength
            if (length > SOURCE_DOWNLOAD_MAX_BYTES) throw new SourceSizeLimit()
            chunks.push(chunk.value)
          }
        } catch (error) {
          void reader.cancel().catch(() => undefined)
          throw error instanceof SourceSizeLimit ? error : new SourceError("network", "Source download failed")
        } finally {
          reader.releaseLock()
        }
        const bytes = new Uint8Array(length)
        let offset = 0
        for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength }
        return bytes
      })(), PLUGIN_SOURCE_REQUEST_TIMEOUT_MS)
    } finally {
      controller.abort()
    }
  }
  const get = async (url: string, signal?: AbortSignal) => {
    const parsed = new URL(url)
    const path = parsed.origin === NPM_REGISTRY ? "/npmjs" + parsed.pathname + parsed.search
      : parsed.origin === "https://registry.modelcontextprotocol.io" && /^\/v0\.1\//.test(parsed.pathname) ? "/mcp-registry" + parsed.pathname + parsed.search
      : parsed.origin === "https://codeload.github.com" && /^\/(anthropics\/claude-plugins-official|openai\/plugins)\/tar.gz\//.test(parsed.pathname) ? "/codeload" + parsed.pathname
      : undefined
    if (!path) return request(url, signal)
    const relay = new AbortController()
    const timer = setTimeout(() => relay.abort(), MARKETPLACE_RELAY_TIMEOUT_MS)
    try {
      return await request(`https://${CODEPUPPY_GITHUB_RELAY_HOST}${path}`, signal ? AbortSignal.any([signal, relay.signal]) : relay.signal)
    } catch {
      signal?.throwIfAborted()
    } finally { clearTimeout(timer) }
    return request(url, signal)
  }
  /** 一个市场条目发一个候选(同一条目复用同一个 id);搜索与 #1994 确定性市场坐标共用。 */
  const marketplaceCandidate = (market: typeof MARKETPLACES[number], entry: MarketplaceEntry): CandidateV1 | undefined => {
    if (entry.source.kind === "unsupported" || (entry.source.kind === "git" && !githubRepository(entry.source.url))) return
    const identity = market.source + JSON.stringify(entry)
    const known = candidates.get(identity)
    if (known && known.kind !== "captured") return known.candidate
    const repository = entry.source.kind === "git" ? githubRepository(entry.source.url)! : market.repository
    const coordinate = `marketplace:${market.ecosystem}:${market.repository.slice("https://github.com/".length)}#${entry.name}`
    const id = parseMarketplaceCoordinate(coordinate) ? coordinate : "cand_" + randomUUID()
    // The marketplace changed this entry since it was issued: the coordinate now names the new declaration only.
    for (const [key, issued] of candidates) if (issued.candidate.id === id) { candidates.delete(key); captures.delete(id); conversions.delete(id) }
    const candidate: CandidateV1 = {
      id, source: market.source, name: entry.name, displayName: entry.name, description: entry.description, kind: "plugin",
      upstream: { repository, ...(entry.source.kind === "path" ? { path: entry.source.path } : entry.source.kind === "git" ? { ...(entry.source.path === undefined ? {} : { path: entry.source.path }), ...(entry.source.commit ? { commit: entry.source.commit } : {}) } : entry.source.kind === "npm" ? { npm: entry.source.package, ...(entry.source.version ? { version: entry.source.version } : {}) } : {}) },
    }
    candidates.set(identity, { kind: "marketplace", entry, candidate, market })
    return candidate
  }
  /** One Registry server version, one candidate; search, the update check and a restart's coordinate share it. */
  const registryCandidate = (record: ReturnType<typeof registryRecord>): CandidateV1 => {
    const identity = "mcp-registry:" + record.server.name + "@" + record.server.version
    const known = candidates.get(identity)
    if (known && known.kind !== "captured") return known.candidate
    const source: Source = { kind: "mcp-registry", locator: MCP_REGISTRY + "/" + encodeURIComponent(record.server.name) + "/versions/" + encodeURIComponent(record.server.version), serverName: record.server.name, version: record.server.version }
    // A definition the converter cannot read says nothing about where it runs; the search goes on.
    const runtime = (() => { try { return candidateRuntime(convertMcpServerDefinition(record.server, source, pluginSourceIdentity(source, record.publisher)).package) } catch { return {} } })()
    const candidate: CandidateV1 = { id: identity, source: "mcp-registry", name: record.server.name, displayName: typeof record.server.title === "string" ? record.server.title : record.server.name,
      description: typeof record.server.description === "string" ? record.server.description : "", kind: "mcp", publisher: record.publisher, ...runtime,
      upstream: { serverName: record.server.name, version: record.server.version } }
    candidates.set(identity, { kind: "mcp-registry", candidate, serverName: record.server.name, version: record.server.version })
    return candidate
  }
  const npmCandidate = (pkg: { name: string; version: string; description: string }): CandidateV1 => {
    const identity = "npm:" + pkg.name + "@" + pkg.version
    const known = candidates.get(identity)
    if (known && known.kind !== "captured") return known.candidate
    const candidate: CandidateV1 = { id: identity, source: "opencode-npm", name: pkg.name, displayName: pkg.name, description: pkg.description, kind: "plugin", upstream: { npm: pkg.name, version: pkg.version } }
    candidates.set(identity, { kind: "npm", candidate, name: pkg.name, version: pkg.version })
    return candidate
  }
  /**
   * #1994 / #2000: an ID that names its source resolves without this run's search — the official marketplaces' entry by name,
   * the Registry's or npm's exact version. Anything else, and another marketplace, stays unknown.
   */
  const resolveCoordinate = async (id: string): Promise<CandidateV1 | undefined> => {
    const registry = REGISTRY_COORDINATE.exec(id)
    if (registry) {
      const record = registryRecord(registryDocument(await get(MCP_REGISTRY + "/" + encodeURIComponent(registry[1]!) + "/versions/" + encodeURIComponent(registry[2]!))))
      return record.server.name === registry[1] && record.server.version === registry[2] ? registryCandidate(record) : undefined
    }
    const npm = NPM_COORDINATE.exec(id)
    if (npm) {
      const metadata = registryDocument(await get(NPM_REGISTRY + "/" + encodeURIComponent(npm[1]!) + "/" + encodeURIComponent(npm[2]!)))
      return metadata.name === npm[1] && metadata.version === npm[2] ? npmCandidate({ name: npm[1]!, version: npm[2]!, description: typeof metadata.description === "string" ? metadata.description : "" }) : undefined
    }
    const coordinate = parseMarketplaceCoordinate(id)
    if (!coordinate) return
    const market = MARKETPLACES.find(item => item.ecosystem === coordinate.ecosystem && item.repository === "https://github.com/" + coordinate.repository)
    if (!market) return
    const entry = (await loadIndex(market)).entries.find(item => item.name === coordinate.plugin)
    return entry ? marketplaceCandidate(market, entry) : undefined
  }
  const isCoordinate = (id: string) => REGISTRY_COORDINATE.test(id) || NPM_COORDINATE.test(id) || !!parseMarketplaceCoordinate(id)
  const loadIndex = (market: typeof MARKETPLACES[number], signal?: AbortSignal) => {
    const known = indexes.get(market.source)
    if (known) return known
    const original = market.repository.replace("https://github.com/", "https://raw.githubusercontent.com/") + "/main/" + market.manifest
    const read = async (url: string, budget?: AbortSignal) => {
      const bytes = await request(url, budget)
      try { return readMarketplace(bytes, market.ecosystem) } catch { throw new SourceError("format", "Marketplace is not readable") }
    }
    // §4.7:先取香港转发入口(§4.5 白名单 `/raw/<原路径>`),最多 10 s;它的任何失败都改取原地址,用该来源剩下的搜索时限。
    const pending = (async () => {
      const relay = new AbortController()
      const timer = setTimeout(() => relay.abort(), MARKETPLACE_RELAY_TIMEOUT_MS)
      try {
        return await read(`https://${CODEPUPPY_GITHUB_RELAY_HOST}/raw${new URL(original).pathname}`, signal ? AbortSignal.any([signal, relay.signal]) : relay.signal)
      } catch {
        // 原地址那一次的结果(成功或失败原因)才是该来源的结论。
      } finally {
        clearTimeout(timer)
      }
      return read(original, signal)
    })().catch((error: unknown) => { indexes.delete(market.source); throw error })
    indexes.set(market.source, pending)
    return pending
  }
  const loadArchive = (repository: string, revision: string) => {
    const key = repository + "@" + revision
    // Branches and HEAD can move between read-only checks; only resolved commits have reusable bytes.
    const pinned = /^[a-f0-9]{40}$/i.test(revision)
    const known = pinned ? archives.get(key) : undefined
    if (known) return known
    const pending = get("https://codeload.github.com/" + repository.slice("https://github.com/".length) + "/tar.gz/" + revision.split("/").map(encodeURIComponent).join("/"))
      .then(async (bytes) => {
        const archive = await readArchive(bytes)
        if (!/^[a-f0-9]{40}$/.test(archive.commit ?? "")) throw new Error("Codeload has no fixed commit")
        return archive
      })
      .catch((error: unknown) => { archives.delete(key); throw error })
    if (pinned) archives.set(key, pending)
    return pending
  }
  const loadRegistry = (query: string, signal?: AbortSignal) => {
    const known = registryQueries.get(query)
    if (known) return known
    const pending = (async () => {
      const records: ReturnType<typeof registryRecord>[] = []
      const cursors = new Set<string>()
      let cursor = ""
      do {
        const page = registryDocument(await get(MCP_REGISTRY + "?search=" + encodeURIComponent(query) + "&version=latest" + (cursor ? "&cursor=" + encodeURIComponent(cursor) : ""), signal))
        if (!Array.isArray(page.servers)) throw new SourceError("format", "Registry search has no server records")
        records.push(...page.servers.map(registryRecord))
        const next = isRecord(page.metadata) ? page.metadata.nextCursor : undefined
        if (next !== undefined && typeof next !== "string") throw new SourceError("format", "Registry cursor is invalid")
        cursor = typeof next === "string" ? next : ""
        if (cursor && cursors.has(cursor)) throw new SourceError("format", "Registry cursor repeats")
        if (cursor) cursors.add(cursor)
      } while (cursor)
      return [...new Map(records.map((record) => [record.server.name + "@" + record.server.version, record])).values()]
    })().catch((error: unknown) => { registryQueries.delete(query); throw error })
    registryQueries.set(query, pending)
    return pending
  }
  const loadNpm = (query: string, signal?: AbortSignal) => {
    const known = npmQueries.get(query)
    if (known) return known
    const pending = (async () => {
      const records: { name: string; version: string; description: string }[] = []
      let offset = 0
      do {
        const page = registryDocument(await get(NPM_REGISTRY + "/-/v1/search?text=" + encodeURIComponent(query + " keywords:opencode-plugin") + "&size=250&from=" + offset, signal))
        if (!Array.isArray(page.objects) || typeof page.total !== "number" || !Number.isSafeInteger(page.total) || page.total < 0) throw new SourceError("format", "npm search is not readable")
        for (const item of page.objects) {
          const pkg = isRecord(item) && isRecord(item.package) ? item.package : undefined
          if (!pkg || typeof pkg.name !== "string" || typeof pkg.version !== "string") throw new SourceError("format", "npm package identity is invalid")
          records.push({ name: pkg.name, version: pkg.version, description: typeof pkg.description === "string" ? pkg.description : "" })
        }
        offset += page.objects.length
        if (offset >= page.total) break
        if (!page.objects.length) throw new SourceError("format", "npm search pagination is incomplete")
      } while (true)
      return [...new Map(records.map((record) => [record.name + "@" + record.version, record])).values()]
    })().catch((error: unknown) => { npmQueries.delete(query); throw error })
    npmQueries.set(query, pending)
    return pending
  }
  const captureFolder = async (directory: string, read = async (path: string): Promise<Uint8Array> => new Uint8Array(await readFile(path))): Promise<Extract<Capture, { materialization: "copy" }>> => {
    const members: Archive["members"] = new Map()
    const visit = async (relative: string): Promise<void> => {
      for (const name of (await readdir(join(directory, relative))).sort()) {
        const path = relative ? relative + "/" + name : name
        const stat = await lstat(join(directory, path))
        if (stat.isSymbolicLink()) { members.set(path, { node: { kind: "symlink", path, target: await readlink(join(directory, path)) } }); continue }
        if (stat.isDirectory()) { members.set(path, { node: { kind: "directory", path, mode: stat.mode & 0o7777 } }); await visit(path); continue }
        if (!stat.isFile()) continue
        const bytes = await read(join(directory, path))
        members.set(path, { node: { kind: "file", path, mode: stat.mode & 0o7777, bytes: bytes.length, digest: ("sha256:" + createHash("sha256").update(bytes).digest("hex")) as `sha256:${string}` }, bytes })
      }
    }
    await visit("")
    return treeCapture({ kind: "folder", locator: directory }, members)
  }
  /** One npm distribution, integrity-checked when the registry states it; `version` is an exact version or a dist-tag. */
  const fetchNpm = async (registry: string, name: string, version: string) => {
    const metadata = registryDocument(await get(registry + "/" + encodeURIComponent(name) + "/" + encodeURIComponent(version)))
    if (metadata.name !== name || typeof metadata.version !== "string") throw new SourceChanged()
    if (!isRecord(metadata.dist) || typeof metadata.dist.tarball !== "string" || typeof metadata.dist.integrity !== "string") throw new SourceError("format", "npm distribution metadata is missing")
    if (!URL.canParse(metadata.dist.tarball) || new URL(metadata.dist.tarball).origin !== NPM_REGISTRY || new URL(metadata.dist.tarball).username || new URL(metadata.dist.tarball).password) throw new SourceError("format", "npm tarball destination is not allowlisted")
    const bytes = await get(metadata.dist.tarball)
    const integrity = metadata.dist.integrity.split(/\s+/).find((value) => /^(sha512|sha384|sha256|sha1)-/.test(value))
    if (!integrity) throw new SourceError("format", "npm integrity is not readable")
    const separator = integrity.indexOf("-")
    if (createHash(integrity.slice(0, separator)).update(bytes).digest("base64") !== integrity.slice(separator + 1)) throw new SourceError("format", "npm integrity does not match")
    return { version: metadata.version, integrity: metadata.dist.integrity, members: (await readArchive(bytes)).members }
  }
  /** A Claude marketplace `source: npm` entry: the unpacked package root is the plugin root; nothing in it is installed or run. */
  const captureMarketplaceNpm = async (source: Extract<MarketplaceEntry["source"], { kind: "npm" }>, provenance: Pick<Source, "ecosystem" | "entryName">, entry: MarketplaceEntry): Promise<Extract<Capture, { materialization: "copy" }>> => {
    const registry = source.registry ?? NPM_REGISTRY
    const at = source.package.lastIndexOf("@")
    const name = at > 0 ? source.package.slice(0, at) : source.package
    const fetched = await fetchNpm(registry, name, at > 0 ? source.package.slice(at + 1) : source.version ?? "latest")
    return { ...treeCapture({ kind: "marketplace", locator: registry + "/" + name, repository: registry + "/" + name, commit: fetched.version, pluginPath: "", version: fetched.version, integrity: fetched.integrity, ...provenance }, fetched.members), ...(entry.inline ? { marketplaceEntry: entry.inline } : {}) }
  }
  /** DESIGN §4.16: run the entry's locator once; copy snapshots the printed directory, link binds it in place. */
  const captureCommand = async (source: CommandPluginSource, provenance: Omit<Source, "locator">): Promise<Capture> => {
    const directory = await (deps.locateCommand ?? (() => Promise.reject(Error(sourceCommandFailure(source.command, "could not run: source commands are unavailable here")))))(source)
      .catch((error: unknown) => { throw new SourceCommandFailed(error instanceof Error ? error.message : String(error)) })
    const origin: Source = { ...provenance, locator: directory }
    // The fenced locator wrote this directory; main reads it unfenced, so every read goes through the credential-store guard.
    // Injected by the caller (plugin-command-fence.ts): importing the fence here would pull the process-fence graph into every
    // type-only consumer of this module (preload/types, ext). Without it nothing located is readable, as with no fence.
    const files = (deps.locatedFiles ?? (() => ({ listable: () => false, readFile: () => undefined })))()
    const guardedRead = async (path: string) => files.readFile(path) ?? Promise.reject(Error("Located file is unreadable or resolves to a credential store"))
    const capture = source.mode === "link" ? await captureLinkedDirectory(directory, origin, files) : { ...(await captureFolder(directory, guardedRead)), source: origin }
    commandBindings.set(capture, { command: source.command, resolvedRoot: directory, mode: source.mode })
    return capture
  }
  const captureCandidate = async (candidateId: string): Promise<{ ok: true; capture: Capture } | SourceFailure> => {
    const selected = [...candidates.values()].find((entry) => entry.candidate.id === candidateId)
    if (!selected) return { ok: false, code: "unknown-id", detail: "Candidate is unknown in this application run" }
    try {
      const known = captures.get(candidateId)
      const pending = known ?? (async () => {
        if (selected.kind === "captured") return selected.capture()
        if (selected.kind === "npm") {
          const fetched = await fetchNpm(NPM_REGISTRY, selected.name, selected.version)
          if (fetched.version !== selected.version) throw new SourceChanged()
          return treeCapture({ kind: "npm", locator: selected.name, ecosystem: "opencode", entryName: selected.name, version: selected.version, integrity: fetched.integrity }, fetched.members)
        }
        if (selected.kind === "mcp-registry") {
          const locator = MCP_REGISTRY + "/" + encodeURIComponent(selected.serverName) + "/versions/" + encodeURIComponent(selected.version)
          const record = registryRecord(registryDocument(await get(locator)))
          if (record.server.name !== selected.serverName || record.server.version !== selected.version) throw new SourceChanged()
          const bytes = new TextEncoder().encode(JSON.stringify(record.server))
          const capture: Capture = {
            source: { kind: "mcp-registry", locator, serverName: selected.serverName, version: selected.version },
            materialization: "copy",
            nodes: [{ kind: "file", path: "server.json", mode: 0o644, bytes: bytes.length, digest: ("sha256:" + createHash("sha256").update(bytes).digest("hex")) as `sha256:${string}` }],
            readFile: async (path) => { if (path !== "server.json") throw new Error("Captured file is missing"); return bytes },
          }
          return capture
        }
        const source = selected.entry.source
        if (source.kind === "unsupported") throw new SourceError("format", "Source cannot be captured")
        if (source.kind === "npm") return captureMarketplaceNpm(source, { ecosystem: selected.market.ecosystem, entryName: selected.entry.name }, selected.entry)
        const repository = source.kind === "git" ? githubRepository(source.url)! : selected.market.repository
        // An unpinned Git source follows the repository's default branch, which need not be main.
        const archive = await loadArchive(repository, source.kind === "git" ? source.commit ?? source.ref ?? "HEAD" : "refs/heads/main")
        if (source.kind === "git" && source.commit && archive.commit !== source.commit) throw new SourceChanged()
        // The entry the user chose must still be the marketplace's declaration, including the command a command source runs.
        if (source.kind === "path" || source.kind === "command") {
          const manifest = archive.members.get(selected.market.manifest)?.bytes
          if (!manifest) throw new SourceChanged()
          const entry = readMarketplace(manifest, selected.market.ecosystem).entries.find((entry) => entry.name === selected.entry.name)
          if (JSON.stringify(entry) !== JSON.stringify(selected.entry)) throw new SourceChanged()
        }
        if (source.kind === "command") {
          selected.candidate.upstream.commit = archive.commit
          const captured = await captureCommand(source, { kind: "marketplace", repository, commit: archive.commit, ecosystem: selected.market.ecosystem, entryName: selected.entry.name })
          return selected.entry.inline ? Object.assign(captured, { marketplaceEntry: selected.entry.inline }) : captured
        }
        const path = source.kind === "path" ? source.path : source.path ?? ""
        const prefix = path ? path + "/" : ""
        const members = [...archive.members].filter(([name]) => name.startsWith(prefix) && name !== path)
        if (!members.length) throw new SourceChanged()
        const relative = new Map(members.map(([name, member]) => [name.slice(prefix.length), member]))
        const capture = treeCapture({ kind: "marketplace", locator: repository, repository, commit: archive.commit, pluginPath: path, ecosystem: selected.market.ecosystem, entryName: selected.entry.name }, relative)
        selected.candidate.upstream.commit = archive.commit
        return selected.entry.inline ? { ...capture, marketplaceEntry: selected.entry.inline } : capture
      })()
      captures.set(candidateId, pending)
      return { ok: true, capture: await pending }
    } catch (error) {
      captures.delete(candidateId)
      if (error instanceof SourceChanged && selected.kind === "marketplace") {
        indexes.delete(selected.market.source)
        archives.delete(selected.market.repository + "@refs/heads/main")
        const source = selected.entry.source
        if (source.kind === "git") archives.delete(githubRepository(source.url)! + "@" + (source.commit ?? source.ref ?? "HEAD"))
      }
      const failure: SourceFailure = { ok: false, code: error instanceof SourceChanged ? "source-changed" : "source-unreachable", detail: error instanceof SourceChanged ? "Selected source changed; search again" : error instanceof SourceCommandFailed ? error.message : "Selected source could not be captured" }
      if (error instanceof SourceDeadline || error instanceof SourceSizeLimit) boundedFailures.set(failure, error instanceof SourceDeadline ? "network" : "format")
      return failure
    }
  }
  const convertCandidate = async (candidateId: string): Promise<ConvertedCandidate | SourceFailure> => {
    const known = conversions.get(candidateId)
    if (known) return known
    const pending = (async (): Promise<ConvertedCandidate | SourceFailure> => {
      const captured = await captureCandidate(candidateId)
      if (!captured.ok) return captured
      const selected = [...candidates.values()].find((entry) => entry.candidate.id === candidateId)
      const publisher = selected && selected.kind !== "captured" ? selected.candidate.publisher : undefined
      const identity = pluginSourceIdentity(captured.capture.source, publisher)
      const converted = captured.capture.source.kind === "mcp-registry"
        ? convertMcpServerDefinition(JSON.parse(new TextDecoder().decode(await captured.capture.readFile("server.json"))), captured.capture.source, identity)
        : await convertPluginTree(captured.capture, identity)
      if (selected?.kind === "captured") selected.candidate.displayName = converted.package.name
      const commandSource = commandBindings.get(captured.capture)
      return { ok: true, capture: captured.capture, ...converted, runtimeIdentity: pluginRuntimeIdentity(converted.package), ...(publisher ? { publisher } : {}), ...(commandSource ? { commandSource } : {}) }
    })().catch((): SourceFailure => ({ ok: false, code: "source-unreachable", detail: "Selected source could not be converted" }))
    conversions.set(candidateId, pending)
    const result = await pending
    if (!result.ok) conversions.delete(candidateId)
    return result
  }
  /**
   * #2000: the install plan of one call and the card's subject read from it. A catalog ID is its catalog package: every local
   * connector it grants ports (`packageConnects`), and its content digest. A candidate or the user's own plugin is converted and
   * planned (`planConvertedInstall`): the listing it installs as, or its own connectors with the per-field declaration. The
   * referenceDigest covers the subject and the whole plan, so the approval binds what the commit installs. A source that cannot be
   * planned yet (a command source before its locator ran, a source or listing unreadable now) still names itself on the card with the
   * ports the call itself states; its digest says so, and the plan made when it installs may grant nothing beyond those lines.
   */
  const installPlan = async (ref: InstallRefV1, call: InstallCallV1 = {}): Promise<{ ok: true; subject: InstallSubjectV1; referenceDigest: string; source: ResolvedInstallSourceV1; refused?: string } | { ok: false; code: "unknown_entry" | "unavailable" }> => {
    const scope = call.scope ?? "global"
    const connector = call.connector ? { connector: call.connector } : {}
    const key = installRefKey(ref)
    const planned = (subject: InstallSubjectV1, source: ResolvedInstallSourceV1, unplanned?: string) => {
      const { draft, ...target } = source as ResolvedInstallSourceV1 & { draft?: CreatedPluginDraftV1 }
      const referenceDigest = "sha256:" + createHash("sha256").update(canonicalJson([key, subject, target, unplanned ?? null])).digest("hex")
      return { ok: true as const, subject, referenceDigest, source }
    }
    const listingOf = async (catalogId: string) => {
      const row = catalogRows.get(catalogId) ?? (await deps.catalog()).find((item) => item.id === catalogId)
      const pkg = row ? await deps.catalogPackage?.(row.id, row.upstream.version).catch(() => undefined) : undefined
      return { row, pkg, packageDigest: pkg ? catalogPackageDigest(pkg) : undefined }
    }
    let facts: InstallSubjectV1
    let raw: Extract<ResolvedInstallSourceV1, { kind: "candidate" | "created" }>
    if (typeof ref !== "string") {
      facts = { name: ref.draft.name, source: "created" }
      raw = { kind: "created", draft: ref.draft, ...connector }
    } else {
      const issued = [...candidates.values()].find(entry => entry.candidate.id === ref)
      let candidate = issued && issued.kind !== "captured" ? issued.candidate : undefined
      if (!candidate) {
        let catalog: readonly CandidateV1[]
        try { catalog = catalogRows.has(ref) ? [catalogRows.get(ref)!] : await deps.catalog() } catch { return { ok: false, code: "unavailable" } }
        const row = catalog.find(item => item.id === ref)
        if (row) {
          const { pkg, packageDigest } = await listingOf(row.id)
          const connects = pkg ? await connectsOf(pkg, row.displayName) : []
          const subject: InstallSubjectV1 = { name: row.displayName, source: "catalog", kind: row.kind, ...packageInstallFacts(pkg), ...(connects.length ? { connects } : {}) }
          return planned(subject, { kind: "catalog", catalogId: row.id, ...(packageDigest ? { packageDigest } : {}) })
        }
        if (!isCoordinate(ref)) return { ok: false, code: "unknown_entry" }
        try { candidate = await resolveCoordinate(ref) } catch { return { ok: false, code: "unavailable" } }
        if (!candidate) return { ok: false, code: "unknown_entry" }
      }
      facts = { name: candidate.displayName, source: candidate.source, kind: candidate.kind }
      raw = { kind: "candidate", candidateId: candidate.id, ...connector }
    }
    // Not planned yet: the card still names what the call itself states, so the plan made at install may grant exactly that.
    const statedApp = call.connector?.appEndpoints?.bundleId
    const stated: InstallConnectsV1[] = [
      ...(call.connector?.loopbackPorts?.length ? [{ kind: "ports" as const, name: call.connector.setup?.app?.name ?? facts.name, ports: [...call.connector.loopbackPorts] }] : []),
      ...(statedApp ? [{ kind: "app" as const, bundleId: statedApp, name: (await deps.appName?.(statedApp).catch(() => undefined)) ?? statedApp }] : []),
    ]
    const unplanned = (why: string) => planned({ ...facts, ...(stated.length ? { connects: stated } : {}) }, raw, why)
    // BR-27: a command source runs its locator only once the user has chosen it, never to draw the card that asks. Once it ran
    // (an approved install captured it), the card that asks again is planned from that one capture.
    if (raw.kind === "candidate" && isCommandCandidate(raw.candidateId) && !captures.has(raw.candidateId)) return unplanned("command")
    try {
      const converted = raw.kind === "candidate" ? await convertCandidate(raw.candidateId) : await (await import("./created-plugin")).convertCreatedPlugin(raw.draft)
      if (!converted.ok) return unplanned(converted.code)
      const plan = await planConvertedInstall<PlannedInstallV1>({ catalogComparisons, installed: deps.installedDeclaration, pinImage: pinFor(key) }, converted, call.connector, scope)
      if (plan.kind === "refused") return { ...planned(facts, raw, "refused"), refused: plan.detail }
      const { connector: _stated, ...target } = raw
      if (plan.kind === "catalog") {
        const { row, pkg, packageDigest } = await listingOf(plan.catalogId)
        // A listing whose package cannot be read now has no ports to show; it is planned again when it installs.
        if (!pkg || !row || !packageDigest) return unplanned("listing")
        const connects = await connectsOf(pkg, row.displayName)
        return planned({ ...facts, listed: true, ...packageInstallFacts(pkg), ...(connects.length ? { connects } : {}) }, { ...target, plan: { kind: "catalog", catalogId: plan.catalogId, packageDigest } })
      }
      // #2000 C8/C9: from any source, the card's contents and needs (key, sign-in) come from the package this plan installs.
      const connects = await connectsOf(plan.converted.package, facts.name)
      planOf(key).packages.set(plan.packageDigest, plan.converted)
      return planned({ ...facts, ...packageInstallFacts(plan.converted.package), ...(connects.length ? { connects } : {}) }, { ...target, ...(plan.connector ? { connector: plan.connector } : {}), plan: { kind: "package", packageDigest: plan.packageDigest } })
    } catch (error) {
      // C-3: an image that cannot be pinned leaves the candidate unavailable (the assistant takes another); its code is logged.
      if (typeof (error as { code?: unknown } | undefined)?.code === "string" && error instanceof Error) console.warn("[plugin-install] container image could not be pinned:", (error as Error & { code: string }).code)
      return { ok: false, code: "unavailable" }
    }
  }
  const catalogComparisons = (name: string, requestId?: string): Promise<CatalogComparison[]> => {
    const requestKey = requestId ? JSON.stringify([requestId, name.toLowerCase()]) : undefined
    const known = requestKey ? catalogComparisonRequests.get(requestKey) : undefined
    if (known) return known
    const pending = (async () => {
      const rows = (await deps.catalog()).filter((row) => row.name.toLowerCase() === name.toLowerCase())
      const comparisons = await Promise.all(rows.map(async (row) => {
        const key = row.id + "@" + row.upstream.version
        const known = row.upstream.version ? catalogIdentities.get(key) : undefined
        if (known) return known
        const pending = (async () => {
          const facts = await deps.catalogPackage?.(row.id, row.upstream.version)
          if (!facts || row.upstream.version && facts.version !== row.upstream.version) return
          const runtimeIdentity = pluginRuntimeIdentity(facts)
          return runtimeIdentity ? { catalogId: row.id, packageId: facts.id, version: facts.version ?? "", runtimeIdentity } : undefined
        })().catch(() => { catalogIdentities.delete(key); return undefined })
        if (row.upstream.version) catalogIdentities.set(key, pending)
        return pending
      }))
      return comparisons.filter((row): row is CatalogComparison => row !== undefined)
    })().catch(error => { if (requestKey) catalogComparisonRequests.delete(requestKey); throw error })
    if (requestKey) catalogComparisonRequests.set(requestKey, pending)
    return pending
  }
  const isCommandCandidate = (candidateId: string) => [...candidates.values()].some(entry => entry.candidate.id === candidateId &&
    (entry.kind === "marketplace" ? entry.entry.source.kind === "command" : entry.kind === "captured" && entry.source?.kind === "command"))
  return {
    isCommandCandidate,
    /** I-15: an install of this candidate finished (either way). Its captured and converted bytes and the fetched archives are
     *  dropped instead of living until the app exits; a later use of any candidate fetches again (robustness, not a limit). */
    release(candidateId: string) {
      captures.delete(candidateId)
      conversions.delete(candidateId)
      plans.delete(candidateId)
      archives.clear()
    },
    /** DESIGN-connector-local-reach §4.2: the pinned, declared package a card's plan named by its digest; gone after `release`. */
    plannedPackage(packageDigest: string): PlannedInstallV1 | undefined {
      for (const plan of plans.values()) {
        const kept = plan.packages.get(packageDigest)
        if (kept) return kept
      }
    },
    /** An install planned without a card (the Customization Center's own) pins its images once, here. */
    pinImage: (reference: string): Promise<Sha256> => (deps.pinImage ? deps.pinImage(reference) : Promise.reject(new Error("container image not pinned"))),
    searchedSources(searchId: string) { return searches.get(searchId) },
    displayNameForId(id: string) { return [...candidates.values()].find(entry => entry.candidate.id === id)?.candidate.displayName ?? catalogRows.get(id)?.displayName },
    async prepareCapture(capture: Extract<Capture, { materialization: "copy" }>): Promise<PreparedPluginSourceV1> {
      const issue = (getCapture: () => Promise<Capture>, source?: MarketplaceEntry["source"]) => {
        const id = "cand_" + randomUUID()
        candidates.set("captured:" + id, { kind: "captured", candidate: { id }, source, capture: getCapture })
        return id
      }
      const manifest = [".claude-plugin/marketplace.json", ".agents/plugins/marketplace.json"].find(path => capture.nodes.some(node => node.kind === "file" && node.path === path))
      const plugin = ["plugin.json", ".claude-plugin/plugin.json", ".codex-plugin/plugin.json"].some(path => capture.nodes.some(node => node.kind === "file" && node.path === path))
      if (manifest) {
        const ecosystem = manifest.startsWith(".agents/") ? "codex" : "claude"
        const marketplace = readMarketplace(await capture.readFile(manifest), ecosystem)
        const entries = marketplace.entries.flatMap(entry => {
          if (entry.source.kind === "unsupported") return []
          const source = entry.source
          const label = capture.source.kind === "folder" ? "local-folder" as const : ecosystem === "claude" ? "claude-marketplace" as const : "codex-marketplace" as const
          const inline = entry.inline ? { marketplaceEntry: entry.inline } : {}
          if (source.kind === "command") {
            const origin: Omit<Source, "locator"> = capture.source.kind === "folder"
              ? { kind: "folder", ecosystem, entryName: entry.name }
              : { kind: "marketplace", ...(capture.source.repository ? { repository: capture.source.repository } : {}), ...(capture.source.commit ? { commit: capture.source.commit } : {}), ecosystem, entryName: entry.name }
            return [{ id: issue(async () => Object.assign(await captureCommand(source, origin), inline), source), pluginKey: entry.name, displayName: entry.name, description: entry.description, source: label }]
          }
          if (source.kind === "npm")
            return [{ id: issue(() => captureMarketplaceNpm(source, { ecosystem, entryName: entry.name }, entry)), pluginKey: entry.name, displayName: entry.name, description: entry.description, source: label }]
          const prefix = source.kind === "path" ? source.path.replace(/\/$/, "") : source.path ?? ""
          const provenance: Source = capture.source.kind === "folder"
            ? { ...capture.source, ecosystem, entryName: entry.name }
            : { kind: "marketplace", locator: source.kind === "git" ? source.url : capture.source.locator, repository: source.kind === "git" ? source.url : capture.source.repository, commit: source.kind === "git" ? source.commit : capture.source.commit, pluginPath: prefix, ecosystem, entryName: entry.name }
          const id = issue(async () => {
            if (source.kind === "git") {
              const captured = await this.captureGit(source.url, source.commit ?? source.ref ?? "HEAD", source.path)
              return { ...captured, ...inline, source: { ...captured.source, kind: "marketplace", ecosystem, entryName: entry.name } }
            }
            const base = prefix && prefix !== "." ? prefix + "/" : ""
            const nodes = capture.nodes.filter(node => node.path.startsWith(base) && node.path !== prefix).map(node => ({ ...node, path: node.path.slice(base.length) }))
            if (!nodes.length) throw Error("Selected marketplace subtree is missing")
            return { source: provenance, ...inline, materialization: "copy" as const, nodes, readFile: (path: string) => capture.readFile(base + path) }
          })
          return [{ id, pluginKey: entry.name, displayName: entry.name, description: entry.description, source: label }]
        })
        if (plugin && !marketplace.entries.some(entry => entry.source.kind === "path" && entry.source.path === ".")) {
          const id = issue(async () => capture)
          const converted = await convertCandidate(id)
          entries.push({ id, pluginKey: converted.ok ? converted.package.name : "plugin", displayName: converted.ok ? converted.package.name : "plugin", description: "", source: capture.source.kind === "folder" ? "local-folder" : ecosystem === "claude" ? "claude-marketplace" : "codex-marketplace" })
        }
        return { kind: "marketplace", entries }
      }
      const candidateId = issue(async () => capture)
      const converted = await convertCandidate(candidateId)
      if (!converted.ok) throw Error(converted.detail)
      return { kind: "package", candidateId, displayName: converted.package.name }
    },
    /**
     * `shown` = 审批卡上那份主题的 referenceDigest(助手发起的安装才有)。#2000 审计 R2 #1:装之前再核一次 —— 对不上(等审批期间
     * 目录包换了版本)⇒ `changed`,什么也不装;对得上的目录包带上卡上那份包的内容摘要,安装事务只认那一份。
     * #2000:核的是整份安装计划(`installPlan`,同一次调用的声明与作用域);对得上 ⇒ 交回的就是那份计划,安装照它提交、不再重算。
     * 没有卡(定制中心自己的安装)⇒ 只认出 ID;候选与自制插件带上这次调用的声明,由安装时做计划。
     * #2000:助手的安装在批准时还没有计划(命令来源、当时读不到)⇒ 带上卡上列出的端口(`shown`);主题没画出来的助手安装
     * (#1994 R-4,有 `call` 而没有 `shown`)卡上一个端口也没有。安装时做的计划不得放行这之外的端口。
     */
    async resolveInstallSource(ref: InstallRefV1, shown?: string, call?: InstallCallV1): Promise<ResolvedInstallSourceV1 | { kind: "changed" } | undefined> {
      if (shown !== undefined) {
        const bound = await installPlan(ref, call)
        if (!bound.ok || bound.referenceDigest !== shown) return { kind: "changed" }
        return installPlanned(bound.source) ? bound.source : { ...bound.source, shown: bound.subject.connects ?? [] }
      }
      const connector = call?.connector ? { connector: call.connector } : {}
      const named = async (): Promise<ResolvedInstallSourceV1 | undefined> => {
        if (typeof ref !== "string") return { kind: "created", draft: ref.draft, ...connector }
        if ([...candidates.values()].some((entry) => entry.candidate.id === ref)) return { kind: "candidate", candidateId: ref, ...connector }
        if (catalogRows.has(ref) || (await deps.catalog()).some((row) => row.id === ref)) return { kind: "catalog", catalogId: ref }
        const resolved = await resolveCoordinate(ref).catch(() => undefined)
        if (resolved) return { kind: "candidate", candidateId: resolved.id, ...connector }
      }
      const source = await named()
      return source && call ? { ...source, shown: [] } : source
    },
    /** #2000: the install plan of one call as the card reads it — what an approved install not planned then is planned by now. */
    planInstall: (ref: InstallRefV1, call?: InstallCallV1) => installPlan(ref, call),
    /**
     * #1994 AC-01:main 核实的安装主题 —— 名字与来源来自已验 catalog、本 sidecar 发过的候选或官方市场坐标,
     * 不依赖搜索缓存。referenceDigest 绑定「这个 ID 解析到的那份主题」,审批卡与安装请求据此对得上。
     * #2000:主题读自这次调用的安装计划(自制插件也经这里),卡上列出计划会放行的每个本机端口,摘要覆盖整份计划。
     */
    async installSubjectFor(ref: InstallRefV1, call?: InstallCallV1): Promise<{ ok: true; subject: InstallSubjectV1; referenceDigest: string } | { ok: false; code: "unknown_entry" | "unavailable" }> {
      const result = await installPlan(ref, call)
      return result.ok ? { ok: true, subject: result.subject, referenceDigest: result.referenceDigest } : result
    },
    captureFolder,
    /**
     * The newest published release of an installed npm / Registry package, issued as an ordinary candidate so an
     * upgrade installs through the same path as the first install. The caller compares versions.
     */
    async latestRelease(source: { kind: "npm"; name: string } | { kind: "mcp-registry"; serverName: string }): Promise<{ candidateId: string; version: string }> {
      if (source.kind === "npm") {
        const metadata = registryDocument(await get(NPM_REGISTRY + "/" + encodeURIComponent(source.name) + "/latest"))
        if (metadata.name !== source.name || typeof metadata.version !== "string" || !metadata.version) throw new SourceError("format", "npm metadata is not readable")
        const version = metadata.version
        return { candidateId: npmCandidate({ name: source.name, version, description: typeof metadata.description === "string" ? metadata.description : "" }).id, version }
      }
      const record = registryRecord(registryDocument(await get(MCP_REGISTRY + "/" + encodeURIComponent(source.serverName) + "/versions/latest")))
      if (record.server.name !== source.serverName) throw new SourceChanged()
      return { candidateId: registryCandidate(record).id, version: record.server.version }
    },
    async captureGit(repository: string, revision: string, path = ""): Promise<Extract<Capture, { materialization: "copy" }>> {
      const canonical = githubRepository(repository)
      if (!canonical) throw new SourceError("format", "Git source is not a supported repository")
      if (path && !relativePath(path)) throw new SourceError("format", "Git source path is invalid")
      const archive = await loadArchive(canonical, revision)
      if (/^[a-f0-9]{40}$/.test(revision) && archive.commit !== revision) throw new SourceChanged()
      const members = new Map([...archive.members].filter(([name]) => !path || name.startsWith(path + "/")).map(([name, member]) => [path ? name.slice(path.length + 1) : name, member]))
      // The requested branch/tag is provenance beside the resolved commit; a bare commit or HEAD names no ref.
      const ref = revision === "HEAD" || /^[a-f0-9]{40}$/.test(revision) ? undefined : revision
      const origin: Source = { kind: "git", locator: ref ? canonical + "#" + encodeURIComponent(ref) : canonical, repository: canonical, commit: archive.commit, pluginPath: path }
      return treeCapture(origin, members)
    },
    async searchSources(query: string, onProgress?: (result: SourceSearchResultV1) => void): Promise<SourceSearchResultV1> {
      const searchId = "search_" + randomUUID()
      const expires = Date.now() + PLUGIN_SOURCE_DEADLINE_MS
      const controllers = new Map(PLUGIN_SOURCE_ORDER.map(source => [source, new AbortController()]))
      const withinSource = <T>(source: PluginSourceIdV1, work: Promise<T>) => sourceDeadline(work, Math.max(0, expires - Date.now())).catch(error => { controllers.get(source)!.abort(); throw error })
      const groups: { status: SourceStatusV1; candidates: CandidateV1[] }[] = []
      const orderedGroups = () => groups.toSorted((left, right) => PLUGIN_SOURCE_ORDER.indexOf(left.status.source) - PLUGIN_SOURCE_ORDER.indexOf(right.status.source))
      const snapshot = (): SourceSearchResultV1 => ({ searchId, query, sources: orderedGroups().map(group => ({ ...group.status })), candidates: orderedGroups().flatMap(group => group.candidates.map(candidate => ({ ...candidate, upstream: { ...candidate.upstream } }))) })
      const sourceFailed = (source: PluginSourceIdV1, reason: "network" | "format" = "network") => {
        const group = groups.find(group => group.status.source === source)!
        group.status = { source, status: "failed", reason, detail: reason === "network" ? "Source could not be read within its network budget" : "Source exceeded its archive resource budget" }
      }
      const convertedForSearch = async (candidate: CandidateV1) => {
        if (Date.now() >= expires) return
        // BR-27: a command source runs only when the user chooses that entry, never to decorate a search.
        if (isCommandCandidate(candidate.id)) return
        if (groups.find(group => group.status.source === candidate.source)?.status.status === "failed") return
        try {
          const result = await withinSource(candidate.source, convertCandidate(candidate.id))
          if (!result.ok && boundedFailures.has(result)) sourceFailed(candidate.source, boundedFailures.get(result)!)
          return result.ok ? result : undefined
        } catch {
          sourceFailed(candidate.source)
        }
      }
      const decorate = async () => {
        const ordered = orderedGroups().flatMap(group => group.candidates)
        const installed = deps.installed?.() ?? []
        for (const [index, candidate] of ordered.entries()) {
          if (candidate.source === "catalog") continue
          const higher = ordered.slice(0, index).filter((entry) => PLUGIN_SOURCE_ORDER.indexOf(entry.source) < PLUGIN_SOURCE_ORDER.indexOf(candidate.source) && entry.name.toLowerCase() === candidate.name.toLowerCase())
          if (!higher.length) continue
          const converted = await convertedForSearch(candidate)
          if (!converted?.runtimeIdentity) continue
          for (const entry of higher) {
            const other = entry.source === "catalog"
              ? await withinSource("catalog", catalogComparisons(entry.name, searchId)).then(rows => rows.find(row => row.catalogId === entry.id)?.runtimeIdentity).catch(() => { sourceFailed("catalog"); return undefined })
              : (await convertedForSearch(entry))?.runtimeIdentity
            if (other !== converted.runtimeIdentity) continue
            candidate.sameAs = entry.sameAs ?? entry.id
            break
          }
        }
        for (const candidate of ordered) {
          const direct = installed.find(item => item.packageId === candidate.id)
          const possible = installed.filter(item => item.runtimeIdentity && item.name.toLowerCase() === candidate.name.toLowerCase())
          const converted = !direct && possible.length ? await convertedForSearch(candidate) : undefined
          const match = direct ?? (converted?.ok ? possible.find(item => item.runtimeIdentity === converted.runtimeIdentity) : undefined)
          if (match) candidate.installed = { packageId: match.packageId, enabled: match.enabled }
        }
      }
      const comparisons: Promise<void>[] = []
      // C-1/C-2: main's Docker state is read once, only when a candidate runs in a container.
      let docker: Promise<DockerStateV1 | undefined> | undefined
      const publish = (group: { status: SourceStatusV1; candidates: CandidateV1[] }) => {
        for (const candidate of group.candidates) { delete candidate.sameAs; delete candidate.installed }
        if (!docker && deps.dockerState && group.candidates.some((candidate) => candidate.container)) docker = deps.dockerState().catch(() => undefined)
        groups.push(group)
        onProgress?.(snapshot())
        if (Date.now() < expires) comparisons.push(decorate().then(() => { onProgress?.(snapshot()) }))
      }
      try {
        await Promise.all([
          Promise.allSettled([withinSource("catalog", deps.catalog())]).then(results => {
            const catalog = results[0]!
            const local = catalog.status === "fulfilled" ? rank(catalog.value, query) : []
            catalogRows.clear()
            if (catalog.status === "fulfilled") for (const row of catalog.value) catalogRows.set(row.id, row)
            const source: SourceStatusV1 = catalog.status === "fulfilled"
              ? { source: "catalog", status: "ok", matched: local.length, skipped: 0 }
              : { source: "catalog", status: "failed", reason: catalog.reason instanceof SourceError ? catalog.reason.reason : "format", detail: "Customization catalog is unavailable" }
            publish({ status: source, candidates: local })
          }),
          ...MARKETPLACES.map(market => Promise.allSettled([withinSource(market.source, loadIndex(market, controllers.get(market.source)!.signal))]).then(results => {
            const result = results[0]!
            const group = (() : { status: SourceStatusV1; candidates: CandidateV1[] } => {
              if (result.status === "rejected") {
                const failure = result.reason instanceof SourceError ? result.reason : new SourceError("network", "Marketplace is unavailable")
                return { status: { source: market.source, status: "failed", reason: failure.reason, detail: failure.message }, candidates: [] }
              }
              const matches = result.value.entries.filter((entry) => relevance(entry.name, entry.name, entry.description, query) > 0)
              const available = matches.flatMap((entry): CandidateV1[] => {
                const candidate = marketplaceCandidate(market, entry)
                return candidate ? [candidate] : []
              })
              return { status: { source: market.source, status: "ok", matched: available.length, skipped: matches.length - available.length }, candidates: rank(available, query) }

            })()
            publish(group)
          })),
          Promise.allSettled([withinSource("mcp-registry", loadRegistry(query, controllers.get("mcp-registry")!.signal))]).then(results => {
            const registry = results[0]!
            // #2000: ranked like the other sources (the Registry answers in name order).
            const found = registry.status === "fulfilled" ? rank(registry.value.map(registryCandidate), query) : []
            const failure = registry.status === "rejected" ? registry.reason instanceof SourceError ? registry.reason : new SourceError("network", "Registry is unavailable") : undefined
            const registryStatus: SourceStatusV1 = failure ? { source: "mcp-registry", status: "failed", reason: failure.reason, detail: failure.message } : { source: "mcp-registry", status: "ok", matched: found.length, skipped: 0 }
            publish({ status: registryStatus, candidates: found })
          }),
          Promise.allSettled([withinSource("opencode-npm", loadNpm(query, controllers.get("opencode-npm")!.signal))]).then(results => {
            const npm = results[0]!
            const npmFound = npm.status === "fulfilled" ? npm.value.filter((pkg) => relevance(pkg.name, pkg.name, pkg.description, query) > 0).map(npmCandidate) : []
            const npmFailure = npm.status === "rejected" ? npm.reason instanceof SourceError ? npm.reason : new SourceError("network", "npm is unavailable") : undefined
            const npmStatus: SourceStatusV1 = npmFailure ? { source: "opencode-npm", status: "failed", reason: npmFailure.reason, detail: npmFailure.message } : { source: "opencode-npm", status: "ok", matched: npmFound.length, skipped: 0 }
            publish({ status: npmStatus, candidates: rank(npmFound, query) })
          }),
        ])
        await Promise.all(comparisons)
        if (Date.now() < expires) await decorate()
        const dockerState = await docker
        const result: SourceSearchResultV1 = { ...snapshot(), ...(dockerState ? { docker: dockerState } : {}) }
        searches.set(searchId, result.sources.map(source => ({ ...source })))
        onProgress?.(result)
        return result
      } finally {
        for (const controller of controllers.values()) controller.abort()
      }
    },
    captureCandidate,
    convertCandidate,
    catalogComparisons,
  }
}

class SourceError extends Error {
  constructor(readonly reason: "network" | "http" | "format", message: string) { super(message) }
}
/** The chosen entry's source command failed; its message names the command and the actual error (BR-27). */
class SourceCommandFailed extends Error {}
class SourceDeadline extends SourceError {
  constructor() { super("network", "Source deadline exceeded") }
}
class SourceSizeLimit extends SourceError {
  constructor() { super("format", "Source exceeded its archive resource budget") }
}
function sourceDeadline<T>(work: Promise<T>, duration: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new SourceDeadline()), duration)
    work.then(value => { clearTimeout(timer); resolve(value) }, error => { clearTimeout(timer); reject(error) })
  })
}
class SourceChanged extends Error {}

type McpIdentity = [transport: string, endpoint: string, headers: string[]]

/** Shared by search folding and the install entry's pre-commit comparison. */
export function pluginRuntimeIdentity(pkg: PluginPackage): string | undefined {
  return identity(pkg.name, pkg.entries.filter((entry) => entry.kind === "mcp").map((entry): McpIdentity | undefined => {
    const endpoint = entry.transport === "stdio" ? stdioIdentity(entry.command) : literal(entry.url)
    return endpoint ? [entry.transport, endpoint, entry.transport === "stdio" ? [] : Object.keys(entry.headers)] : undefined
  }), pkg.entries.filter((entry) => entry.kind === "skill").map((entry) => entry.sourceName))
}

/** Shared installed identity projection for deduplication and read-only search presentation. */
export function installedPackageIdentity(graph: PackageGraphAnnotationsV1 & { root: { name: string } }) {
  const name = graph.source?.kind === "marketplace" ? graph.source.entryName
    : graph.source?.kind === "npm" ? graph.source.name
    : graph.source?.kind === "mcp-registry" ? graph.source.serverName.split("/").at(-1)!
    : graph.root.name
  return { name, runtimeIdentity: graph.declarations ? packageDeclarationRuntimeIdentity(name, graph.declarations) : undefined }
}

/** Installed sanitized declarations use the same identity implementation as captured definitions. */
export function packageDeclarationRuntimeIdentity(name: string, declarations: readonly import("../shared/plugin-install").PackageDeclarationV1[]): string | undefined {
  return identity(name, declarations.flatMap((entry): McpIdentity[] => {
    if (!entry.mcp) return []
    const endpoint = entry.mcp.type === "local" ? stdioIdentity(entry.mcp.command.map((token) => [token])) : entry.mcp.url
    return endpoint ? [[entry.mcp.type === "local" ? "stdio" : "http", endpoint, entry.mcp.type === "remote" ? Object.keys(entry.mcp.headers ?? {}) : []]] : []
  }), declarations.filter((entry) => entry.kind === "skill").map((entry) => entry.sourceName))
}

function identity(name: string, mcps: (McpIdentity | undefined)[], skills: string[]): string | undefined {
  if ((!mcps.length && !skills.length) || mcps.some((entry) => entry === undefined)) return
  return JSON.stringify([name.toLowerCase(), mcps.map((entry) => [entry![0], entry![1], [...new Set(entry![2].map((header) => header.toLowerCase()))].sort()]).sort((left, right) => JSON.stringify(left).localeCompare(JSON.stringify(right))), [...new Set(skills)].sort()])
}

function stdioIdentity(command: readonly Text[]): string | undefined {
  const executable = literal(command[0] ?? [])
  const argument = command.slice(1).find((part) => !literal(part)?.startsWith("-"))
  const token = argument ? literal(argument) : undefined
  if (!executable || (argument && token === undefined)) return
  const version = token?.lastIndexOf("@") ?? -1
  return executable + (token ? " " + (version > 0 ? token.slice(0, version) : token.replace(/==[^=]+$/, "")) : "")
}

function literal(text: Text): string | undefined { return text.every((part) => typeof part === "string") ? text.join("") : undefined }

/**
 * Link mode: the identity is the printed real path plus its top-level entry names and link targets — file contents are not read or
 * hashed. Listing and reading stay inside the printed directory and never follow a link while listing.
 */
export async function captureLinkedDirectory(root: string, source: Source, files: LocatedFiles): Promise<Extract<Capture, { materialization: "link" }>> {
  const inside = (path: string) => {
    if (path && !pluginRelativePath(path)) throw new Error("Linked path is outside the plugin directory")
    return join(root, path)
  }
  const readDirectory = async (path: string): Promise<LinkedNode[]> => {
    const directory = inside(path)
    if (!files.listable(directory)) throw new Error("Linked directory resolves to a credential store")
    return Promise.all((await readdir(directory)).sort().map(async (name): Promise<LinkedNode> => {
      const child = path ? path + "/" + name : name
      const info = await lstat(join(directory, name))
      const mode = info.mode & 0o7777
      if (info.isSymbolicLink()) return { kind: "symlink", path: child, mode, target: await readlink(join(directory, name)) }
      return { kind: info.isDirectory() ? "directory" : "file", path: child, mode }
    }))
  }
  const topLevel = await readDirectory("")
  const bindingId = `sha256:${createHash("sha256").update(canonicalJson([root, topLevel.map(node => [node.path, node.kind, node.kind === "symlink" ? node.target : null])])).digest("hex")}` as const
  return { source, materialization: "link", bindingId, topLevel, readDirectory, readFile: async path => files.readFile(inside(path)) ?? Promise.reject(Error("Linked file is unreadable or resolves to a credential store")) }
}

function treeCapture(source: Source, members: Archive["members"]): Extract<Capture, { materialization: "copy" }> {
  return { source, materialization: "copy", nodes: [...members].map(([path, member]) => ({ ...member.node, path })), readFile: async (path) => {
    const visited = new Set<string>()
    const read = (name: string): Uint8Array => {
      if (visited.has(name)) throw new Error("Captured link cycle")
      visited.add(name)
      const member = members.get(name)
      if (member?.bytes) return member.bytes
      if (member?.node.kind === "symlink") return read(posix.normalize(posix.join(posix.dirname(name), member.node.target)))
      throw new Error("Captured file is missing")
    }
    return read(path)
  } }
}

function registryDocument(bytes: Uint8Array): Record<string, Json> {
  try {
    const value: Json = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes))
    if (isRecord(value)) return value
  } catch { /* Source status carries a safe format error, never response content. */ }
  throw new SourceError("format", "Registry response is not readable")
}

function registryRecord(value: Json): { server: Record<string, Json> & { name: string; version: string }; publisher: NonNullable<CandidateV1["publisher"]> } {
  if (!isRecord(value) || !isRecord(value.server) || typeof value.server.name !== "string" || typeof value.server.version !== "string" || !value.server.version) throw new SourceError("format", "Registry server identity is invalid")
  const server = { ...value.server, name: value.server.name, version: value.server.version }
  const namespace = server.name.split("/")
  if (namespace.length !== 2 || !namespace[1]) throw new SourceError("format", "Registry namespace is invalid")
  if (!isRecord(value._meta) || !isRecord(value._meta["io.modelcontextprotocol.registry/official"])) throw new SourceError("format", "Registry publication metadata is missing")
  const github = namespace[0]!.match(/^io\.github\.([A-Za-z0-9][A-Za-z0-9-]*)$/)
  const publisher: CandidateV1["publisher"] = github ? { kind: "github", account: github[1]! }
    // B5: reverse-domain labels below the top level are RFC 1123 host labels, which may start with a digit (`com.4xciv`).
    : /^[a-z][a-z0-9-]*(?:\.[a-z0-9][a-z0-9-]*)+$/.test(namespace[0]!) ? { kind: "domain", domain: namespace[0]!.split(".").reverse().join(".").replace(/^mcp\./, "") } : undefined
  if (!publisher) throw new SourceError("format", "Registry namespace is invalid")
  return { server, publisher }
}

function isRecord(value: Json | undefined): value is { [key: string]: Json } { return value !== null && typeof value === "object" && !Array.isArray(value) }

function rank(candidates: readonly CandidateV1[], query: string): CandidateV1[] {
  return candidates.filter((entry) => relevance(entry.name, entry.displayName, entry.description, query) > 0)
    .toSorted((left, right) => relevance(right.name, right.displayName, right.description, query) - relevance(left.name, left.displayName, left.description, query))
}
function relevance(name: string, display: string, description: string, query: string): number {
  const target = query.trim().toLowerCase()
  if (!target) return 1
  const names = [name.toLowerCase(), display.toLowerCase()]
  // A namespaced name (`io.github.owner/sketchpad`) matches exactly on its last segment.
  if (names.some((value) => value === target || value.split("/").at(-1) === target)) return 4
  // #2000: a whole word (`sketchpad-mcp`) before letters inside another word (`mysketchpad`).
  if (names.some((value) => value.split(/[^\p{L}\p{N}]+/u).includes(target))) return 3
  if (names.some((value) => value.includes(target))) return 2
  return description.toLowerCase().includes(target) ? 1 : 0
}
/**
 * I-07: a GitHub plugin address as a person pastes it — `owner/repo`, `https://github.com/owner/repo[.git]`, either with
 * `#<branch|tag|commit>`, or `…/tree/<ref>[/<subdirectory>]`. Anything else is not a GitHub address (undefined).
 */
const REF = /^(?!-)(?!.*\.\.)[\w.-]+(?:\/[\w.-]+)*$/
export function parseGitHubSource(text: string): { repository: string; ref: string; path: string } | undefined {
  const value = text.trim()
  const hash = value.indexOf("#")
  const address = hash < 0 ? value : value.slice(0, hash)
  const named = hash < 0 ? undefined : value.slice(hash + 1)
  if (named !== undefined && !REF.test(named)) return
  // The URL parser silently resolves dot segments, even percent-encoded ones (`…/x/%2e%2e`), so they are refused as typed.
  if (address.split("/").some((segment) => { try { return /^\.{1,2}$/.test(decodeURIComponent(segment)) } catch { return true } })) return
  const url = URL.parse(/^[\w.-]+\/[\w.-]+$/.test(address) ? "https://github.com/" + address : address)
  if (!url || url.protocol !== "https:" || url.hostname !== "github.com" || url.username || url.password || url.port || url.search) return
  const raw = url.pathname.split("/").filter(Boolean)
  if (raw.length > 2 && (raw[2] !== "tree" || !raw[3] || named !== undefined)) return
  const repository = githubRepository("https://github.com/" + raw.slice(0, 2).join("/"))
  // The ref and subdirectory segments arrive percent-encoded; decoded, they pass the same checks as typed ones (`a%2F..%2Fb` is `a/../b`).
  const decoded = (() => { try { return raw.slice(3).map(decodeURIComponent) } catch { return undefined } })()
  const ref = decoded?.[0] ?? named ?? "HEAD"
  const subdirectory = decoded?.slice(1).join("/") ?? ""
  if (!repository || raw.length < 2 || !decoded || (decoded.length && !REF.test(ref)) || (subdirectory && !relativePath(subdirectory))) return
  return { repository, ref, path: subdirectory }
}
function githubRepository(value: string): string | undefined {
  const url = URL.parse(value)
  if (!url || url.protocol !== "https:" || url.hostname !== "github.com" || url.username || url.password || url.port || url.search || url.hash) return
  const path = url.pathname.replace(/\.git$/, "").replace(/\/$/, "")
  return /^\/[\w.-]+\/[\w.-]+$/.test(path) ? "https://github.com" + path : undefined
}

/** GitHub codeload's ustar/PAX container, parsed without materializing any path or executing source content. */
async function readArchive(compressed: Uint8Array): Promise<Archive> {
  const bytes = await new Promise<Uint8Array>((resolve, reject) => {
    gunzip(compressed, { maxOutputLength: SOURCE_UNPACK_MAX_BYTES }, (error, output) => {
      if (error) return reject((error as NodeJS.ErrnoException).code === "ERR_BUFFER_TOO_LARGE" ? new SourceSizeLimit() : error)
      resolve(output)
    })
  })
  const members: Archive["members"] = new Map()
  let global: Record<string, string> = {}
  let extended: Record<string, string> = {}
  let root: string | undefined
  let longName: string | undefined
  let longLink: string | undefined
  for (let offset = 0; offset < bytes.length;) {
    const header = bytes.subarray(offset, offset + 512)
    if (header.length !== 512) throw new Error("Truncated tar header")
    if (header.every((byte) => byte === 0)) break
    const checksum = [...header].reduce((sum, byte, index) => sum + (index >= 148 && index < 156 ? 32 : byte), 0)
    if (checksum !== octal(header.subarray(148, 156))) throw new Error("Invalid tar checksum")
    const size = octal(header.subarray(124, 136))
    const data = bytes.subarray(offset + 512, offset + 512 + size)
    if (data.length !== size) throw new Error("Truncated tar member")
    offset += 512 + Math.ceil(size / 512) * 512
    const type = text(header.subarray(156, 157))
    if (type === "g") { global = { ...global, ...pax(data) }; continue }
    if (type === "x") { extended = pax(data); continue }
    if (type === "L") { longName = text(data).replace(/\n$/, ""); continue }
    if (type === "K") { longLink = text(data).replace(/\n$/, ""); continue }
    const prefix = text(header.subarray(345, 500))
    const path = (extended.path ?? longName ?? (prefix ? prefix + "/" : "") + text(header.subarray(0, 100))).replace(/\/$/, "")
    const link = extended.linkpath ?? longLink ?? text(header.subarray(157, 257))
    extended = {}; longName = undefined; longLink = undefined
    if (!relativePath(path)) throw new Error("Invalid tar path")
    const segments = path.split("/")
    root ??= segments[0]
    if (segments[0] !== root) throw new Error("Multiple archive roots")
    const name = segments.slice(1).join("/")
    if (!name) continue
    if (members.has(name)) throw new Error("Duplicate archive destination")
    const mode = octal(header.subarray(100, 108))
    if (mode > 0o7777) throw new Error("Invalid tar mode")
    if (type === "5") { members.set(name, { node: { kind: "directory", path: name, mode } }); continue }
    if (type === "2") { members.set(name, { node: { kind: "symlink", path: name, target: link } }); continue }
    if (type !== "0" && type !== "") throw new Error("Unsupported tar member")
    members.set(name, { node: { kind: "file", path: name, mode, bytes: data.length, digest: ("sha256:" + createHash("sha256").update(data).digest("hex")) as `sha256:${string}` }, bytes: data })
  }
  return { commit: global.comment, members }
}
function text(bytes: Uint8Array): string { return new TextDecoder("utf-8", { fatal: true }).decode(bytes).split("\0", 1)[0]! }
function octal(bytes: Uint8Array): number {
  const value = text(bytes).trim()
  if (!/^[0-7]+$/.test(value)) throw new Error("Invalid tar number")
  const parsed = Number.parseInt(value, 8)
  if (!Number.isSafeInteger(parsed)) throw new Error("Invalid tar number")
  return parsed
}
function relativePath(value: string): boolean { return !!value && !value.includes("\0") && !value.includes("\\") && !value.startsWith("/") && !/^[A-Za-z]:/.test(value) && value.split("/").every((segment) => !!segment && segment !== "." && segment !== "..") }
function pax(bytes: Uint8Array): Record<string, string> {
  const fields: Record<string, string> = {}
  for (let offset = 0; offset < bytes.length;) {
    const space = bytes.indexOf(32, offset)
    if (space < offset) throw new Error("Invalid pax record")
    const sizeText = text(bytes.subarray(offset, space))
    if (!/^\d+$/.test(sizeText)) throw new Error("Invalid pax length")
    const size = Number(sizeText)
    if (!Number.isSafeInteger(size) || size <= space - offset + 1 || offset + size > bytes.length || bytes[offset + size - 1] !== 10) throw new Error("Invalid pax length")
    const record = text(bytes.subarray(space + 1, offset + size - 1))
    const equals = record.indexOf("=")
    if (equals < 1) throw new Error("Invalid pax field")
    fields[record.slice(0, equals)] = record.slice(equals + 1)
    offset += size
  }
  return fields
}


/** A hint from the same metadata authority as source discovery; unavailable metadata never pins a command. */
export async function suggestPluginVersion(entry: Extract<import("@codepuppy/kernel").EntryV2, { kind: "mcp" }>, request: (url: string, init?: RequestInit) => Promise<Response> = mainOutboundFetch) {
  if (entry.transport !== "stdio" || !entry.floatingVersion) return
  const launcher = entry.command[0]?.[0]
  if (launcher !== "npx" && launcher !== "uvx") return
  // npx names a package `name@version`, uvx `name==version`; each asks its own registry for the latest release.
  const npm = launcher === "npx"
  const name = npm ? entry.floatingVersion.token.replace(/(?<!^)@[^@/]*$/, "") : entry.floatingVersion.token.split("==")[0]!
  if (!(npm ? /^(?:@[a-z0-9._-]+\/)?[a-z0-9._-]+$/i : /^[a-z0-9][a-z0-9._-]*$/i).test(name)) return
  try {
    const response = await request(npm ? NPM_REGISTRY + "/" + encodeURIComponent(name) + "/latest" : PYPI_REGISTRY + "/" + encodeURIComponent(name) + "/json", { signal: AbortSignal.timeout(PLUGIN_SOURCE_DEADLINE_MS) })
    if (!response.ok) return
    const metadata: unknown = await response.json()
    const published = npm ? metadata : metadata && typeof metadata === "object" && "info" in metadata ? metadata.info : undefined
    // PyPI treats `-`, `_` and `.` as one character in a project name.
    const same = (left: string, right: string) => npm ? left === right : left.toLowerCase().replace(/[-_.]+/g, "-") === right.toLowerCase().replace(/[-_.]+/g, "-")
    return published && typeof published === "object" && "name" in published && typeof published.name === "string" && same(published.name, name) && "version" in published && typeof published.version === "string" ? published.version : undefined
  } catch { return }
}
