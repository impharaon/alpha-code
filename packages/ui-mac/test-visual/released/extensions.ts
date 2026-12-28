// 定制中心各页要的数据:装了哪几个包、各自什么状态、技能与助手的正文。包的内容取自随应用带的那份目录,与原生端截图
// (codepuppy-desktop/tests/scenarios/native_page.rs 的 `installs`)装的是同一份。
import snapshot from "../../../ext/resources/catalog-v2/snapshot.json"
import type { ExtensionDisplayState, ExtensionStatusProjectionV1 } from "../../../ext/host/shared/extension-status-projection"
import type { PackageUpdateCheckV1 } from "../../../ext/host/shared/plugin-install"
import type { InstalledPackageV1 } from "../../src/preload/types"
import type { CatalogPackageViewV1 } from "../../src/shared/catalog-package-view"
import type { HubEntityDetailResultV1, HubEntityRefV1 } from "../../src/shared/hub-entity-detail"

type Entry = {
  id: string
  kind: "mcp" | "skill" | "command" | "agent" | "cloud"
  sourceName: string
  directory?: string
  instruction?: string[]
  display?: { displayName?: string; shortDescription?: string }
  invocation?: { deniedTools: { tool: string }[] }
  behavior?: CatalogPackageViewV1["cloud"]
}
type Manifest = {
  id: string
  version: string
  name: string
  entries: Entry[]
  description?: string
  presentation: CatalogPackageViewV1["presentation"]
  ownership: CatalogPackageViewV1["ownership"]
  secrets: { id: string; label: string }[]
  tree: { path: string; kind: string; bytes?: number }[]
}
const manifests = (JSON.parse(snapshot.channels.stable.payload.body) as { packages: { manifest: Manifest }[] }).packages.map((entry) => entry.manifest)

/** 目录里的一个包,如 main 的 `evaluatePackageForHost`(src/main/package-installability.ts)所给。 */
function viewOf(manifest: Manifest): CatalogPackageViewV1 {
  const secrets = manifest.secrets.map((need) => ({ prerequisiteId: need.id, label: need.label, required: true }))
  const cloudEntries = manifest.entries.flatMap((entry) => (entry.kind === "cloud" ? [{ id: entry.id, behavior: entry.behavior! }] : []))
  return {
    catalogId: manifest.id, verdict: "compatible",
    action: secrets.length
      ? { kind: "resolve-prerequisite", enabled: true, reasonCode: "package-prerequisite-required" }
      : { kind: "install", enabled: true, reasonCode: "package-compatible" },
    components: manifest.entries.map((entry, index) => ({ componentId: entry.id, kind: entry.kind, role: index === 0 ? "root" : "leaf", required: true, included: true, skipReasonCode: null })),
    prerequisites: { status: secrets.length ? "required-action" : "ready", items: secrets },
    presentation: { ...manifest.presentation, displayName: manifest.presentation.displayName ?? manifest.name, description: manifest.description ?? "", version: manifest.version },
    ownership: manifest.ownership,
    ...(cloudEntries[0] ? { cloud: cloudEntries[0].behavior } : {}),
    ...(cloudEntries.length > 1 ? { cloudEntries } : {}),
  }
}

/** 装着的包、它的状态与装着的版本;「mcp:git」有新版本。 */
const INSTALLED: { id: string; state: ExtensionDisplayState; version?: string }[] = [
  { id: "package:dev-kit", state: "enabled" },
  { id: "package:github", state: "needs_config" },
  { id: "mcp:git", state: "enabled", version: "1.0.0" },
  { id: "package:video", state: "disabled" },
  { id: "package:supabase", state: "needs_auth" },
]
const PAGES = ["ext-installed", "ext-packages-installed", "ext-skills-installed", "ext-agents-installed", "ext-menu", "ext-package", "ext-package-connector", "ext-skill", "ext-agent", "ext-builtin-changed"]

/** 这几页画的是还没取到远端目录时的样子:用随应用带的那份,按类分组。取到之后是另一种排法,见 `ext-reached`。 */
const UNREACHED = ["extensions", "ext-search", "ext-no-match", "ext-installed", "ext-menu", "ext-cloud"]

/** 用户对内置能力改过什么。 */
const builtinOf = (page: string) =>
  page === "ext-builtin-changed"
    ? { agents: { hide: ["plan"], disable: ["explore"], allow: [], override: { general: { prompt: "先列出步骤，再动手。" } } }, commands: { override: {} } }
    : { agents: { hide: [], disable: [], allow: [], override: {} }, commands: { override: {} } }

/** 指令去掉文件头之后的正文。 */
const bodyOf = (entry: Entry) => (entry.instruction ?? []).join("").replace(/^---\n[\s\S]*?\n---\n/, "").trim()
/** 一句话说明:目录里写的,没写就用文件头里的 `description`,如 main 的 `packageEntityDetail`。 */
const shortOf = (entry: Entry) => entry.display?.shortDescription ?? /^description:\s*(.+)$/m.exec((entry.instruction ?? []).join("").split("\n---\n")[0]!)?.[1]?.trim().replace(/^(["'])(.*)\1$/, "$2")
const titleOf = (entry: Entry) => entry.display?.displayName ?? entry.sourceName

export function installedExtensions(page: string, now: number) {
  const packages = PAGES.includes(page)
    ? INSTALLED.map((row) => ({ ...row, manifest: manifests.find((manifest) => manifest.id === row.id)! }))
    : []
  const nameOf = (manifest: Manifest) => manifest.presentation.locales?.zh?.displayName ?? manifest.presentation.displayName
  const status = packages.map(({ id, state, manifest }): ExtensionStatusProjectionV1 => {
    const isOn = state !== "disabled"
    const readiness = {
      auth: state === "needs_auth" || state === "needs_config" ? ({ kind: "needs_auth" } as const) : ({ kind: "not_required" } as const),
      connection: { kind: "not_applicable" } as const,
      loaded: "loaded" as const,
    }
    return {
      packageId: id, scopeKey: "", v: 1, revision: 1, observedAt: now, installed: true, enabled: isOn,
      operation: { kind: "idle" }, readiness, observation: "current", displayName: nameOf(manifest), surface: "package",
      display: { state, actions: [] },
      components: manifest.entries.map((entry) => ({
        ...readiness, componentId: entry.id, kind: entry.kind, enabled: isOn, name: entry.sourceName, displayName: titleOf(entry),
        ...(entry.display?.shortDescription ? { shortDescription: entry.display.shortDescription } : {}),
        ...(entry.kind === "mcp" ? { authKind: state === "needs_config" ? ("secret" as const) : state === "needs_auth" ? ("oauth" as const) : ("none" as const) } : {}),
      })),
    }
  })
  const installed = packages.map(({ id, state, version, manifest }): InstalledPackageV1 => ({
    packageId: id, desiredState: state === "disabled" ? "disabled" : "enabled", installedGraphDigest: `sha256:${"0".repeat(64)}`,
    displayName: nameOf(manifest), description: manifest.presentation.locales?.zh?.description, runs: "local",
    rootComponentName: manifest.name, version: version ?? manifest.version, origin: "catalog",
    components: manifest.entries.map((entry) => ({
      componentId: entry.id, kind: entry.kind, name: entry.sourceName, required: true, desiredState: state === "disabled" ? "disabled" : "enabled",
    })),
  }))
  const updates = packages.map(({ id, version, manifest }): PackageUpdateCheckV1 =>
    version
      ? { packageId: id, status: "available", installed: version, latest: manifest.version, upgrade: { kind: "catalog", catalogId: id } }
      : { packageId: id, status: "current", installed: manifest.version },
  )
  const detail = async (ref: HubEntityRefV1): Promise<HubEntityDetailResultV1> => {
    const manifest = ref.source === "package" ? packages.find((row) => row.id === ref.packageId)?.manifest : undefined
    const entry = manifest?.entries.find((known) => ref.source === "package" && known.kind === ref.kind && known.sourceName === ref.name)
    if (!manifest || !entry) return { ok: false, reason: "not-found" }
    const files = manifest.tree.filter((file) => file.kind === "file" && entry.directory && file.path.startsWith(`${entry.directory}/`) && !file.path.endsWith("/SKILL.md"))
    return {
      ok: true,
      detail: {
        kind: entry.kind === "agent" ? "agent" : "skill", name: entry.sourceName, displayName: titleOf(entry),
        ...(shortOf(entry) ? { shortDescription: shortOf(entry)! } : {}),
        provenance: { kind: "package", packageId: manifest.id, packageName: nameOf(manifest), scopeKey: "" },
        enabled: true, body: bodyOf(entry), ...(entry.kind === "skill" ? { command: entry.sourceName } : {}), mcpDependencies: [],
        rules: (entry.invocation?.deniedTools ?? []).map(({ tool }) => ({ tool, rule: "deny" as const })),
        bundledFiles: files.map((file) => ({ path: file.path.slice(entry.directory!.length + 1), bytes: file.bytes ?? 0 })),
        preloadSkills: [],
      },
    }
  }
  const views = manifests.map(viewOf)
  const version = "2026-12-15.1"
  const catalog = UNREACHED.includes(page) ? { source: "none" as const, error: "" } : {
    source: "remote" as const, catalog: { version, entries: [], packages: views }, version,
    fetchedAt: new Date(now).toISOString(), via: "direct", channel: "stable" as const,
  }
  const packageDetail = async (id: string) => views.find((view) => view.catalogId === id) ?? null
  return { status, installed, updates, detail, catalog, packageDetail, builtin: builtinOf(page) }
}
