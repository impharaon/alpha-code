import { closeSync, existsSync, fstatSync, mkdirSync, openSync, readFileSync, readSync, realpathSync, rmSync, statSync, unlinkSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import type { DatabaseSync } from "node:sqlite"
import type { AppEnvironment } from "../../../ext/host/main/codepuppy-environment"
import { fsyncFileSync, writeFileAtomicSync } from "../../../ext/host/main/ext-atomic-fs"
import { buildSessionRewriteSql, buildSessionRewriteCheckSql } from "../../../ext/host/main/legacy-data-names"
import { canonicalMigrationTarget, migrationDirectory, migrationManifest, publishMigrationFiles, readMigrationRecord, stageMigrationTree, verifyMigrationFile, writeMigrationJson, writeMigrationRecord, type MigrationFile, type SovereigntyMigrationRecord } from "./sovereignty-migration"

const quote = (name: string) => `"${name.replaceAll('"', '""')}"`

/** Same source transaction supplies schema, migration watermarks, counts and ID ranges. */
function databaseImage(db: DatabaseSync) {
  const schema = db.prepare("SELECT type,name,tbl_name,sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name").all()
  const tables = schema.filter(row => row.type === "table").map(row => {
    const name = String(row.name)
    const columns = db.prepare(`PRAGMA table_info(${quote(name)})`).all()
    return { name, count: db.prepare(`SELECT count(*) AS n${columns.some(column => column.name === "id") ? ", min(id) AS first, max(id) AS last" : ""} FROM ${quote(name)}`).get(),
      ...(["migration", "__drizzle_migrations"].includes(name) ? { watermark: db.prepare(`SELECT * FROM ${quote(name)} ORDER BY id`).all() } : {}) }
  })
  return JSON.stringify({ schema, tables }, (_, value) => typeof value === "bigint" ? value.toString() : value)
}

function identity(meta: { dev: number; ino: number; size: number; mtimeMs: number }) {
  return [meta.dev, meta.ino, meta.size, meta.mtimeMs].join(":")
}
function metadata(file: string) {
  const meta = statSync(file, { throwIfNoEntry: false })
  return meta && identity(meta)
}

function readonlyCopy(file: string, target: string) {
  const fd = openSync(file, "r")
  try {
    const before = fstatSync(fd)
    if (!before.isFile()) throw new Error(`db-snapshot-unreadable-wal: not a regular file: ${file}`)
    const bytes = readFileSync(fd)
    const after = fstatSync(fd)
    writeFileAtomicSync(target, bytes, { mode: 0o600 })
    return identity(before) === identity(after) ? identity(before) : undefined
  } finally { closeSync(fd) }
}

/** Returns only after the source read transaction and handle have both been released. */
export async function backupEngineDatabase(source: string, target: string) {
  const { DatabaseSync, backup } = await import("node:sqlite")
  const header = Buffer.alloc(100)
  const fd = openSync(source, "r")
  try { readSync(fd, header, 0, 100, 0) } finally { closeSync(fd) }
  mkdirSync(dirname(target), { recursive: true, mode: 0o700 })
  const wal = `${source}-wal`
  const shm = `${source}-shm`
  const walMode = header[18] === 2 && header[19] === 2
  const before = [metadata(source), metadata(wal)]
  if (walMode && !existsSync(shm)) {
    const copied = (() => {
      try { return [readonlyCopy(source, target), before[1] ? readonlyCopy(wal, `${target}-wal`) : undefined] }
      catch (cause) {
        if ((cause as NodeJS.ErrnoException).code === "ENOENT") return []
        throw cause
      }
    })()
    if (!existsSync(shm) && before.every((value, index) => value === copied[index]) && before[0] === metadata(source) && before[1] === metadata(wal)) {
      const staged = new DatabaseSync(target)
      try {
        // Opening the staging copy replays WAL. Never open the source for counts in Case A.
        const image = databaseImage(staged)
        staged.exec("PRAGMA wal_checkpoint(TRUNCATE)")
        return { image, notes: statSync(wal, { throwIfNoEntry: false })?.size ? ["db-wal-without-shm-recovered" as const] : [] }
      } finally { staged.close() }
    }
    // A writer appeared while copying. Its live WAL now requires the backup API.
    for (const file of [target, `${target}-wal`, `${target}-shm`]) if (existsSync(file)) unlinkSync(file)
    try { return await liveBackup() } catch (cause) { throw new Error(`db-snapshot-unreadable-wal: ${source}`, { cause }) }
  }
  return liveBackup()

  async function liveBackup() {
    const db = new DatabaseSync(source, { readOnly: true, timeout: 5000 })
    try {
      db.exec("BEGIN")
      const image = databaseImage(db)
      for (let attempt = 0; ; attempt++) {
        try { await backup(db, target); break } catch (cause) {
          const busy = cause instanceof Error && /SQLITE_BUSY|SQLITE_LOCKED|database is (?:locked|busy)/.test(cause.message)
          if (!busy) throw cause
          if (attempt === 2) throw new Error(`db-snapshot-busy: ${source}: backup`, { cause })
          await new Promise(resolve => setTimeout(resolve, 500))
        }
      }
      db.exec("COMMIT")
      return { image, notes: [] }
    } finally { db.close() }
  }
}

export async function validateEngineDatabase(file: string, image: string) {
  const { DatabaseSync } = await import("node:sqlite")
  const db = new DatabaseSync(file)
  try {
    if (db.prepare("PRAGMA integrity_check").get()?.integrity_check !== "ok" || databaseImage(db) !== image) throw new Error(`db-snapshot-invalid: ${file}`)
    const checkpoint = db.prepare("PRAGMA wal_checkpoint(TRUNCATE)").get()
    if (checkpoint?.busy !== 0 || checkpoint.log !== checkpoint.checkpointed) throw new Error(`db-snapshot-checkpoint-busy: ${file}`)
  } finally { db.close() }
}

/** Publish one independent data root, then run the existing safety belt before marker-last. */
export async function migrateEngineData(input: { userData: string; environment: AppEnvironment; sourceDatabase: string; sourceData: string; targetDatabase: string; targetData: string; eligible: boolean; explicitDatabase: boolean }, preflight: () => Promise<void>) {
  const completed = readMigrationRecord(input.userData, "engine-data", input.environment, input.targetDatabase)
  if (completed) { await preflight(); return completed }
  const record: SovereigntyMigrationRecord = { v: 1, slice: "engine-data", environment: input.environment, source: input.sourceDatabase === ":memory:" ? null : canonicalMigrationTarget(input.sourceDatabase), target: input.targetDatabase, outcome: "empty", files: [], notes: [] }
  const directory = join(migrationDirectory(input.userData), "engine-data")
  const staging = join(directory, "staging")
  const journal = join(directory, "journal.json")
  const saved = existsSync(journal) ? JSON.parse(readFileSync(journal, "utf8")) as { record: SovereigntyMigrationRecord; manifest: MigrationFile[]; phase: "staged" | "published" } : undefined
  if (saved) {
    if (saved.record?.v !== 1 || saved.record.slice !== "engine-data" || saved.record.environment !== input.environment || saved.record.target !== input.targetDatabase || !["staged", "published"].includes(saved.phase) || !Array.isArray(saved.manifest)) throw new Error(`invalid engine data migration journal: ${journal}`)
    saved.manifest.forEach(entry => verifyMigrationFile(join(staging, entry.path), entry))
    if (saved.phase === "staged") {
      publishMigrationFiles(staging, input.targetData, saved.manifest)
      writeMigrationJson(journal, { ...saved, phase: "published" })
    }
    await preflight()
    writeMigrationRecord(input.userData, saved.record)
    return saved.record
  }
  if (input.explicitDatabase) record.outcome = "explicit-database"
  if (!input.explicitDatabase && existsSync(input.targetDatabase)) record.outcome = "existing-target"
  else if (input.eligible) {
    if (!input.explicitDatabase && !existsSync(input.sourceDatabase) && ["-wal", "-shm"].some(suffix => existsSync(`${input.sourceDatabase}${suffix}`))) throw new Error(`db-snapshot-unreadable-wal: missing main database: ${input.sourceDatabase}`)
    if (existsSync(staging)) rmSync(staging, { recursive: true })
    mkdirSync(staging, { recursive: true, mode: 0o700 })
    if (!input.explicitDatabase && existsSync(input.sourceDatabase)) {
      const database = join(staging, input.targetDatabase.slice(input.targetData.length + 1))
      const snapshot = await backupEngineDatabase(input.sourceDatabase, database)
      await validateEngineDatabase(database, snapshot.image)
      mkdirSync(join(input.userData, "state", "backups"), { recursive: true, mode: 0o700 })
      writeFileAtomicSync(join(input.userData, "state", "backups", "sovereignty-import.db"), readFileSync(database), { mode: 0o600 })
      const { DatabaseSync } = await import("node:sqlite")
      const db = new DatabaseSync(database)
      try {
        const columns = db.prepare('PRAGMA table_info("session")').all()
        if (columns.some(column => column.name === "model") && columns.some(column => column.name === "agent")) {
          db.exec(buildSessionRewriteSql())
          if (Object.values(db.prepare(buildSessionRewriteCheckSql()).get() ?? {})[0] !== 0) throw new Error(`db-snapshot-naming-invalid: ${database}`)
        }
        const checkpoint = db.prepare("PRAGMA wal_checkpoint(TRUNCATE)").get()
        if (checkpoint?.busy !== 0 || checkpoint.log !== checkpoint.checkpointed) throw new Error(`db-snapshot-checkpoint-busy: ${database}`)
      } finally { db.close() }
      await validateEngineDatabase(database, await imageOf(database))
      record.notes = snapshot.notes
    }
    const root = existsSync(input.sourceData) ? realpathSync(input.sourceData) : input.sourceData
    for (const name of ["artifacts", "plan", "snapshot", "tool-output", "shell", "codepuppy-tool-policy", "plugin-data"]) {
      const source = join(input.sourceData, name)
      if (existsSync(source)) stageMigrationTree(source, root, staging, name)
    }
    const next = join(input.sourceData, "opencode-next.db")
    if (!input.explicitDatabase && existsSync(next)) {
      const snapshot = await backupEngineDatabase(next, join(staging, "opencode-next.db"))
      await validateEngineDatabase(join(staging, "opencode-next.db"), snapshot.image)
    }
    for (const name of [basename(input.targetDatabase), "opencode-next.db"]) {
      const file = join(staging, name)
      if (!existsSync(file)) continue
      if (statSync(`${file}-wal`, { throwIfNoEntry: false })?.size) throw new Error(`db-snapshot-checkpoint-busy: ${file}`)
      for (const suffix of ["-wal", "-shm"]) if (existsSync(`${file}${suffix}`)) unlinkSync(`${file}${suffix}`)
      fsyncFileSync(file)
    }
    const manifest = migrationManifest(staging)
    record.files = manifest.map(entry => entry.path)
    record.outcome = input.explicitDatabase ? "explicit-database" : manifest.length ? "copied" : "empty"
    writeMigrationJson(journal, { record, manifest, phase: "staged" })
    publishMigrationFiles(staging, input.targetData, manifest)
    writeMigrationJson(journal, { record, manifest, phase: "published" })
  }
  await preflight()
  writeMigrationRecord(input.userData, record)
  return record
}

async function imageOf(file: string) {
  const { DatabaseSync } = await import("node:sqlite")
  const db = new DatabaseSync(file, { readOnly: true })
  try { return databaseImage(db) } finally { db.close() }
}
