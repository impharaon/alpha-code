import type { ChannelName } from "./catalog-channels"

export type SessionGrantOracle =
  | { ok: true; ids: Set<string> }
  | { ok: false; reason: string; partialIds: Set<string> }

/** Internal review policy is not part of the public V2 catalog. Regular enable owns activation. */
export function readSessionGrantIdsSync(_userDataPath: string, _channel: ChannelName): SessionGrantOracle {
  return { ok: true, ids: new Set() }
}
