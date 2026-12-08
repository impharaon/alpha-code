/**
 * #2000 D2 (owner decision 2026-12-08): a folder whose view is open in the desktop is never evicted for idleness —
 * viewing counts as activity. The desktop renews a lease for the folder it shows (through the RPC below, answered by
 * ext inside that folder's Location); the engine's idle sweep keeps a folder whose lease is live, at its
 * `codepuppy(#2000 D2)` mark in packages/core/src/location-activity.ts. A folder nobody shows loses its lease and is
 * evicted as before. Process-wide through globalThis: ext and the engine are separate bundles in one process.
 */
export const LOCATION_VIEW_RPC = { id: "codepuppy.location-view", methods: { viewing: "viewing" } } as const

/** How often the desktop renews the lease of the folder it shows, and how long one renewal keeps it. */
export const LOCATION_VIEW_RENEW_MS = 5 * 60_000
export const LOCATION_VIEW_LEASE_MS = 12 * 60_000

type Ref = { readonly directory: string; readonly workspaceID?: string }

const LEASES = Symbol.for("codepuppy.location-view.leases")
const leases = () => ((globalThis as { [LEASES]?: Map<string, number> })[LEASES] ??= new Map())
const key = (ref: Ref) => JSON.stringify([ref.directory, ref.workspaceID ?? null])

/** The desktop shows this folder now. */
export function markLocationViewed(ref: Ref, now = Date.now()) {
  leases().set(key(ref), now + LOCATION_VIEW_LEASE_MS)
}

/** Whether the desktop showed this folder within the last lease. */
export function locationViewed(ref: Ref, now = Date.now()) {
  const until = leases().get(key(ref))
  if (until === undefined) return false
  if (until > now) return true
  leases().delete(key(ref))
  return false
}
