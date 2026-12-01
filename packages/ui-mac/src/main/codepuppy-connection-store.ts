import { CODEPUPPY_CONNECTION_ID_RE, decodeConnectionRecordV1, withPackageBindingV1, type ConnectionRecordV1 } from "../shared/package-codepuppy-connection"
import { packagesStore } from "./packages-store/service"
import type { Reader, Writer } from "./packages-store"

export type CodePuppyConnectionStoreScope = { userDataPath: string; extensionRoot: string }
export type CodePuppyConnectionStoreRead = { ok: true; records: ConnectionRecordV1[] } | { ok: false; reason: string }
export type CodePuppyConnectionStoreWrite = { ok: true } | { ok: false; reason: string }

/** Connections survive package removal; their only durable owner is the connections table. */
export function readCodePuppyConnectionRecordsV1(scope: CodePuppyConnectionStoreScope): CodePuppyConnectionStoreRead {
  try { return { ok: true, records: packagesStore(scope.userDataPath).read(readConnections) } }
  catch (cause) { return failed(cause) }
}

function readConnections(db: Reader | Writer): ConnectionRecordV1[] {
  return db.prepare("SELECT record_json FROM connections ORDER BY connection_id").all().map(row => {
    const decoded = decodeConnectionRecordV1(JSON.parse(String(row.record_json)))
    if (!decoded.ok) throw Error(`Connection record cannot be read: ${decoded.errors.join("; ")}`)
    return decoded.record
  })
}

export function upsertCodePuppyConnectionRecordV1(scope: CodePuppyConnectionStoreScope, record: ConnectionRecordV1) {
  const decoded = decodeConnectionRecordV1(record)
  if (!decoded.ok) return Promise.resolve({ ok: false as const, reason: decoded.errors.join("; ") })
  return changeConnections(scope, records => [...records.filter(candidate => candidate.connectionId !== record.connectionId), decoded.record])
}

export function releaseCodePuppyConnectionBindingsV1(scope: CodePuppyConnectionStoreScope, componentId: string, now: string) {
  return changeConnections(scope, records => records.map(record => withPackageBindingV1(record, componentId, "release", now)))
}

/** Package removal calls this inside its own commit, without enqueuing a second transaction. */
export function releaseConnectionBindings(db: Writer, componentIds: readonly string[], now: string) {
  for (const record of readConnections(db)) {
    const next = componentIds.reduce((value, id) => withPackageBindingV1(value, id, "release", now), record)
    if (next !== record) db.prepare("UPDATE connections SET record_json = ? WHERE connection_id = ?").run(JSON.stringify(next), record.connectionId)
  }
}

export function bindCodePuppyConnectionPackageV1(scope: CodePuppyConnectionStoreScope, connectionId: string, componentId: string, now: string) {
  return changeConnections(scope, records => {
    if (!CODEPUPPY_CONNECTION_ID_RE.test(connectionId)) throw Error("invalid connectionId")
    if (!records.some(record => record.connectionId === connectionId)) throw Error(`Connection ${connectionId} is not in the store`)
    return records.map(record => record.connectionId === connectionId ? withPackageBindingV1(record, componentId, "bind", now) : record)
  })
}

/** Only explicit disconnect deletes an authorization record. */
export function removeCodePuppyConnectionRecordV1(scope: CodePuppyConnectionStoreScope, connectionId: string) {
  return changeConnections(scope, records => records.filter(record => record.connectionId !== connectionId))
}

async function changeConnections(scope: CodePuppyConnectionStoreScope, edit: (records: ConnectionRecordV1[]) => ConnectionRecordV1[]): Promise<CodePuppyConnectionStoreWrite> {
  try {
    return await packagesStore(scope.userDataPath).mutate("save-config", async () => {}, db => {
      const previous = readConnections(db)
      const next = edit(previous)
      const live = new Set(next.map(record => record.connectionId))
      for (const record of previous) if (!live.has(record.connectionId)) db.prepare("DELETE FROM connections WHERE connection_id = ?").run(record.connectionId)
      for (const record of next) db.prepare("INSERT INTO connections (connection_id,record_json) VALUES (?,?) ON CONFLICT(connection_id) DO UPDATE SET record_json=excluded.record_json").run(record.connectionId, JSON.stringify(record))
      return { value: { ok: true }, afterCommit: [] }
    })
  } catch (cause) { return failed(cause) }
}
function failed(cause: unknown): { ok: false; reason: string } { return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) } }
