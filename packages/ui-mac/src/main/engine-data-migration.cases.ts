// Integration runner compiled for the pinned Electron, never Bun's SQLite substitute.
import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { createHash } from "node:crypto"
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, unlinkSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { backupEngineDatabase, migrateEngineData, validateEngineDatabase } from "./engine-data-migration"
import { migrationMarker } from "./sovereignty-migration"

const root = process.argv[2]!
if (process.argv[3] === "real-engine") {
  const target=process.argv[4]!
  assert.equal(existsSync(`${root}-shm`),true)
  assert.ok(statSync(`${root}-wal`).size>0)
  const bare=target+".bare"
  copyFileSync(root,bare)
  const bareDb=new DatabaseSync(bare)
  assert.equal(bareDb.prepare("SELECT count(*) AS n FROM session_message WHERE data LIKE '%sovereignty WAL tail%'").get()?.n,0)
  bareDb.close()
  const image=await backupEngineDatabase(root,target)
  const writer=new DatabaseSync(root)
  assert.equal(writer.prepare("PRAGMA wal_checkpoint(TRUNCATE)").get()?.busy,0)
  writer.close()
  await validateEngineDatabase(target,image.image)
  const copied=new DatabaseSync(target)
  assert.ok(Number(copied.prepare("SELECT count(*) AS n FROM session_message WHERE data LIKE '%sovereignty WAL tail%'").get()?.n)>0)
  assert.ok(Number(copied.prepare("SELECT count(*) AS n FROM migration").get()?.n)>0)
  copied.close()
  console.log("PASS actual engine WAL tail and migration watermarks; bare-copy negative arm; immediate source checkpoint")
  process.exit(0)
}
const sql = JSON.parse(readFileSync(process.argv[3]!, "utf8")) as string[]
function create(name: string) {
  const directory = join(root, name)
  mkdirSync(directory, { recursive: true })
  const file = join(directory, "source.db")
  const db = new DatabaseSync(file)
  db.exec("PRAGMA foreign_keys=OFF; PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0")
  sql.forEach(statement => db.exec(statement))
  db.exec("INSERT INTO session_v2(id,project_id,slug,directory,version,time_created,time_updated) VALUES ('ses_original','global','original','/workspace','2',1,1)")
  db.prepare("INSERT INTO session_message(id,session_id,type,seq,time_created,time_updated,data) VALUES (?, 'ses_original','user',?,1,1,?)").run("msg_initial", 1, JSON.stringify({ text: "first" }))
  db.exec("PRAGMA wal_checkpoint(TRUNCATE)")
  return { db, file, directory }
}
function state(directory: string) {
  return readdirSync(directory).sort().map(name => {
    const file = join(directory, name)
    const meta = statSync(file)
    return { name, dev: meta.dev, ino: meta.ino, size: meta.size, mtimeMs: meta.mtimeMs, sha: createHash("sha256").update(readFileSync(file)).digest("hex") }
  })
}
function tail(db: DatabaseSync) {
  db.prepare("INSERT INTO session_message(id,session_id,type,seq,time_created,time_updated,data) VALUES (?, 'ses_original','user',?,2,2,?)").run("msg_tail", 2, JSON.stringify({ text: "uncheckpointed tail" }))
}
function rows(file: string) {
  const db = new DatabaseSync(file)
  try { return db.prepare("SELECT id FROM session_message ORDER BY seq").all().map(row => row.id) } finally { db.close() }
}

const closed = create("closed")
closed.db.close()
const beforeClosed = state(closed.directory)
const clean = join(root, "staging-clean.db")
const cleanImage = await backupEngineDatabase(closed.file, clean)
assert.deepEqual(cleanImage.notes, [])
await validateEngineDatabase(clean, cleanImage.image)
assert.deepEqual(state(closed.directory), beforeClosed)
assert.deepEqual(rows(clean), ["msg_initial"])
console.log("PASS Case A closed WAL: source directory and bytes unchanged")

const remnant = create("remnant")
tail(remnant.db)
// Produce an actual SQLite WAL remnant without opening it as a database: fd copies of a stable writer.
const remnantDir = join(root, "remnant-copy")
mkdirSync(remnantDir)
for (const suffix of ["", "-wal"]) writeFileSync(join(remnantDir, `source.db${suffix}`), readFileSync(`${remnant.file}${suffix}`))
remnant.db.close()
const sourceRemnant = join(remnantDir, "source.db")
const beforeRemnant = state(remnantDir)
const replay = join(root, "staging-replay.db")
const recovered = await backupEngineDatabase(sourceRemnant, replay)
assert.deepEqual(recovered.notes, ["db-wal-without-shm-recovered"])
await validateEngineDatabase(replay, recovered.image)
assert.deepEqual(state(remnantDir), beforeRemnant)
assert.deepEqual(rows(replay), ["msg_initial", "msg_tail"])
console.log("PASS Case A WAL remnant: source unchanged and tail recovered")

const active = create("active")
tail(active.db)
const snapshot = join(root, "staging-active.db")
const captured = await backupEngineDatabase(active.file, snapshot)
// This is the next operation after backup returns, BEFORE validation starts.
assert.equal(active.db.prepare("PRAGMA wal_checkpoint(TRUNCATE)").get()?.busy, 0)
await validateEngineDatabase(snapshot, captured.image)
assert.deepEqual(rows(snapshot), ["msg_initial", "msg_tail"])
active.db.exec("DELETE FROM session_message WHERE id='msg_tail'")
assert.deepEqual(rows(snapshot), ["msg_initial", "msg_tail"])
active.db.close()
console.log("PASS Case B active writer: tail retained; source checkpoint immediately unblocked")

const input = { userData: join(root, "userdata"), environment: "dev" as const, sourceDatabase: sourceRemnant, sourceData: remnantDir, targetDatabase: join(root, "new-data", "opencode.db"), targetData: join(root, "new-data"), eligible: true, explicitDatabase: false }
mkdirSync(join(remnantDir, "plugin-data")); writeFileSync(join(remnantDir, "plugin-data", "settings"), "plugin sentinel")
writeFileSync(join(remnantDir, "auth.json"), "standalone auth sentinel")
await assert.rejects(migrateEngineData(input, async () => { throw new Error("preflight crash") }), /preflight crash/)
assert.equal(existsSync(migrationMarker(input.userData, "engine-data")), false)
assert.deepEqual(rows(input.targetDatabase), ["msg_initial", "msg_tail"])
const target = new DatabaseSync(input.targetDatabase); target.exec("DELETE FROM session_message WHERE id='msg_tail'"); target.close()
await migrateEngineData(input, async () => {})
assert.deepEqual(rows(input.targetDatabase), ["msg_initial"])
assert.equal(existsSync(join(input.targetData, "auth.json")), false)
assert.equal(readFileSync(join(input.targetData, "plugin-data", "settings"), "utf8"), "plugin sentinel")
assert.deepEqual(rows(join(input.userData, "state", "backups", "sovereignty-import.db")), ["msg_initial", "msg_tail"])
rmSync(remnantDir, { recursive: true })
await migrateEngineData(input, async () => {})
console.log("PASS publish crash recovery: marker-last, target priority, backup, plugin-data, no auth import")

const orphan = join(root, "orphan.db"); writeFileSync(`${orphan}-wal`, "orphan")
await assert.rejects(migrateEngineData({ ...input, userData: join(root, "orphan-user"), sourceDatabase: orphan, targetDatabase: join(root, "orphan-target", "opencode.db"), targetData: join(root, "orphan-target") }, async () => {}), /missing main database/)
console.log(`PASS runtime Electron ${process.versions.electron} / Node ${process.versions.node} / SQLite ${process.versions.sqlite}`)
