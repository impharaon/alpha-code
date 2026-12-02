// R-08 (design §4.8): a catalog sync must not roll the in-repo snapshot back. The scratch consumer store starts empty, so
// before any remote refresh the verified in-repo snapshot is replayed into it and its trust / channel / snapshot
// documents are recorded as the durable high-water; refreshChannelCatalog then rejects an older remote set (R5/R6/R7)
// fail-closed. No in-repo snapshot = no baseline (first sync); one that does not verify stops the sync.
import { copyFileSync, existsSync, mkdirSync } from "node:fs"
import { dirname } from "node:path"
import { BUILTIN_CATALOG_PUBKEY_B64, channelStatePath, readCachedSnapshot, readCachedTrust, readChannelLastKnownGood } from "../src/main/catalog-channels"
import { channelVerification, recordChannelVerification } from "../src/main/packages-store/channel-state"
import type { PackagesStore } from "../src/main/packages-store/index"

export async function seedCatalogBaseline(userDataPath: string, store: PackagesStore, snapshotFile: string, nowMs = Date.now()): Promise<boolean> {
  if (!existsSync(snapshotFile)) return false
  mkdirSync(dirname(channelStatePath(userDataPath)), { recursive: true })
  copyFileSync(snapshotFile, channelStatePath(userDataPath))
  const fail = (what: string): never => { throw new Error(`in-repo Catalog V2 snapshot ${snapshotFile} does not verify (${what}); refusing to sync without a rollback baseline`) }
  const trust = readCachedTrust(userDataPath, BUILTIN_CATALOG_PUBKEY_B64, nowMs) ?? fail("trust")
  const channel = readChannelLastKnownGood(userDataPath, "stable", trust.doc, nowMs) ?? fail("stable channel")
  const snapshot = readCachedSnapshot(userDataPath, "stable", trust.doc, nowMs)
  if (snapshot.status !== "valid") fail("snapshot")
  const valid = snapshot as Extract<typeof snapshot, { status: "valid" }>
  await recordChannelVerification(store, [
    channelVerification("trust", trust.doc, trust.body, nowMs),
    channelVerification("snapshot", valid.doc, valid.body, nowMs),
    channelVerification("channel:stable", channel.doc, channel.docBody, nowMs),
  ])
  return true
}
