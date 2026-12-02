import { readPreinstallSeed } from "./first-party-seed"
import { resourcesRoot } from "./runtime-resources"
import bundledSnapshot from "../../resources/catalog-v2/snapshot.json"
import { packagesStoreForRead } from "./packages-store/service"
import { writeLayerFile } from "./layer-file"
import { channelStatePath, verifyCatalogSnapshot, sha256Hex, type SignedCatalogSnapshot } from "./catalog-channels"
import { channelVerification, recordChannelVerification } from "./packages-store/channel-state"
import { BUILTIN_CATALOG_PUBKEY_B64, catalogVersionLess, readCachedTrust, readChannelLastKnownGood, refreshChannelCatalog, type ChannelClientDeps, type ChannelName, type DecodedCatalog, type FailureClass } from "./catalog-channels"
import { evaluateCatalogPackagesForHost, type PackageEvaluator, type PackageInstallabilityDeps } from "./package-installability"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
export { catalogVersionLess }

export type RemoteCatalogResult =
  | { source: "remote" | "cache"; catalog: DecodedCatalog; version: string; fetchedAt: string; error?: string; via: `channel-${ChannelName}`; channel: ChannelName; reasonClass?: FailureClass; packageViews?: CatalogPackageViewV1[]; snapshotDigest?: string }
  | { source: "none"; error: string; reasonClass: FailureClass }
export type RemoteCatalogDeps = ChannelClientDeps & { packageEvaluator?: PackageEvaluator; packageInstallability?: PackageInstallabilityDeps }

export const PACKAGE_DETAIL_IPC_CHANNEL = "ext-package-detail"

export function registerPackageCatalogReadIpcHandlers(
  register: (channel: string, handler: (event: unknown, ...args: unknown[]) => unknown) => void,
  refresh: () => Promise<RemoteCatalogResult>,
) {
  // I-15:打开定制中心时载入目录;包行刷新读最近一次载入的视图(视图只由已验目录与本宿主算出),
  // 还没载入过或那次什么都没取到时才载入。
  let loaded: RemoteCatalogResult | undefined
  const load = () => refresh().then((result) => (loaded = result))
  register("ext-remote-catalog", () => load().then(projectRemoteCatalogForRenderer))
  register(PACKAGE_DETAIL_IPC_CHANNEL, (_event, catalogId) =>
    typeof catalogId !== "string"
      ? Promise.resolve(null)
      : (loaded && loaded.source !== "none" ? Promise.resolve(loaded) : load()).then((result) =>
          result.source === "none"
            ? null
            : (result.packageViews?.find((view) => view.catalogId === catalogId) ?? null),
        ),
  )
}

export function projectRemoteCatalogForRenderer(
  result: RemoteCatalogResult,
):
  | {
      source: "remote" | "cache"
      catalog: { version: string; entries: unknown[]; packages?: CatalogPackageViewV1[] }
      version: string
      fetchedAt: string
      error?: string
      via: string
      channel: ChannelName
    }
  | { source: "none"; error: string } {
  if (result.source === "none") return { source: "none", error: result.error }
  const catalog = result.catalog
  return {
    source: result.source,
    catalog: {
      version: catalog.version,
      entries: [],
      ...(result.packageViews ? { packages: result.packageViews } : {}),
    },
    version: result.version,
    fetchedAt: result.fetchedAt,
    ...(result.error ? { error: result.error } : {}),
    via: result.via,
    channel: result.channel,
  }
}

export async function evaluateRemoteCatalogPackages(
  result: RemoteCatalogResult,
  deps: Pick<RemoteCatalogDeps, "packageEvaluator" | "packageInstallability"> = {},
): Promise<RemoteCatalogResult> {
  if (result.source === "none") return result
  const evaluated = await evaluateCatalogPackagesForHost(
    result.catalog,
    deps.packageInstallability,
    deps.packageEvaluator,
  )
  if (evaluated.views.length === 0) return result
  return { ...result, packageViews: evaluated.views }
}

function seedCatalogItems() {
  try { return readPreinstallSeed(resourcesRoot()).packages.map(item => ({ manifest: item.manifest })) }
  catch (error) { console.warn("[remote-catalog] preinstall seed unreadable", error instanceof Error ? error.message : String(error)); return [] }
}

async function reconcileFirstPartyFromCatalog(userDataPath: string, catalog: DecodedCatalog) {
  try {
    const [{ packagesStore }, { prepareCatalogPackage }, { reconcileRemoteFirstPartyUpdates }] = await Promise.all([
      import("./packages-store/service"), import("./packages-store/catalog"), import("./first-party-reconcile"),
    ])
    await reconcileRemoteFirstPartyUpdates({
      store: packagesStore(userDataPath), userDataPath, catalog,
      prepare: packageId => prepareCatalogPackage({ catalog, packageId }),
    })
  } catch (error) {
    console.warn("[first-party] remote update reconcile skipped", error instanceof Error ? error.message : String(error))
  }
}

const inflightRefresh = new Map<string, Promise<RemoteCatalogResult>>()
export async function refreshRemoteCatalog(
  userDataPath: string,
  channel: ChannelName,
  deps: RemoteCatalogDeps = {},
): Promise<RemoteCatalogResult> {
  const key = JSON.stringify([userDataPath, channel])
  const existing = inflightRefresh.get(key)
  if (existing) return existing
  const p = refreshRemoteCatalogUncoalesced(userDataPath, channel, deps)
    .then(async result => {
      if (result.source === "none") return result
      // `#1889` channel 2: a refreshed catalog may carry newer first-party versions; upgrading them never blocks this result.
      void reconcileFirstPartyFromCatalog(userDataPath, result.catalog)
      // The preinstall seed's packages stay offered offline; the verified catalog's own entry wins.
      const seeded = seedCatalogItems()
      const catalog = { ...result.catalog, usable: [...result.catalog.usable, ...seeded.filter(item => !result.catalog.usable.some(remote => remote.manifest.id === item.manifest.id) && !result.catalog.needsNewerApp.includes(item.manifest.id)).map(item => ({ manifest: item.manifest }))] }
      return evaluateRemoteCatalogPackages({ ...result, catalog }, deps)
    })
    .catch((error): RemoteCatalogResult => {
      console.error("[remote-catalog] Catalog verification failed", error)
      return { source: "none", error: "Catalog verification failed", reasonClass: "security" }
    })
    .finally(() => inflightRefresh.delete(key))
  inflightRefresh.set(key, p)
  return p
}

async function refreshRemoteCatalogUncoalesced(userDataPath: string, channel: ChannelName, deps: RemoteCatalogDeps): Promise<RemoteCatalogResult> {
  try {
    if (channel === "stable" && !readCachedCatalog(userDataPath, deps)) {
      const snapshot = bundledSnapshot as SignedCatalogSnapshot
      const now = (deps.now ?? Date.now)()
      const bundle = verifyCatalogSnapshot(snapshot, channel, now, deps.builtinKeyB64)
      if (bundle) {
        const store = deps.store ?? (await import("./packages-store/service")).packagesStore(userDataPath)
        const documents = [
          { document: "trust", doc: bundle.trust.doc, body: bundle.trust.body },
          { document: "snapshot", doc: bundle.snapshot.doc, body: bundle.snapshot.body },
          { document: "advisories", doc: bundle.advisories, body: snapshot.advisories!.body },
          { document: "channel:stable", doc: bundle.doc, body: bundle.docBody },
        ].map(item => channelVerification(item.document, item.doc, item.body, now))
        try {
          await recordChannelVerification(store, documents)
          writeLayerFile(channelStatePath(userDataPath), JSON.stringify(snapshot))
        } catch (error) { console.warn("[remote-catalog] Bundled snapshot refused: " + String(error)) }
      }
    }
    const result = await refreshChannelCatalog(userDataPath, channel, deps)
    if (result.source === "none") return result
    return { ...result, via: `channel-${channel}` }
  } catch (error) {
    return { source: "none", error: String(error), reasonClass: "security" }
  }
}

/** Offline reads use the same channel signatures, snapshot pins and V2 decoder. */
export function readCachedCatalog(userDataPath: string, deps: ChannelClientDeps = {}) {
  const store = deps.store ?? packagesStoreForRead(userDataPath)
  if (!store) return null
  const now = (deps.now ?? Date.now)()
  const trust = readCachedTrust(userDataPath, deps.builtinKeyB64 ?? BUILTIN_CATALOG_PUBKEY_B64, now, store)
  if (!trust) return null
  const result = readChannelLastKnownGood(userDataPath, "stable", trust.doc, now, store)
  return result ? { catalog: result.catalog, version: result.catalog.version, fetchedAt: result.fetchedAt, snapshotDigest: result.snapshotDigest } : null
}
