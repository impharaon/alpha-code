import type { PackageSourceV1, PackageUpdateCheckV1, PackageUpdateUnknownReason } from "../../../ext/host/shared/plugin-install"
import { catalogVersionLess } from "./catalog-channels"
import type { PackageGraphV1 } from "../shared/installed-package-view"
import { pluginContentDigest, sourceOf } from "./package-source"
import { MARKETPLACE_REPOSITORIES, type createPluginSources } from "./plugin-sources"

type Sources = Pick<ReturnType<typeof createPluginSources>, "latestRelease" | "captureGit" | "captureFolder" | "prepareCapture" | "convertCandidate" | "isCommandCandidate">
export type InstalledPackageForUpdate = { graph: PackageGraphV1; version: string | null }

/**
 * Checks each installed package against where it came from: the catalog's current version, the registry's latest release,
 * the repository's current commit, or the folder's current content. Every arm issues the newer content as a candidate (or
 * names the catalog id), so upgrading is the ordinary install of it.
 */
export function createPackageUpdateChecker(deps: {
  installed: () => InstalledPackageForUpdate[]
  sources: Sources
  /** DESIGN-v033-plugins-preview-office §4.7: undefined = the catalog could not be read. */
  catalogVersion: (packageId: string) => Promise<{ listed: true; version: string } | { listed: false } | undefined>
}) {
  const unknown = (packageId: string, reason: PackageUpdateUnknownReason): PackageUpdateCheckV1 => ({ packageId, status: "unknown", reason })

  /** A single candidate for the newer content at `source`, with its comparable label; undefined when it cannot be found. */
  async function latestCandidate(graph: PackageGraphV1, source: Exclude<PackageSourceV1, { kind: "catalog" | "created" }>) {
    const converted = async (candidateId: string) => {
      const result = await deps.sources.convertCandidate(candidateId)
      return result.ok ? result : undefined
    }
    // A Git or folder source that lists several plugins in a marketplace manifest: the installed entry is the one whose
    // plugin key gives the package ID (`local:<key>`, as capturedPluginIdentity names it).
    const entryOf = (prepared: Awaited<ReturnType<Sources["prepareCapture"]>>) =>
      prepared.kind === "package" ? prepared.candidateId : prepared.entries.find(item => "local:" + item.pluginKey.toLowerCase().replace(/[^a-z0-9._-]/g, "-") === graph.packageId)?.id
    if (source.kind === "npm" || source.kind === "mcp-registry") {
      const release = await deps.sources.latestRelease(source.kind === "npm" ? { kind: "npm", name: source.name } : { kind: "mcp-registry", serverName: source.serverName })
      const installed = source.version
      return { candidateId: release.candidateId, installed, latest: release.version, changed: release.version !== installed }
    }
    if (source.kind === "git") {
      const capture = await deps.sources.captureGit(source.repository, source.ref ?? "HEAD", source.path)
      const candidateId = entryOf(await deps.sources.prepareCapture(capture))
      if (!candidateId) return
      // A command entry is compared by the archive's commit; its locator never runs during a check.
      const latest = deps.sources.isCommandCandidate(candidateId) ? capture.source.commit : (await converted(candidateId))?.capture.source.commit
      return latest ? { candidateId, installed: source.commit.slice(0, 12), latest: latest.slice(0, 12), changed: latest !== source.commit } : undefined
    }
    if (source.kind === "marketplace") {
      // A marketplace entry is found again through the marketplace that lists it: the repository it was installed from
      // (at the branch/tag the user named, HEAD when none), or the ecosystem's official one when the entry points at a repository of its own.
      const roots = [...new Set([source.repository, MARKETPLACE_REPOSITORIES[source.ecosystem]])]
      for (const root of roots) {
        const capture = await deps.sources.captureGit(root, root === source.repository && source.ref ? source.ref : "HEAD").catch(() => undefined)
        const prepared = capture && await deps.sources.prepareCapture(capture).catch(() => undefined)
        const entry = prepared?.kind === "marketplace" ? prepared.entries.find(item => item.pluginKey === source.entryName) : undefined
        if (entry && deps.sources.isCommandCandidate(entry.id)) {
          const commit = capture?.source.commit
          return commit ? { candidateId: entry.id, installed: source.commit.slice(0, 12), latest: commit.slice(0, 12), changed: commit !== source.commit } : null
        }
        const latest = entry && (await converted(entry.id))
        const next = latest && sourceOf(latest.capture)
        if (entry && next?.kind === "marketplace") return { candidateId: entry.id, installed: source.commit.slice(0, 12), latest: next.commit.slice(0, 12), changed: next.commit !== source.commit }
      }
      return
    }
    // A local folder: the same path captured again; changed content is a different content digest.
    if (!source.path) return
    // DESIGN-v033-plugins-preview-office §4.7: a folder marketplace entry is found again by its stable plugin key, not its display name.
    const candidateId = entryOf(await deps.sources.prepareCapture(await deps.sources.captureFolder(source.path)))
    if (candidateId && deps.sources.isCommandCandidate(candidateId)) return null
    const latest = candidateId && (await converted(candidateId))
    if (!candidateId || !latest) return
    const digest = pluginContentDigest(latest.package)
    return { candidateId, installed: graph.envelopeDigest.slice(7, 19), latest: digest.slice(7, 19), changed: digest !== graph.envelopeDigest }
  }

  async function checkOne({ graph, version }: InstalledPackageForUpdate): Promise<PackageUpdateCheckV1> {
    const source = graph.source
    if (!source || source.kind === "created" || (source.kind === "local-folder" && !source.path)) return unknown(graph.packageId, "no-source")
    try {
      if (source.kind === "catalog") {
        const listing = await deps.catalogVersion(graph.packageId)
        if (!listing) return unknown(graph.packageId, "unreachable")
        if (!listing.listed) return unknown(graph.packageId, "not-listed")
        const latest = listing.version
        if (!version) return unknown(graph.packageId, "unreachable")
        return catalogVersionLess(version, latest)
          ? { packageId: graph.packageId, status: "available", installed: version, latest, upgrade: { kind: "catalog", catalogId: graph.packageId } }
          : { packageId: graph.packageId, status: "current", installed: version }
      }
      const found = await latestCandidate(graph, source)
      if (found === null) return unknown(graph.packageId, "no-source")
      if (!found) return unknown(graph.packageId, "unreachable")
      return found.changed
        ? { packageId: graph.packageId, status: "available", installed: found.installed, latest: found.latest, upgrade: { kind: "candidate", candidateId: found.candidateId } }
        : { packageId: graph.packageId, status: "current", installed: found.installed }
    } catch {
      return unknown(graph.packageId, "unreachable")
    }
  }

  return { check: (packageId?: string) => Promise.all(deps.installed().filter(item => packageId === undefined || item.graph.packageId === packageId).map(checkOne)) }
}
