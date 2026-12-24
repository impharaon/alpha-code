import { readInstallMetadata } from "../../../../ext/host/shared/package-install-metadata"
import { randomUUID } from "node:crypto"
import { pathToFileURL } from "node:url"
import { chmodSync, closeSync, existsSync, lstatSync, mkdirSync, openSync, readdirSync, rmSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path"
import { DatabaseSync, type StatementSync } from "node:sqlite"
import { sha256Hex } from "@codepuppy/kernel"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { PACKAGES_DB_VERSION, PACKAGES_MIGRATIONS, PACKAGES_SCHEMA } from "./schema"
import { OFFICIAL_CONNECTOR_NAMES, isOfficialConnector } from "../official-connector-names"

export type TxOp = "install" | "update" | "uninstall" | "set-state" | "save-config" | "host-code-attempt" | "host-code-quarantine" | "host-code-retry"
export type AfterCommit =
  | { kind: "credential-push" }
  | { kind: "runtime-snapshot" }
  | { kind: "engine-projection" }
  | { kind: "project-projection"; scopeKey: string }
  | { kind: "engine-reload"; scope: "global" | { project: string } }
  | { kind: "gc" }
export type Staging = { readonly txId: string; readonly dir: string; registerSecretDir(dir: string): void }
export type Reader = { prepare(sql: string): Pick<StatementSync, "get" | "all"> }
export type Writer = Pick<DatabaseSync, "prepare">
export type CommitResult<T> = { value: T; afterCommit: AfterCommit[] }
export type RecoveryReport = { aborted: string[]; completed: string[]; deferred: string[]; warnings: Array<{ txId?: string; action: AfterCommit["kind"] | "abort" | "replay"; detail: string }> }
export class PackagesStoreError extends Error {
  constructor(readonly code: "busy" | "component-conflict" | "scope-moved" | "integrity" | "db-version" | "io" | "closed", readonly detail: string) {
    super(detail)
    this.name = "PackagesStoreError"
  }
}

export type PackagesStore = ReturnType<typeof openPackagesStore>

/** Main is the only owner of this connection. Sidecar consumers receive a snapshot, never this module. */
export function openPackagesStore(input: {
  userDataPath: string
  pluginDataHome: string
  credentialPush(): Promise<void>
  runtimeSnapshot(db: Reader): void
  engineProjection(db: Reader): void
  projectProjection(db: Reader, scopeKey: string, projectPath?: string): void
  engineReload(scope: "global" | { project: string }): void
  log(line: string): void
}) {
  const paths = layoutPaths(input.userDataPath)
  // Inspect existing content before any writable connection, chmod or WAL pragma.
  if (existsSync(paths.packagesDb) && lstatSync(paths.packagesDb).size > 0) {
    try {
      // A sealed WAL-mode database must not create a WAL/SHM just to inspect its header.
      // A live WAL must be read normally so committed version changes are included.
      const probe = new DatabaseSync(existsSync(paths.packagesDb + "-wal") ? paths.packagesDb : pathToFileURL(paths.packagesDb).href + "?immutable=1", { readOnly: true })
      try {
        requireDatabaseVersion(probe)
        if (probe.prepare("PRAGMA quick_check").get()?.quick_check !== "ok") throw new PackagesStoreError("integrity", "Extension database integrity check failed")
      } finally { probe.close() }
    } catch (cause) { throw storeError(cause) }
  }
  mkdirSync(paths.state, { recursive: true, mode: 0o700 })
  chmodSync(paths.state, 0o700)
  if (!existsSync(paths.packagesDb)) closeSync(openSync(paths.packagesDb, "wx", 0o600))
  chmodSync(paths.packagesDb, 0o600)
  const db = new DatabaseSync(paths.packagesDb)
  let mutationVersion = 0
  try {
    const version = requireDatabaseVersion(db)
    db.exec("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
    secureDatabaseFiles()
    // One transaction per open: a failed step keeps the previous version; a new database gets every table at once.
    if (version < PACKAGES_DB_VERSION) transaction(() => {
      if (version === 0) db.exec(PACKAGES_SCHEMA)
      for (let step = Math.max(version, 1); step < PACKAGES_DB_VERSION; step++) {
        PACKAGES_MIGRATIONS[step - 1]!(db)
        db.exec(`PRAGMA user_version = ${step + 1}`)
      }
    })
    secureDatabaseFiles()
  } catch (cause) {
    db.close()
    throw storeError(cause)
  }

  let accepting = true
  let recovered = false
  let closed = false
  let pending = 0
  let queue = Promise.resolve()
  let closing: Promise<void> | undefined
  const reader: Reader = { prepare: (sql) => {
    const statement = db.prepare(sql)
    return { get: statement.get.bind(statement), all: statement.all.bind(statement) }
  } }

  function secureDatabaseFiles() {
    for (const file of [paths.packagesDb, paths.packagesDb + "-wal", paths.packagesDb + "-shm"]) {
      if (existsSync(file)) chmodSync(file, 0o600)
    }
  }

  function transaction<T>(fn: () => T): T {
    db.exec("BEGIN IMMEDIATE")
    try {
      const result = fn()
      db.exec("COMMIT")
      mutationVersion++
      return result
    } catch (cause) {
      db.exec("ROLLBACK")
      throw cause
    }
  }

  function requireOpen() {
    if (closed) throw new PackagesStoreError("closed", "Extension database is closed")
    if (!recovered) throw new PackagesStoreError("integrity", "Extension database must recover before use")
  }

  function secretDirectory(dir: string, txId: string) {
    if (!isAbsolute(dir) || resolve(dir) !== dir || basename(dir) !== txId) throw new PackagesStoreError("integrity", "Invalid prepared credential directory")
    const valid = [paths.mcpSecrets, paths.packageSecrets, paths.connectorSecrets, paths.connectors].some((root) => {
      const parts = relative(root, dir).split(sep)
      return parts.length === 2 && parts[0] !== ".." && parts[0] !== "" && parts[1] === txId &&
        (root !== paths.connectorSecrets && root !== paths.connectors || isOfficialConnector(parts[0]!))
    })
    if (!valid) throw new PackagesStoreError("integrity", "Prepared credentials must belong to this transaction")
  }

  function remove(dir: string, report?: RecoveryReport) {
    try {
      restoreWritable(dir)
      rmSync(dir, { recursive: true, force: true })
    } catch (cause) {
      if (!["EBUSY", "EPERM", "EACCES"].includes(errno(cause) ?? "")) throw cause
      input.log(`Extension cleanup deferred (${errno(cause)}): ${dir}`)
      report?.deferred.push(dir)
    }
  }

  function gc(report?: RecoveryReport) {
    // One union for BOTH content trees and their node rows (S17 §4.2 B2).
    const live = new Set(db.prepare("SELECT content_digest AS digest FROM packages WHERE content_digest IS NOT NULL UNION SELECT runtime_digest AS digest FROM components WHERE runtime_digest IS NOT NULL").all().map((row) => String(row.digest).replace(/^sha256:/, "")))
    for (const root of [paths.packages, paths.runtime]) {
      if (!existsSync(root)) continue
      for (const entry of readdirSync(root)) if (!live.has(entry)) remove(join(root, entry), report)
    }
    const secrets = new Set(db.prepare("SELECT credential_path FROM package_secrets").all().map((row) => dirname(String(row.credential_path))))
    const active = db.prepare("SELECT staging_dir, prepared_secret_dirs_json FROM tx_log WHERE state IN ('prepared','committed')").all()
    for (const row of active) for (const dir of JSON.parse(String(row.prepared_secret_dirs_json)) as string[]) secrets.add(dir)
    for (const root of [paths.mcpSecrets, paths.packageSecrets]) {
      if (!existsSync(root)) continue
      for (const key of readdirSync(root, { withFileTypes: true })) {
        if (!key.isDirectory()) continue
        for (const tx of readdirSync(join(root, key.name))) {
          const dir = join(root, key.name, tx)
          if (!secrets.has(dir)) remove(dir, report)
        }
      }
    }
    const official = new Set<string>()
    const retainOfficial = (file: string) => {
      for (const root of [paths.connectorSecrets, paths.connectors]) for (const name of OFFICIAL_CONNECTOR_NAMES) {
        const prefix = join(root, name) + sep
        const offset = file.indexOf(prefix)
        if (offset < 0) continue
        const generation = file.slice(offset + prefix.length).split(sep)[0]
        if (generation && generation !== "." && generation !== "..") official.add(join(name, generation))
      }
    }
    for (const dir of secrets) retainOfficial(dir)
    for (const row of db.prepare("SELECT p.manifest_json, c.entry_id FROM components c JOIN packages p ON p.pkg = c.pkg").all()) {
      const manifest = JSON.parse(String(row.manifest_json)) as { entries?: Array<{ id: string }> }
      const visit = (value: unknown): void => {
        if (typeof value === "string") { retainOfficial(value); return }
        if (value && typeof value === "object") Object.values(value).forEach(visit)
      }
      visit(manifest.entries?.find(entry => entry.id === row.entry_id))
    }
    for (const root of [paths.connectorSecrets, paths.connectors]) for (const name of OFFICIAL_CONNECTOR_NAMES) {
      const parent = join(root, name)
      if (!existsSync(parent)) continue
      for (const generation of readdirSync(parent)) if (!official.has(join(name, generation))) remove(join(parent, generation), report)
    }
    const data = join(input.pluginDataHome, "opencode", "plugin-data")
    const packages = new Set(db.prepare("SELECT DISTINCT package_id FROM packages").all().map(row => sha256Hex(new TextEncoder().encode(String(row.package_id)))))
    if (existsSync(data)) for (const entry of readdirSync(data)) if (/^[a-f0-9]{64}$/.test(entry) && !packages.has(entry)) remove(join(data, entry), report)
    const staging = new Set(active.map((row) => row.staging_dir))
    if (existsSync(paths.staging)) for (const tx of readdirSync(paths.staging)) {
      const dir = join(paths.staging, tx)
      if (!staging.has(dir)) remove(dir, report)
    }
  }

  function projections(actions: AfterCommit[]) {
    if (actions.some((action) => action.kind === "runtime-snapshot")) input.runtimeSnapshot(reader)
    if (actions.some((action) => action.kind === "engine-projection")) input.engineProjection(reader)
    for (const action of actions) if (action.kind === "project-projection") {
      const reload = actions.find((candidate) => candidate.kind === "engine-reload" && candidate.scope !== "global" && sha256Hex(new TextEncoder().encode(candidate.scope.project)) === action.scopeKey)
      input.projectProjection(reader, action.scopeKey, reload?.kind === "engine-reload" && reload.scope !== "global" ? reload.scope.project : undefined)
    }
  }

  function finish(txId: string) {
    db.prepare("UPDATE tx_log SET state = 'done', finished_at = ? WHERE tx_id = ?").run(new Date().toISOString(), txId)
  }

  function abort(txId: string, dir: string, report?: RecoveryReport) {
    remove(dir, report)
    const row = db.prepare("SELECT prepared_secret_dirs_json FROM tx_log WHERE tx_id = ?").get(txId)
    for (const secret of JSON.parse(String(row?.prepared_secret_dirs_json ?? "[]")) as string[]) {
      secretDirectory(secret, txId)
      remove(secret, report)
    }
    db.prepare("UPDATE tx_log SET state = 'aborted', finished_at = ? WHERE tx_id = ?").run(new Date().toISOString(), txId)
  }

  function recover(): RecoveryReport {
    if (closed || !accepting) throw new PackagesStoreError("closed", "Extension database is closed")
    if (pending) throw new PackagesStoreError("busy", "Cannot recover during an extension operation")
    const report: RecoveryReport = { aborted: [], completed: [], deferred: [], warnings: [] }
    const warning = (txId: string | undefined, action: RecoveryReport["warnings"][number]["action"], cause: unknown) => {
      const detail = cause instanceof Error ? cause.message : String(cause)
      report.warnings.push({ ...(txId === undefined ? {} : { txId }), action, detail })
      input.log(`Extension recovery${txId ? " " + txId : ""} ${action} failed; will retry: ${detail}`)
    }
    for (const row of db.prepare("SELECT * FROM tx_log WHERE state IN ('prepared','committed') ORDER BY rowid").all()) {
      const txId = String(row.tx_id)
      try {
        if (row.state === "prepared") {
          if (row.staging_dir !== join(paths.staging, txId)) throw new PackagesStoreError("integrity", "Invalid transaction staging directory")
          abort(txId, String(row.staging_dir), report)
          report.aborted.push(txId)
          continue
        }
        // Startup publication replaces (a); a failed projection must not hide other committed work.
        const actions = JSON.parse(String(row.after_commit_json)) as AfterCommit[]
        const before = report.warnings.length
        const order: AfterCommit["kind"][] = ["runtime-snapshot", "engine-projection", "project-projection"]
        for (const action of actions.filter(action => order.includes(action.kind)).toSorted((left, right) => order.indexOf(left.kind) - order.indexOf(right.kind))) {
          try { projections([action, ...actions.filter(candidate => candidate.kind === "engine-reload")]) }
          catch (cause) { warning(txId, action.kind, cause) }
        }
        if (report.warnings.length !== before) continue // Keep the committed journal for a later retry.
        finish(txId)
        report.completed.push(txId)
      } catch (cause) { warning(txId, row.state === "prepared" ? "abort" : "replay", cause) }
    }
    try { input.runtimeSnapshot(reader) } catch (cause) { warning(undefined, "runtime-snapshot", cause) }
    try { gc(report) } catch (cause) { warning(undefined, "gc", cause) }
    secureDatabaseFiles()
    recovered = true
    return report
  }

  function read<T>(fn: (db: Reader) => T): T {
    requireOpen()
    return fn(reader)
  }

  function mutate<P, T>(op: TxOp, prepare: (tx: Staging) => Promise<P>, commit: (db: Writer, prepared: P) => CommitResult<T>): Promise<T> {
    if (!accepting) return Promise.reject(new PackagesStoreError("closed", "Extension database is closing"))
    try { requireOpen() } catch (cause) { return Promise.reject(cause) }
    pending++
    const result = queue.then(async () => {
      const txId = randomUUID()
      const dir = join(paths.staging, txId)
      transaction(() => db.prepare("INSERT INTO tx_log (tx_id, op, state, staging_dir, created_at) VALUES (?, ?, 'prepared', ?, ?)").run(txId, op, dir, new Date().toISOString()))
      secureDatabaseFiles()
      let committed = false
      try {
        mkdirSync(dir, { recursive: true, mode: 0o700 })
        const prepared = await prepare({ txId, dir, registerSecretDir: (secret) => {
          secretDirectory(secret, txId)
          transaction(() => {
            const dirs = JSON.parse(String(db.prepare("SELECT prepared_secret_dirs_json FROM tx_log WHERE tx_id = ?").get(txId)?.prepared_secret_dirs_json)) as string[]
            if (!dirs.includes(secret)) db.prepare("UPDATE tx_log SET prepared_secret_dirs_json = ? WHERE tx_id = ?").run(JSON.stringify([...dirs, secret]), txId)
          })
        } })
        const written = transaction(() => {
          const written = commit(db, prepared)
          assertLedgerInvariants(db)
          db.exec("DELETE FROM package_files WHERE content_digest NOT IN (SELECT content_digest FROM packages WHERE content_digest IS NOT NULL UNION SELECT runtime_digest FROM components WHERE runtime_digest IS NOT NULL)")
          db.prepare("UPDATE tx_log SET state = 'committed', after_commit_json = ? WHERE tx_id = ?").run(JSON.stringify(written.afterCommit), txId)
          return written
        })
        committed = true
        try {
          if (written.afterCommit.some((action) => action.kind === "credential-push")) await input.credentialPush()
          projections(written.afterCommit)
          for (const action of written.afterCommit) if (action.kind === "engine-reload") input.engineReload(action.scope)
          // This slot remains held through GC and done. A queued reinstall cannot race this live set.
          if (written.afterCommit.some((action) => action.kind === "gc")) gc()
          finish(txId)
          remove(dir)
        } catch (cause) {
          input.log(`Extension commit ${txId} awaits recovery: ${cause instanceof Error ? cause.message : String(cause)}`)
        }
        return written.value
      } catch (cause) {
        if (!committed) abort(txId, dir)
        throw storeError(cause)
      } finally {
        secureDatabaseFiles()
      }
    })
    queue = result.then(() => { pending-- }, () => { pending-- })
    return result
  }

  /**
   * Row-only ledger writes with no files, staging or projections (MCP skill consents, §4.8).
   * Serialized on the same queue as mutate so they never interleave; deliberately no tx_log row.
   */
  function write<T>(fn: (db: Writer) => T): Promise<T> {
    if (!accepting) return Promise.reject(new PackagesStoreError("closed", "Extension database is closing"))
    try { requireOpen() } catch (cause) { return Promise.reject(cause) }
    pending++
    const result = queue.then(() => {
      try { return transaction(() => fn(db)) } catch (cause) { throw storeError(cause) } finally { secureDatabaseFiles() }
    })
    queue = result.then(() => { pending-- }, () => { pending-- })
    return result
  }

  function close(): Promise<void> {
    accepting = false
    closing ??= queue.then(() => {
      try { db.exec("PRAGMA wal_checkpoint(TRUNCATE)") }
      finally { db.close(); closed = true }
    })
    return closing
  }

  return { mutate, write, read, recover, close, get mutationVersion() { return mutationVersion } }
}

function assertLedgerInvariants(db: Writer) {
  for (const row of db.prepare("SELECT install_metadata_json FROM packages").all()) readInstallMetadata(row.install_metadata_json)
  const invalid = db.prepare(`SELECT p.package_id FROM packages p WHERE
    (p.source_key IS NOT NULL AND json_extract(p.manifest_json, '$.risk.hostCode') <> 1)
    OR EXISTS (SELECT 1 FROM components c WHERE c.pkg = p.pkg AND
      (c.scope <> p.scope OR c.scope_key <> p.scope_key OR
      (c.kind = 'opencode-plugin' AND (
        (p.materialization = 'link' AND c.runtime_digest IS NOT NULL)
        OR (c.enabled = 1 AND NOT EXISTS (SELECT 1 FROM grants g WHERE g.pkg = p.pkg AND g.capability = 'host-code' AND g.manifest_digest = p.manifest_digest AND g.source_key = p.source_key))
        OR (EXISTS (SELECT 1 FROM grants g WHERE g.pkg = p.pkg AND g.capability = 'host-code' AND g.manifest_digest = p.manifest_digest AND g.source_key = p.source_key) AND p.materialization = 'copy' AND c.runtime_digest IS NULL)
      ))))`).get()
  if (invalid) throw new PackagesStoreError("integrity", `Invalid host-code or scope binding for ${invalid.package_id}`)
  const conflict = db.prepare(`SELECT a.name, p.package_id FROM components a JOIN components b
    ON a.scope = b.scope AND a.scope_key = b.scope_key AND a.kind = b.kind AND a.name = b.name AND a.pkg <> b.pkg
    JOIN packages p ON p.pkg = b.pkg WHERE a.component_digest <> b.component_digest LIMIT 1`).get()
  if (conflict) throw new PackagesStoreError("component-conflict", `${conflict.name} is owned by ${conflict.package_id}`)
}

/** Do not follow symlinks: cleanup must never chmod a linked user file. */
export function restoreWritable(file: string): void {
  if (!existsSync(file)) return
  const stat = lstatSync(file)
  if (stat.isSymbolicLink()) return
  chmodSync(file, stat.mode | (stat.isDirectory() ? 0o700 : 0o200))
  if (stat.isDirectory()) for (const entry of readdirSync(file)) restoreWritable(join(file, entry))
}

function errno(cause: unknown) {
  return cause && typeof cause === "object" && "code" in cause ? String(cause.code) : undefined
}

function requireDatabaseVersion(db: DatabaseSync) {
  const version = db.prepare("PRAGMA user_version").get()?.user_version
  if (typeof version !== "number" || !Number.isInteger(version) || version < 0 || version > PACKAGES_DB_VERSION) throw new PackagesStoreError("db-version", `Unsupported extension database version ${version}`)
  return version
}

function storeError(cause: unknown) {
  if (cause instanceof PackagesStoreError) return cause
  if (cause && typeof cause === "object" && "errcode" in cause && (cause.errcode === 11 || cause.errcode === 26)) return new PackagesStoreError("integrity", cause instanceof Error ? cause.message : String(cause))
  const busy = errno(cause) === "SQLITE_BUSY" || (cause && typeof cause === "object" && "errcode" in cause && cause.errcode === 5)
  return new PackagesStoreError(busy ? "busy" : "io", cause instanceof Error ? cause.message : String(cause))
}
