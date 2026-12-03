import type { PackagesStore, Reader } from "./index"
import { catalogVersionLess, sha256Hex } from "../catalog-channels"

export type ChannelVerification = {
  document: string
  sequence: number
  sha256: string
  expires: string
  verified_at: string
  catalog_version: string | null
  target_sha256: string | null
}

export function channelVerification(document: string, doc: { sequence: number; expires: string; target?: { catalogVersion: string; sha256: string } }, body: string | Buffer, now: number): ChannelVerification {
  return { document, sequence: doc.sequence, sha256: sha256Hex(body), expires: doc.expires,
    verified_at: new Date(now).toISOString(), catalog_version: doc.target?.catalogVersion ?? null, target_sha256: doc.target?.sha256 ?? null }
}

/** The signed bytes live in cache; their high-water marks belong to the durable ledger. */
export function channelRollbackError(db: Reader, candidate: ChannelVerification): string | undefined {
  const prior = db.prepare("SELECT * FROM channel_state WHERE document = ?").get(candidate.document)
  if (!prior) return
  return channelVerificationError(candidate, { sequence: Number(prior.sequence), sha256: String(prior.sha256), catalog_version: typeof prior.catalog_version === "string" ? prior.catalog_version : null, target_sha256: typeof prior.target_sha256 === "string" ? prior.target_sha256 : null })
}

export function channelVerificationError(candidate: ChannelVerification, prior: Pick<ChannelVerification, "sequence" | "sha256" | "catalog_version" | "target_sha256">): string | undefined {
  if (candidate.sequence < Number(prior.sequence) || candidate.sequence === prior.sequence && candidate.sha256 !== prior.sha256)
    return `R5 ${candidate.document} sequence regression/replacement against durable high-water`
  if (candidate.catalog_version !== null && typeof prior.catalog_version === "string") {
    if (catalogVersionLess(candidate.catalog_version, prior.catalog_version)) return `R6 ${candidate.document} catalog version rollback`
    if (candidate.catalog_version === prior.catalog_version && candidate.target_sha256 !== prior.target_sha256)
      return `R7 ${candidate.document} content replaced at the same catalog version`
  }
}

const pendingVerifications = new WeakMap<PackagesStore, number>()

export async function recordChannelVerification(store: PackagesStore, candidates: ChannelVerification[], publish?: () => void) {
  // Verification time is observational; unchanged signed marks keep their first durable receipt.
  if (!publish && !pendingVerifications.has(store) && store.read(db => candidates.every(candidate => {
    const prior = db.prepare("SELECT * FROM channel_state WHERE document = ?").get(candidate.document)
    return prior && candidate.sequence === prior.sequence && candidate.sha256 === prior.sha256 && candidate.expires === prior.expires && candidate.catalog_version === prior.catalog_version && candidate.target_sha256 === prior.target_sha256
  }))) return
  pendingVerifications.set(store, (pendingVerifications.get(store) ?? 0) + 1)
  return store.mutate("save-config", async () => {}, db => {
    for (const candidate of candidates) {
      const error = channelRollbackError(db, candidate)
      if (error) throw Error(error)
    }
    // Signed files publish before durable marks, after the serialized transaction rechecks every member.
    publish?.()
    for (const candidate of candidates) db.prepare(`INSERT INTO channel_state
      (document, sequence, sha256, expires, verified_at, catalog_version, target_sha256) VALUES (?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(document) DO UPDATE SET sequence=excluded.sequence, sha256=excluded.sha256,
      expires=excluded.expires, verified_at=excluded.verified_at, catalog_version=excluded.catalog_version, target_sha256=excluded.target_sha256`)
      .run(candidate.document, candidate.sequence, candidate.sha256, candidate.expires, candidate.verified_at, candidate.catalog_version, candidate.target_sha256)
    return { value: undefined, afterCommit: [] }
  }).finally(() => {
    const remaining = pendingVerifications.get(store)! - 1
    if (remaining) pendingVerifications.set(store, remaining)
    else pendingVerifications.delete(store)
  })
}
